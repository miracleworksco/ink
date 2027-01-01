//! Skipped (said on stderr) where this machine shows no GPU.
use ink_viewport::{
    Arrow, CameraPose, Drag, Event, FrameSubmission, Gpu, Image, Input, InstanceMode, LookMode, OpenOptions, SharedGpu, SlicePlane, Stage, ViewPreset, Viewport, strands,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

#[path = "support/host.rs"]
mod host;
#[path = "support/shader_regressions.rs"]
mod shader_regressions;

fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// One device for the whole program (`host::host_gpu` for a device of a test's own).
fn host_gpu() -> Option<Arc<Gpu>> {
    static GPU: OnceLock<Option<Arc<Gpu>>> = OnceLock::new();
    GPU.get_or_init(host::host_gpu).clone()
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink").join(name)
}

const W: u32 = 320;
const H: u32 = 200;

fn render_texture(gpu: &Gpu, format: wgpu::TextureFormat) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn render_target(gpu: &Gpu, format: wgpu::TextureFormat) -> wgpu::TextureView {
    render_texture(gpu, format).create_view(&Default::default())
}

fn target_pixels(gpu: &Gpu, texture: &wgpu::Texture) -> Vec<u8> {
    use ink_viewport::readback::{fetch, landing};
    let dst = landing(&gpu.device, u64::from(W * H * 4));
    let mut enc = gpu.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &dst, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(W * 4), rows_per_image: Some(H) } },
        texture.size(),
    );
    fetch(&gpu.device, &gpu.queue, enc, &dst)
}

fn show_live(vp: &mut Viewport, target: &wgpu::TextureView) {
    assert!(vp.wants_frame() && vp.render_to(target).unwrap().is_none(), "the snapshot's picture composited");
    assert!(!vp.wants_frame());
}

fn coloured(rgba: &[u8]) -> usize {
    rgba.as_chunks::<4>().0.iter().filter(|p| p[0].abs_diff(p[1]) > 40 || p[0].abs_diff(p[2]) > 40).count()
}

fn green_pixel([r, g, b, _]: [u8; 4]) -> bool {
    g > r.saturating_add(60) && g > b.saturating_add(60)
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
fn a_host_opens_draws_picks_and_survives_a_broken_save() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-host");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("block.ink");
    std::fs::copy(fixture("solid.ink"), &file).unwrap();

    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    assert!(vp.model().is_none() && vp.pick(160.0, 100.0).is_none());
    let info = vp.load_ink(&file).unwrap();
    assert_eq!((info.name.as_str(), info.bodies, info.time_span), ("block", 1, None));
    assert!(info.boxes > 0 && info.watched >= 1, "{info:?}");
    assert!(vp.wants_frame(), "a model came: a picture is wanted");
    assert_eq!((info.fitted_bodies, info.fit_pending), (0, 1), "{info:?}");
    match next_event(&mut vp, Duration::from_secs(60)) {
        Some(Event::Refined(i)) => assert_eq!((i.fitted_bodies, i.fit_pending), (1, 0), "{i:?}"),
        e => panic!("shown fitted: {e:?}"),
    }
    assert!(!vp.refining());

    let (img, f) = vp.snapshot(64).unwrap();
    let f = f.expect("a picture was drawn");
    assert_eq!((img.width, img.height, f.width, f.height), (W, H, W, H));
    assert!(f.complete && !f.moving && f.look == ink_viewport::Look::Real, "{f:?}");
    assert!(f.sample >= 2, "the sum at rest went on past its first picture: {f:?}");
    let red = coloured(&img.rgba);
    assert!(red > 200, "{red} pixels of the model's red");
    let live = render_target(vp.gpu(), wgpu::TextureFormat::Rgba8UnormSrgb);
    show_live(&mut vp, &live);
    vp.set_overlay(true);
    assert!(vp.wants_frame(), "the overlay invalidates a settled picture");
    let (with_overlay, _) = vp.snapshot(1).unwrap();
    assert_ne!(with_overlay.rgba, img.rgba);
    assert!(vp.wants_frame(), "the overlay is still owed to the live target");
    assert!(vp.render_to(&render_target(vp.gpu(), wgpu::TextureFormat::Rgba8UnormSrgb)).unwrap().is_none());
    assert!(!vp.wants_frame());
    vp.set_overlay(false);
    assert!(vp.wants_frame());
    assert_eq!(vp.snapshot(1).unwrap().0, img, "turning off the overlay restores the picture");

    let p = vp.pick(W as f64 / 2.0, H as f64 / 2.0).expect("the block is under the middle");
    assert_eq!((p.part.as_str(), p.instance), ("block", 0));
    assert!(p.sure && p.at.iter().zip([10.5, 5.5, 2.5]).all(|(v, half)| v.abs() <= half), "{p:?}");
    assert!(vp.pick(2.0, 2.0).is_none_or(|p| p.part != "block"), "the corner is the floor or the sky");

    vp.input(Input::Cursor { x: W as f64 / 2.0, y: H as f64 / 2.0 });
    vp.input(Input::Press(Drag::Orbit));
    vp.input(Input::Release);
    assert_eq!(vp.selected().map(|p| p.part.as_str()), Some("block"));
    vp.input(Input::Unselect);
    assert!(vp.selected().is_none());

    vp.input(Input::Press(Drag::Orbit));
    vp.input(Input::Cursor { x: W as f64 / 2.0 + 40.0, y: H as f64 / 2.0 });
    assert!(vp.wants_frame());
    vp.input(Input::Release);
    vp.input(Input::Home);

    let m = vp.memory();
    assert!(m.model > 0 && m.picture > 0 && m.held == m.model + m.picture, "{m:?}");

    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "(import \"std\")\n(body block (shape (box 20 10\n").unwrap();
    match next_event(&mut vp, Duration::from_secs(20)) {
        Some(Event::ReloadFailed(e)) => assert_eq!((e.stage, e.path.as_path()), (Stage::Open, file.as_path()), "{e}"),
        e => panic!("a broken save: {e:?}"),
    }
    assert!(vp.last_error().is_some() && vp.model().is_some_and(|m| m.bodies == 1));
    let (img, _) = vp.snapshot(64).unwrap();
    assert!(coloured(&img.rgba) > 200, "the last good model is still drawn");

    std::fs::write(&file, "(import \"std\")\n(body block (shape (box 40 10 4)) (attr color \"#FF0000\"))\n").unwrap();
    match next_event(&mut vp, Duration::from_secs(60)) {
        Some(Event::Reloaded(i)) => assert!(i.hi[0] - i.lo[0] >= 40.0, "{i:?}"),
        e => panic!("a mended save: {e:?}"),
    }
    assert!(vp.last_error().is_none());
    let (img, _) = vp.snapshot(64).unwrap();
    assert!(coloured(&img.rgba) > 200);

    vp.input(Input::Look(LookMode::Plain));
    assert_eq!(vp.look(), LookMode::Plain);
    let (_, f) = vp.snapshot(4).unwrap();
    assert_eq!(f.map(|f| f.look), Some(ink_viewport::Look::Plain));

    vp.unload();
    assert!(vp.model().is_none() && vp.next_wake().is_none());
}

/// wgpu leaves VK_EXT_memory_budget off on RADV, whose budget is wrong (gfx-rs/wgpu#9742).
#[cfg(all(not(target_vendor = "apple"), not(target_arch = "wasm32")))]
#[test]
fn the_memory_budget_is_read_only_where_wgpu_enables_it() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let Some(adapter) = gpu.adapter.as_ref() else { return };
    if std::env::var_os("INK_VIEWPORT_MEMORY").is_some() {
        return;
    }
    // SAFETY: only read, while the adapter is alive.
    let Some(hal) = (unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }) else {
        eprintln!("not Vulkan ({:?}): no budget to look for", adapter.get_info().backend);
        return;
    };
    let enabled = hal.physical_device_capabilities().supports_extension(ash::ext::memory_budget::NAME);
    drop(hal);
    let vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    let m = vp.memory();
    eprintln!("{}: VK_EXT_memory_budget enabled by wgpu {enabled}, {m:?}", adapter.get_info().name);
    assert_eq!(m.budget.is_some_and(|b| b > 0), enabled, "{m:?}");
}

#[test]
fn failed_resize_keeps_the_model_and_allows_a_smaller_frame() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    let options = OpenOptions { fit_in_background: false, ..Default::default() };
    let info = vp.load_ink_with(&fixture("solid.ink"), options).unwrap();
    let target = gpu
        .device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default());
    vp.render_to(&target).unwrap();
    let old = middle(&mut vp).unwrap();
    let before = vp.memory();

    vp.input(Input::Resize { width: u32::MAX, height: H });
    let e = vp.render_to(&target).unwrap_err();
    assert!(e.contains("max_buffer_size") || e.contains("max_storage_buffer_binding_size"), "{e}");
    assert_eq!(vp.model(), Some(&info));
    assert_eq!(vp.memory().held, before.held);
    assert!(vp.wants_frame());
    vp.input(Input::Resize { width: W, height: H });
    assert!(vp.render_to(&target).unwrap().unwrap().complete);
    assert_eq!(middle(&mut vp), Some(old.clone()));

    // Drag an edge, then restore a small window. The next pixel fits without
    // replacing the buffers, and a large reduction gives the extra room back.
    let mut resize = |width, height| {
        vp.input(Input::Resize { width, height });
        let (_, f) = vp.snapshot(1).unwrap();
        assert!(f.unwrap().complete);
        assert_eq!(vp.pick(f64::from(width) / 2.0, f64::from(height) / 2.0).unwrap().part, old);
        vp.memory().picture
    };
    let grown = resize(W + 1, H);
    assert_eq!(resize(W + 2, H), grown);
    assert!(resize(W / 2, H / 2) < grown / 2);
    assert_eq!(resize(W, H), before.picture);
}

#[test]
fn a_saved_import_is_reloaded_before_its_refinement_can_be_shown() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-refine-revision");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.ink");
    let import = dir.join("part.ink");
    std::fs::write(&file, "(import \"part.ink\")\n").unwrap();
    std::fs::copy(fixture("solid.ink"), &import).unwrap();
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    let o = OpenOptions { grid: 60.0, fit_grid: 60.0, ..Default::default() };
    let initial = vp.load_ink_with(&file, o).unwrap();
    assert_eq!(initial.fit_pending, 1);
    vp.snapshot(1).unwrap();
    vp.input(Input::Cursor { x: f64::from(W) / 2.0, y: f64::from(H) / 2.0 });
    vp.input(Input::Press(Drag::Orbit));
    vp.input(Input::Release);
    assert_eq!(vp.selected().map(|p| p.part.as_str()), Some("block"));
    std::fs::write(&import, "(import \"std\")\n(body replacement (shape (box 22 10 4)))\n").unwrap();
    let before_save = Instant::now();
    loop {
        assert!(before_save.elapsed() < Duration::from_secs(20), "the saved import was never reloaded");
        match vp.poll_watch() {
            Some(Event::Reloaded(info)) => {
                assert_eq!(info.parts[0].path, "replacement");
                assert!(vp.selected().is_none());
                break;
            }
            Some(Event::Reloading) | None => {
                assert_eq!(vp.model(), Some(&initial), "the original revision is still shown");
                assert_eq!(vp.selected().map(|p| p.part.as_str()), Some("block"));
                assert!(!vp.upgrading(), "the superseded preview stays interpreted");
            }
            event => panic!("a save must reach the viewport as a reload: {event:?}"),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if vp.refining() {
        assert!(matches!(next_event(&mut vp, Duration::from_secs(20)), Some(Event::Refined(_))));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pick_prefers_solid_then_the_nearer_ghost_or_clear_hit() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let file = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-pick-layers.ink");
    std::fs::write(
        &file,
        r#"
        (import "std")
        (body wall (shape (box 8 2 8)) (attr transmission 0.9))
        (body panel (shape (box 8 2 8)))
        (assembly root
          (instance near panel (at (move 0 -10 0)))
          (instance clear wall)
          (instance far panel (at (move 0 10 0))))
    "#,
    )
    .unwrap();
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    let o = OpenOptions { fit_in_background: false, fit_grid: 60.0, ..Default::default() };
    vp.load_ink_with(&file, o).unwrap();
    vp.set_camera(CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 0.0, distance: 30.0, fov: 30.0 });
    use InstanceMode::{Ghost, Hidden, Solid};
    for (modes, expect) in [([Ghost, Solid, Solid], "root/far"), ([Ghost, Solid, Hidden], "root/near"), ([Hidden, Solid, Ghost], "root/clear")] {
        vp.set_instance_modes(&modes);
        assert!(vp.snapshot(1).unwrap().1.unwrap().complete);
        assert_eq!(middle(&mut vp).as_deref(), Some(expect));
    }
    let mut micros: Vec<_> = (0..200)
        .map(|_| {
            let t = Instant::now();
            assert_eq!(middle(&mut vp).as_deref(), Some("root/clear"));
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    micros.sort_by(f64::total_cmp);
    eprintln!("pick with clear and ghost hits: median {:.1} µs over {} picks", micros[micros.len() / 2], micros.len());
    std::fs::remove_file(file).unwrap();
}

#[test]
fn a_nearer_ghost_is_still_picked_after_eight_farther_panels() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let file = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-nine-sheets.ink");
    let mut ink = String::from("(import \"std\") (body panel (shape (box 100 2 8))) (assembly root\n");
    for i in 0..8 {
        ink.push_str(&format!("(instance panel-{i} panel (at (move 0 {} 0)))\n", i * 3));
    }
    ink.push_str("(instance nearest panel (at (move 10 -8 0))))");
    std::fs::write(&file, ink).unwrap();
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    vp.load_ink_with(&file, OpenOptions { fit_in_background: false, fit_grid: 60.0, ..Default::default() }).unwrap();
    vp.input(Input::Look(LookMode::Plain));
    vp.set_instance_modes(&[InstanceMode::Ghost; 9]);
    vp.set_camera(CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 0.0, distance: 40.0, fov: 30.0 });
    assert!(vp.snapshot(1).unwrap().1.unwrap().complete);
    let pick = vp.pick(W as f64 / 2.0, H as f64 / 2.0).unwrap();
    assert_eq!(pick.part, "root/nearest");
    assert!((pick.at[1] + 9.0).abs() < 0.01 && pick.sure, "{pick:?}");
    std::fs::remove_file(file).unwrap();
}

#[test]
fn picking_and_sizing_follow_the_submitted_picture() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu().filter(|g| g.timer) else {
        eprintln!("skipped: no GPU with timestamps on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let target = |width, height| {
        gpu.device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default())
    };
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    let options = OpenOptions { fit_in_background: false, ..Default::default() };
    assert_eq!(vp.load_ink_with(&fixture("solid.ink"), options).unwrap().fitted_bodies, 1);
    vp.input(Input::Look(LookMode::Plain));
    vp.set_camera(CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 30.0, distance: 32.0, fov: 40.0 });
    vp.set_target_fps(120.0);
    let view = target(W, H);
    vp.render_to(&view).unwrap();
    let (x, y) = (f64::from(W) / 2.0, f64::from(H) / 2.0);
    let cursor = |dx| Input::Cursor { x: x + dx, y };
    vp.input(cursor(0.0));
    vp.input(Input::Press(Drag::Pan));
    vp.input(cursor(3.0));
    let warm = vp.render_to(&view).unwrap().unwrap();
    assert!(warm.gpu_ms.is_some() && warm.complete && warm.moving, "{warm:?} warnings={:?}", vp.take_warnings());

    vp.input(cursor(7.0));
    assert_eq!(vp.submit_frame(&view).unwrap(), FrameSubmission::Submitted);
    assert_eq!(vp.submit_frame(&view).unwrap(), FrameSubmission::Pending);
    std::thread::sleep(Duration::from_millis(30));
    gpu.try_wait().unwrap();
    let receipt = vp.poll_frame().unwrap().expect("queued frame has finished");
    assert!(receipt.complete && receipt.gpu_ms.is_some() && receipt.share == 1.0, "{receipt:?}");
    assert!(vp.poll_frame().unwrap().is_none());
    let first = vp.pick(x, y).unwrap();
    vp.input(cursor(24.0));
    assert_eq!(vp.pick(x, y).unwrap().at, first.at, "input alone leaves the displayed frame's picking ray");
    assert_eq!(vp.submit_frame(&view).unwrap(), FrameSubmission::Submitted);
    let second = vp.pick(x, y).unwrap();
    assert!(second.sure && second.part == "block" && (second.at[0] - first.at[0]).abs() > 1.0, "{first:?} -> {second:?}");

    vp.input(Input::Resize { width: W + 64, height: H });
    assert!(vp.pick(x, y).is_none(), "the resized target has no displayed picture yet");
    gpu.try_wait().unwrap();
    let previous = vp.poll_frame().unwrap().unwrap();
    assert_eq!((previous.width, previous.height, previous.share), (W, H, 1.0));
    let frame = vp.render_to(&target(W + 64, H)).unwrap().unwrap();
    assert_eq!((frame.width, frame.height), (W + 64, H));
    let resized = vp.pick(x + 32.0, y).unwrap();
    assert!(resized.sure && resized.part == "block" && (resized.at[0] - second.at[0]).abs() < 0.1, "{resized:?}");
}

/// A mechanism playing at a coarse moving share while the eye orbits: the window keeps its history,
/// each pixel carried back by its own part's rigid motion (shade.rs `rigid_motion`; the growing
/// block, whose shape changes with time, starts afresh), so it gathers the detail of several coarse
/// pictures: nearer the whole picture of each moment than the first, blended one, and no part's
/// colour left where it was.
#[test]
fn a_playing_mechanism_keeps_its_history_carried_by_each_parts_motion() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let open = |gpu: &Arc<Gpu>| {
        let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
        vp.load_ink_with(&fixture("moving.ink"), OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
        vp.input(Input::Look(LookMode::Draft));
        vp.set_camera(CameraPose::look_at([0.0, -28.0, 22.0], [0.0, 0.0, 0.0], 40.0).unwrap());
        vp
    };
    let (mut vp, mut whole) = (open(&gpu), open(&gpu));
    vp.set_moving_scale(0.5);
    let texture = render_texture(&gpu, format);
    let view = texture.create_view(&Default::default());
    vp.set_time(0.1);
    vp.input(Input::Play(Some(true)));
    vp.input(Input::Cursor { x: W as f64 / 2.0, y: H as f64 / 2.0 });
    vp.input(Input::Press(Drag::Orbit));
    let blue = |p: &[u8; 4]| p[2] as i32 > p[0] as i32 + 40;
    let mut off = Vec::new();
    for k in 1..=8 {
        vp.input(Input::Cursor { x: W as f64 / 2.0 + 2.0 * k as f64, y: H as f64 / 2.0 });
        vp.tick(0.04);
        let f = vp.render_to(&view).unwrap().expect("a moving picture");
        assert!(f.moving && f.complete && f.width < W && f.time.is_some(), "{f:?}");
        let shown = Image { width: W, height: H, rgba: target_pixels(&gpu, &texture) };
        whole.set_camera(vp.camera().unwrap());
        whole.set_time(vp.time());
        let (reference, r) = whole.snapshot(1).unwrap();
        assert!(r.is_some_and(|r| !r.moving && r.width == W), "{r:?}");
        let parts = reference.rgba.as_chunks::<4>().0.iter().filter(|p| blue(p)).count();
        let astray = shown.rgba.as_chunks::<4>().0.iter().zip(reference.rgba.as_chunks::<4>().0).filter(|(a, b)| blue(a) != blue(b)).count();
        assert!(parts > 1000 && astray < parts / 5, "frame {k}: {astray} of {parts} part pixels astray");
        off.push(differ(&shown, &reference, 24));
    }
    let later = off[1..].iter().sum::<usize>() / (off.len() - 1);
    assert!(later < off[0], "the history's detail: {off:?}");
}

/// Turned among ghosts, a solid part is drawn at more pixels than they are traced for (lit/veil_fill.wgsl): it is where it
/// is and of its colour up to its edge, and they are as strong before it, beside it and behind it as in a whole picture.
#[test]
fn a_solid_part_turned_among_ghosts_is_sharper_than_they_are() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-among-ghosts");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("three.ink");
    let behind: String = (0..6).map(|k| format!(" (instance behind{k} plate (at (move -6 {} 0)))", 12 + 3 * k)).collect();
    let text = format!(
        "(import \"std\")\n(body part (shape (box 8 8 8)) (attr color (vec 0.9 0.1 0.05)))\n(body plate (shape (box 30 1 12)))\n\
         (assembly root (instance part part) (instance before plate (at (move 16 -12 0))){behind})\n"
    );
    std::fs::write(&file, text).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let open = || {
        let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
        vp.load_ink_with(&file, OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
        vp.set_instance_modes(&[&[InstanceMode::Solid][..], &[InstanceMode::Ghost; 7]].concat());
        vp.set_camera(CameraPose::look_at([4.0, -45.0, 12.0], [0.0, 0.0, 0.0], 40.0).unwrap());
        vp
    };
    let (mut vp, mut whole) = (open(), open());
    vp.set_moving_scale(0.25);
    vp.set_target_fps(30.0);
    let texture = render_texture(&gpu, format);
    let view = texture.create_view(&Default::default());
    vp.input(Input::Cursor { x: W as f64 / 2.0, y: H as f64 / 2.0 });
    vp.input(Input::Press(Drag::Orbit));
    // (Till the shaders that do it are made, and its cost is known, all is drawn at a quarter or less.)
    let (began, mut k, mut since) = (Instant::now(), 0, 0);
    while since < 8 {
        k += 1;
        vp.input(Input::Cursor { x: W as f64 / 2.0 + f64::from(k % 40), y: H as f64 / 2.0 });
        vp.tick(1.0 / 60.0);
        let f = vp.render_to(&view).unwrap().expect("a moving picture");
        assert!(f.moving && f.complete, "{f:?}");
        since = if f.width == W / 2 { since + 1 } else { 0 };
        // (From the same place whenever that was, so what is compared is always the same picture.)
        k = if since == 1 { 0 } else { k };
        assert!(began.elapsed().as_secs() < 60, "never drawn at more: {f:?}");
    }
    let shown = target_pixels(&gpu, &texture);
    whole.set_camera(vp.camera().unwrap());
    let reference = whole.snapshot(1).unwrap().0.rgba;
    let red = |p: &[u8; 4]| p[0] as i32 > p[2] as i32 + 40;
    let pairs = || shown.as_chunks::<4>().0.iter().zip(reference.as_chunks::<4>().0);
    let (part, astray) = (pairs().filter(|p| red(p.1)).count(), pairs().filter(|p| red(p.0) != red(p.1)).count());
    assert!(part > 1000 && astray < part / 20, "{astray} of the part's {part} pixels astray");
    let off = |at: &dyn Fn(&[u8; 4]) -> bool| {
        let d: Vec<u32> = pairs().filter(|p| at(p.1)).map(|(a, b)| (0..3).map(|c| u32::from(a[c].abs_diff(b[c]))).sum::<u32>() / 3).collect();
        d.iter().sum::<u32>() as f64 / d.len() as f64
    };
    let (on, about) = (off(&|p| red(p)), off(&|p| !red(p)));
    assert!(on < 6.0 && about < 3.0, "off by {on:.1} of 255 on the part and {about:.1} about it");
    // Just within its edge, where what is traced about it is mostly of the ghost behind: none of that over it. (Blue, which it has least of.)
    let at = |x: i32, y: i32| (0..W as i32).contains(&x) && (0..H as i32).contains(&y) && red(&reference.as_chunks::<4>().0[(y * W as i32 + x) as usize]);
    let all = |x: i32, y: i32, by: i32| (-by..=by).all(|d| at(x + d, y) && at(x, y + d));
    let rim = |x: i32, y: i32| all(x, y, 3) && !all(x, y, 8);
    let blue: Vec<i32> = (0..H as i32)
        .flat_map(|y| (0..W as i32).map(move |x| (x, y)))
        .filter(|&(x, y)| rim(x, y))
        .map(|(x, y)| 4 * (y * W as i32 + x) as usize + 2)
        .map(|i| shown[i] as i32 - reference[i] as i32)
        .collect();
    let over = blue.iter().sum::<i32>() as f64 / blue.len() as f64;
    assert!(blue.len() > 100 && over.abs() < 0.7, "{over:.2} more of the ghosts' blue within the edge ({} pixels)", blue.len());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_moving_model_has_a_span_and_plays() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Bgra8UnormSrgb, (W, H), 1.0);
    let info = vp.load_ink(&fixture("moving.ink")).unwrap();
    let (t0, t1) = vp.time_span().expect("it moves");
    assert_eq!(info.time_span, Some((t0, t1)));
    assert!(t0 <= 0.0 && t1 >= 1.0, "{t0}..{t1}");
    vp.set_time(0.5);
    assert_eq!(vp.time(), 0.5);
    vp.input(Input::Play(Some(true)));
    assert!(vp.playing() && vp.wants_frame());
    vp.tick(0.25);
    assert!((vp.time() - 0.75).abs() < 1e-9, "{}", vp.time());
    let (_, f) = vp.snapshot(1).unwrap();
    assert!(f.and_then(|f| f.time).is_some());
    vp.input(Input::Play(Some(false)));
    assert!(!vp.playing());
}

#[test]
fn steady_playback_queues_the_next_moment_without_a_sizing_trial() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu().filter(|g| g.timer) else { return };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    let opts = OpenOptions { fit_in_background: false, ..Default::default() };
    let info = vp.load_ink_with(&fixture("turning.ink"), opts).unwrap();
    assert_eq!(info.fitted_bodies, 1);
    vp.input(Input::Look(LookMode::Plain));
    let target = render_target(&gpu, format);
    vp.input(Input::Play(Some(true)));
    vp.tick(0.1);
    let warm = vp.render_to(&target).unwrap().unwrap();
    assert!(warm.moving && warm.complete && warm.gpu_ms.is_some(), "{warm:?} warnings={:?}", vp.take_warnings());
    vp.tick(0.1);
    assert_eq!(vp.submit_frame(&target).unwrap(), FrameSubmission::Submitted);
    gpu.try_wait().unwrap();
    let receipt = vp.poll_frame().unwrap().unwrap();
    assert!(receipt.complete && receipt.time.unwrap() > warm.time.unwrap(), "{warm:?} -> {receipt:?}");
}

#[test]
fn a_dragged_slider_is_drawn_as_play_is_and_rests_where_it_is_left() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu().filter(|g| g.timer) else { return };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    vp.load_ink_with(&fixture("turning.ink"), OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.input(Input::Look(LookMode::Plain));
    let target = render_target(&gpu, format);
    let drag = |vp: &mut Viewport, t: f64| {
        vp.set_time(t);
        vp.tick(1.0 / 60.0);
        vp.render_to(&target).unwrap().unwrap()
    };
    assert!(!drag(&mut vp, 0.1).moving, "one moment asked for is a picture of it");
    assert!(drag(&mut vp, 0.12).moving && drag(&mut vp, 0.14).moving);
    vp.set_time(0.16);
    vp.tick(1.0 / 60.0);
    assert_eq!(vp.submit_frame(&target).unwrap(), FrameSubmission::Submitted, "not waited for");
    gpu.try_wait().unwrap();
    assert_eq!(vp.poll_frame().unwrap().unwrap().time, Some(0.16));
    let mut asleep = false;
    for _ in 0..12 {
        vp.tick(1.0 / 60.0);
        asleep = !vp.wants_frame();
        if !asleep {
            vp.render_to(&target).unwrap();
        }
    }
    assert!(asleep, "left there, it is drawn as it rests");
    // A still taken in a drag is of its moment, as any.
    drag(&mut vp, 0.5);
    drag(&mut vp, 0.52);
    let (_, f) = vp.snapshot(1).unwrap();
    assert!(f.is_some_and(|f| !f.moving && f.time == Some(0.52)), "{f:?}");
}

#[test]
fn a_background_fit_defers_shader_compilation_to_the_fitted_model() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    let file = fixture("moving.ink");
    let initial = vp.load_ink(&file).unwrap();
    assert!(initial.fit_pending > 0 && initial.interpreted, "{initial:?}");
    assert!(vp.refining() && !vp.upgrading(), "the preview stays interpreted while fitting");
    let selected = initial.parts.iter().find(|p| p.path == "root/slider").unwrap().instance;
    vp.set_selected_instances(&[selected]);
    let green = Some([0.0, 1.0, 0.0]);
    let mut overrides = vec![None; initial.parts.len()];
    overrides[selected as usize] = green;
    vp.set_instance_colors(&overrides);
    let event = next_event(&mut vp, Duration::from_secs(60));
    let Some(Event::Refined(info)) = event else { panic!("expected a fitted model, got {event:?}") };
    assert!(info.fit_pending == 0 && info.fitted_bodies > 0 && info.interpreted, "{info:?}");
    assert!(!vp.refining() && vp.upgrading(), "the changing body can now compile");
    assert_eq!(vp.selected_instances(), [selected]);
    assert_eq!(vp.instance_colors(), overrides);

    vp.set_selected_instances(&[]);
    vp.input(Input::Look(LookMode::Draft));
    for t in [0.25, 0.75] {
        vp.set_time(t);
        vp.set_camera(CameraPose { target: [10.0 * t, 0.0, 0.0], yaw: -90.0, pitch: 0.0, distance: 24.0, fov: 45.0 });
        let (image, _) = vp.snapshot(1).unwrap();
        assert_eq!(middle(&mut vp).as_deref(), Some("root/slider"));
        let middle = image.rgba.as_chunks::<4>().0[(W * (H / 2) + W / 2) as usize];
        assert!(green_pixel(middle), "at {t}s: {middle:?}");
    }

    let no_background = OpenOptions { fit_in_background: false, ..Default::default() };
    let info = vp.load_ink_with(&file, no_background).unwrap();
    assert_eq!(info.fit_pending, 0);
    assert!(!vp.refining() && vp.upgrading(), "a synchronous fit starts compiling immediately");
    assert_eq!(vp.instance_colors(), vec![None; info.parts.len()]);
}

#[test]
fn a_file_that_will_not_open_says_why() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let e = vp.load_ink(Path::new("/nonexistent/nothing.ink")).unwrap_err();
    assert_eq!(e.stage, Stage::Open);
    assert!(!e.summary().is_empty() && vp.model().is_none() && vp.last_error().is_some());
    assert_eq!(vp.reload().unwrap_err().stage, Stage::Open, "read again, still missing");
}

#[test]
fn a_broken_first_open_reloads_on_save_and_visibility_follows_part_paths() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-reordered");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("parts.ink");
    std::fs::write(&file, "(assembly").unwrap();
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    let opts = OpenOptions { fit_in_background: false, ..Default::default() };
    assert_eq!(vp.load_ink_with(&file, opts).unwrap_err().stage, Stage::Open);
    assert!(vp.model().is_none() && vp.next_wake().is_some());

    let save = |instances: &str| {
        std::fs::write(&file, format!("(import \"std\")\n(body block (shape (box 4 4 4)))\n(assembly root {instances})\n")).unwrap();
    };
    let reload = |vp: &mut Viewport| match next_event(vp, Duration::from_secs(30)) {
        Some(Event::Reloaded(info)) => info.parts.into_iter().map(|p| p.path).collect::<Vec<_>>(),
        event => panic!("expected the saved file to reload, got {event:?}"),
    };
    save("(instance left block) (instance right block (at (move 10 0 0)))");
    assert_eq!(reload(&mut vp), ["root/left", "root/right"]);
    assert!(vp.last_error().is_none());
    vp.set_instance_modes(&[InstanceMode::Hidden, InstanceMode::Ghost]);
    vp.set_selected_instances(&[0]);
    let (red, green) = (Some([1.0, 0.0, 0.0]), Some([0.0, 1.0, 0.0]));
    vp.set_instance_colors(&[red, green]);

    save("(instance right block (at (move 10 0 0))) (instance left block)");
    assert_eq!(reload(&mut vp), ["root/right", "root/left"]);
    assert_eq!(vp.instance_modes(), [InstanceMode::Ghost, InstanceMode::Hidden]);
    assert_eq!(vp.selected_instances(), [1], "selection follows the path to its new index");
    assert_eq!(vp.instance_colors(), [green, red]);
    vp.set_selected_instances(&[0, 1]);

    save("(instance left block) (instance new block (at (move -10 0 0)))");
    assert_eq!(reload(&mut vp), ["root/left", "root/new"]);
    assert_eq!(vp.instance_modes(), [InstanceMode::Hidden, InstanceMode::Solid]);
    assert_eq!(vp.selected_instances(), [0], "the new path does not inherit selection");
    assert_eq!(vp.instance_colors(), [red, None]);
    let mut more = "(instance left block)".to_string();
    for i in 0..31 {
        more.push_str(&format!(" (instance filler-{i} block (at (move {i} -1000 0)))"));
    }
    more.push_str(" (instance right block (at (move 10 0 0)))");
    save(&more);
    let paths = reload(&mut vp);
    assert_eq!(paths[32], "root/right");
    assert_eq!(vp.selected_instances(), [0], "a removed path stays deselected if it returns");
    let mut expected_colors = vec![None; paths.len()];
    expected_colors[0] = red;
    assert_eq!(vp.instance_colors(), expected_colors, "a removed path loses its override");
    vp.reset_visibility();
    vp.input(Input::Look(LookMode::Plain));
    vp.set_camera(CameraPose { target: [10.0, 0.0, 0.0], yaw: -90.0, pitch: 0.0, distance: 32.0, fov: 40.0 });
    let (original, _) = vp.snapshot(64).unwrap();
    assert_eq!(middle(&mut vp).as_deref(), Some("root/right"));
    vp.set_selected_instances(&[32, 0]);
    assert!(vp.wants_frame());
    assert!(vp.render_to(&render_target(vp.gpu(), wgpu::TextureFormat::Rgba8Unorm)).unwrap().is_none());
    let (selected, _) = vp.snapshot(1).unwrap();
    let row = H / 2;
    let mid = 4 * (W * row + W / 2) as usize;
    assert_eq!(selected.rgba[mid..mid + 4], original.rgba[mid..mid + 4], "selection outline preserves interior material");
    let has_outline = (0..W).any(|x| {
        let p = 4 * (W * row + x) as usize;
        selected.rgba[p..p + 4] != original.rgba[p..p + 4]
    });
    assert!(has_outline, "the bound mask grew and outlined instance 32");
    vp.set_selected_instances(&[0]);
    assert!(vp.snapshot(1).unwrap().0.rgba == original.rgba, "removing the highest instance clears its word");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn initial_background_load_applies_visibility_requested_while_loading() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    let opts = OpenOptions { fit_in_background: false, ..Default::default() };
    let file = fixture("subsystems.ink");
    vp.load_ink_in_background(&file, opts.clone());
    vp.set_instance_modes(&[InstanceMode::Hidden, InstanceMode::Ghost]);
    vp.set_selected_instances(&[4, 1, 4, u32::MAX]);
    let green = Some([0.0, 1.0, 0.0]);
    vp.set_instance_colors(&[None, green]);
    assert!(vp.instance_colors().is_empty(), "no instances until the model arrives");
    assert!(vp.selected_instances().is_empty(), "no valid indices until the model arrives");
    assert!(matches!(next_event(&mut vp, Duration::from_secs(30)), Some(Event::Loaded(_))));
    assert_eq!(vp.instance_modes(), [InstanceMode::Hidden, InstanceMode::Ghost, InstanceMode::Solid, InstanceMode::Solid, InstanceMode::Solid]);
    assert_eq!(vp.selected_instances(), [1, 4]);
    assert_eq!(vp.instance_colors(), [None, green, None, None, None]);

    vp.load_ink_in_background(&file, opts);
    vp.set_focus_prefix(Some("root/left"));
    vp.set_selected_instances(&[1]);
    vp.input(Input::Unselect);
    assert!(matches!(next_event(&mut vp, Duration::from_secs(30)), Some(Event::Loaded(_))));
    assert_eq!(vp.focus(), Some("root/left"));
    assert_eq!(vp.instance_modes(), [InstanceMode::Ghost, InstanceMode::Solid, InstanceMode::Solid, InstanceMode::Ghost, InstanceMode::Ghost]);
    assert!(vp.selected_instances().is_empty(), "unselect cancels a queued selection");
    assert_eq!(vp.instance_colors(), [None; 5]);
}

#[test]
fn repairing_an_import_recovers_a_failed_first_open() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-first-import");
    std::fs::create_dir_all(dir.join("nested")).unwrap();
    let file = dir.join("main.ink");
    let child = dir.join("nested/part.ink");
    std::fs::write(&file, "(import \"nested/part.ink\")").unwrap();
    std::fs::write(&child, "(body").unwrap();
    let target = render_target(&gpu, wgpu::TextureFormat::Rgba8Unorm);
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    vp.load_ink_in_background(&file, OpenOptions { fit_in_background: false, ..Default::default() });
    vp.render_to(&target).unwrap();
    assert!(!vp.wants_frame(), "it says that it is loading");
    assert!(matches!(next_event(&mut vp, Duration::from_secs(30)), Some(Event::LoadFailed(_))));
    std::fs::write(&child, "(import \"missing.ink\")").unwrap();
    let event = next_event(&mut vp, Duration::from_secs(30));
    assert!(matches!(&event, Some(Event::LoadFailed(e)) if e.message.contains("missing.ink")), "{event:?}");
    assert!(vp.status().contains("would not open") && vp.wants_frame(), "the window says so: {}", vp.status());
    assert!(vp.model().is_none());
    std::fs::write(&child, std::fs::read(fixture("solid.ink")).unwrap()).unwrap();
    let event = next_event(&mut vp, Duration::from_secs(30));
    assert!(matches!(event, Some(Event::Reloaded(_))), "{event:?}");
    assert!(vp.last_error().is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn losing_a_shared_device_reports_errors_and_the_model_can_be_unloaded() {
    let _one = one_at_a_time();
    let Some(gpu) = host::host_gpu() else { return };
    let (lost, host_notified) = std::sync::mpsc::channel();
    gpu.device.set_device_lost_callback(move |reason, _| {
        let _ = lost.send(reason);
    });
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = render_target(&gpu, format);
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    let opts = OpenOptions { fit_in_background: false, ..Default::default() };
    let info = vp.load_ink_with(&fixture("solid.ink"), opts).unwrap();
    vp.render_to(&target).unwrap();
    assert!(middle(&mut vp).is_some());
    gpu.device.destroy();
    assert!(middle(&mut vp).is_none());
    assert!(vp.take_warnings().iter().any(|w| w.contains("picking a surface failed")));
    assert!(vp.render_to(&target).unwrap_err().contains("GPU"));
    assert!(!vp.wants_frame(), "a lost device does not request another frame");
    // wgpu delivers the destruction callback once the device queue is empty.
    gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(Duration::from_secs(30)) }).unwrap();
    assert_eq!(host_notified.try_recv().unwrap(), wgpu::DeviceLostReason::Destroyed);
    assert!(vp.take_warnings().iter().any(|w| w.contains("drawing the frame failed")));
    let e = vp.snapshot(1).unwrap_err();
    assert!(e.contains("GPU"), "{e}");
    assert!(vp.take_warnings().iter().any(|w| w.contains("failed")));
    assert_eq!(vp.model(), Some(&info));
    vp.unload();
    assert!(vp.model().is_none());
}

#[test]
fn opening_on_a_shared_device_lost_unseen_is_an_error_not_a_panic() {
    let _one = one_at_a_time();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let opts = OpenOptions { fit_in_background: false, ..Default::default() };

    let Some(gpu) = host::host_gpu() else { return };
    gpu.device.set_device_lost_callback(|_, _| {});
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    let info = vp.load_ink_with(&fixture("solid.ink"), opts.clone()).unwrap();
    gpu.device.destroy();
    let e = vp.reload().unwrap_err();
    assert_eq!(e.stage, Stage::Gpu, "{e:?}");
    assert_eq!(vp.model(), Some(&info), "the model shown before stays");
    drop((vp, gpu));

    let Some(gpu) = host::host_gpu() else { return };
    gpu.device.set_device_lost_callback(|_, _| {});
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    gpu.device.destroy();
    let e = vp.load_ink_with(&fixture("solid.ink"), opts.clone()).unwrap_err();
    assert_eq!(e.stage, Stage::Gpu, "{e:?}");
    drop((vp, gpu));

    let Some(gpu) = host::host_gpu() else { return };
    gpu.device.set_device_lost_callback(|_, _| {});
    let target = render_target(&gpu, format);
    gpu.device.destroy();
    let mut fresh = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    assert!(fresh.render_to(&target).is_err());
    assert!(fresh.snapshot(1).is_err());
    let e = fresh.load_ink_with(&fixture("solid.ink"), opts).unwrap_err();
    assert_eq!(e.stage, Stage::Gpu, "{e:?}");
}

const PATHS: [&str; 5] = ["root/base", "root/left/link", "root/left/tip", "root/right/link", "root/right/tip"];
const BASE: usize = 0;
const LEFT_TIP: usize = 2;
const RIGHT_TIP: usize = 4;

fn colours(img: &Image) -> [usize; 3] {
    let mut n = [0; 3];
    for p in img.rgba.as_chunks::<4>().0 {
        let [r, g, b] = [p[0] as i32, p[1] as i32, p[2] as i32];
        n[0] += usize::from(r > g + 60 && r > b + 60);
        n[2] += usize::from(g > r + 60 && g > b + 30);
        n[1] += usize::from(b > r + 60 && b > g + 40);
    }
    n
}

fn centre(vp: &Viewport, k: usize) -> [f64; 3] {
    let p = &vp.model().unwrap().parts[k];
    std::array::from_fn(|i| 0.5 * (p.lo[i] + p.hi[i]) as f64)
}

fn settle(vp: &mut Viewport) {
    for _ in 0..20 {
        vp.tick(0.1);
    }
}

fn near(a: [f64; 3], b: [f64; 3], tol: f64) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() <= tol)
}

fn middle(vp: &mut Viewport) -> Option<String> {
    vp.pick(W as f64 / 2.0, H as f64 / 2.0).map(|p| p.part)
}

#[test]
fn every_part_is_listed_with_its_path_bounds_and_look() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let info = vp.load_ink(&fixture("subsystems.ink")).unwrap();
    let paths: Vec<&str> = info.parts.iter().map(|p| p.path.as_str()).collect();
    assert_eq!(paths, PATHS);
    assert_eq!(info.parts.iter().map(|p| (p.instance, p.body)).collect::<Vec<_>>(), [(0, 0), (1, 1), (2, 2), (3, 1), (4, 2)]);
    let at: [[f64; 3]; 5] = [[0.0; 3], [15.0, 40.0, 0.0], [34.0, 40.0, 0.0], [15.0, -40.0, 0.0], [34.0, -40.0, 0.0]];
    for (k, p) in info.parts.iter().enumerate() {
        assert!((0..3).all(|i| p.lo[i] < p.hi[i] && p.lo[i] >= info.lo[i] - 0.01 && p.hi[i] <= info.hi[i] + 0.01), "{p:?} within {:?}..{:?}", info.lo, info.hi);
        assert!(near(centre(&vp, k), at[k], 0.01), "{p:?} about {:?}", at[k]);
        let size = [[24.0, 24.0, 6.0], [30.0, 6.0, 6.0], [8.0; 3]][p.body as usize];
        let slack = |i: usize| (p.hi[i] - p.lo[i]) as f64 - size[i];
        assert!((0..3).all(|i| slack(i) >= 0.0 && slack(i) <= 2.0), "{p:?}: {size:?}");
        assert_eq!(p.transmission, 0.0);
    }
    let srgb = |hex: u32| [(hex >> 16) as f32 / 255.0, (hex >> 8 & 255) as f32 / 255.0, (hex & 255) as f32 / 255.0];
    assert_eq!([info.parts[BASE].color, info.parts[1].color, info.parts[LEFT_TIP].color], [srgb(0xD02020), srgb(0x2040D0), srgb(0x20B040)]);
    let glass = vp.load_ink(&fixture("assembly.ink")).unwrap();
    let lens = glass.parts.iter().find(|p| p.path == "root/lens").expect("the lens is listed");
    assert!((lens.transmission - 0.9).abs() < 1e-6, "{lens:?}");
    let made = vp.load_ink(&fixture("materials.ink")).unwrap();
    let rows: Vec<(&str, &str, Option<&str>, bool)> =
        made.parts.iter().map(|p| (p.path.as_str(), p.body_name.as_str(), p.material.as_deref(), p.density_kg_m3.is_some())).collect();
    assert_eq!(
        &rows[..4],
        [
            ("root/left_arm", "arm", Some("aluminum-6061"), true),
            ("root/right_arm", "arm", Some("aluminum-6061"), true),
            ("root/pin", "pin", None, true),
            ("root/cap", "cap", Some("petg"), true)
        ]
    );
    assert_eq!(made.parts[3].density_kg_m3.map(f64::round), Some(1200.0));
    assert!(made.parts[4..].iter().all(|p| p.density_kg_m3.is_none() && p.material.is_none()), "{:?}", &made.parts[4..]);
    assert_ne!(info.sources, 0);
    assert_ne!(info.sources, glass.sources);
    assert_ne!(glass.sources, made.sources);
    assert_eq!(vp.reload().unwrap().sources, made.sources);
}

#[test]
fn selection_clears_from_the_rendered_picture_after_unload() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    let file = fixture("solid.ink");
    vp.input(Input::Look(LookMode::Plain));
    vp.load_ink(&file).unwrap();
    let (original, frame) = vp.snapshot(1).unwrap();
    assert!(frame.unwrap().complete);

    vp.set_selected_instances(&[0]);
    assert!(vp.snapshot(1).unwrap().0.rgba != original.rgba, "the block is highlighted before unload");
    vp.unload();
    vp.load_ink(&file).unwrap();
    assert!(vp.selected_instances().is_empty());
    let (reopened, frame) = vp.snapshot(1).unwrap();
    assert!(frame.unwrap().complete);
    assert!(reopened.rgba == original.rgba, "the reopened block has its unselected colours");
}

#[test]
fn selection_highlights_clear_and_ghosted_parts_in_both_looks() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
    let options = OpenOptions { fit_in_background: false, ..Default::default() };
    let info = vp.load_ink_with(&fixture("assembly.ink"), options).unwrap();
    let lens = info.parts.iter().find(|p| p.path == "root/lens").unwrap().instance;
    let left = info.parts.iter().find(|p| p.path == "root/left").unwrap().instance;
    let mut modes = vec![InstanceMode::Solid; info.parts.len()];
    modes[left as usize] = InstanceMode::Ghost;
    vp.set_instance_modes(&modes);

    let mid = 4 * (W * (H / 2) + W / 2) as usize;
    for (instance, target) in [(lens, [0.0, 0.0, 20.0]), (left, [30.0, 0.0, 0.0])] {
        vp.set_camera(CameraPose { target, yaw: -90.0, pitch: 0.0, distance: 100.0, fov: 45.0 });
        for look in [LookMode::Real, LookMode::Plain] {
            vp.input(Input::Look(look));
            let (original, frame) = vp.snapshot(64).unwrap();
            assert!(frame.unwrap().complete);
            assert_eq!(vp.pick(f64::from(W / 2) + 0.5, f64::from(H / 2) + 0.5).map(|p| p.instance), Some(instance));
            vp.set_selected_instances(&[instance]);
            let marked = vp.snapshot(1).unwrap().0;
            assert_eq!(marked.rgba[mid..mid + 4], original.rgba[mid..mid + 4], "{look:?}: instance {instance} preserves interior material");
            let outlined = (0..W).any(|x| {
                let p = 4 * (W * (H / 2) + x) as usize;
                marked.rgba[p..p + 4] != original.rgba[p..p + 4]
            });
            assert!(outlined, "{look:?}: instance {instance} has a silhouette outline");
            assert_eq!(marked.rgba[..4], original.rgba[..4], "{look:?}: distant background");
            vp.set_selected_instances(&[]);
            assert!(vp.snapshot(1).unwrap().0.rgba == original.rgba, "{look:?}: original pixels restored");
        }
    }
}

#[test]
fn selection_tints_and_outlines_a_part_without_redrawing_at_rest() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let file = fixture("assembly.ink");
    let options = OpenOptions { fit_in_background: false, ..Default::default() };
    for format in [wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureFormat::Rgba8Unorm] {
        let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
        let info = vp.load_ink_with(&file, options.clone()).unwrap();
        let left = info.parts.iter().find(|p| p.path == "root/left").unwrap().instance;
        let right = info.parts.iter().find(|p| p.path == "root/right").unwrap().instance;
        let pose = CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 0.0, distance: 100.0, fov: 45.0 };
        vp.set_camera(pose);
        let dx = (30.0 * f64::from(H) / (2.0 * pose.distance * (pose.fov.to_radians() / 2.0).tan())) as u32;
        let (on, other, y) = (W / 2 + dx, W / 2 - dx, H / 2);
        let texture = render_texture(&gpu, format);
        let target = texture.create_view(&Default::default());
        let read_target = || target_pixels(&gpu, &texture);
        let pixel = |rgba: &[u8], x, y| rgba.as_chunks::<4>().0[(y * W + x) as usize];
        for look in [LookMode::Real, LookMode::Plain] {
            vp.input(Input::Look(look));
            vp.snapshot(64).unwrap();
            assert!(vp.render_to(&target).unwrap().is_none());
            vp.set_selected_instances(&[u32::MAX, left, left]);
            let (marked, frame) = vp.snapshot(64).unwrap();
            let frame = frame.unwrap();
            assert!(frame.complete && frame.share == 1.0, "{format:?} {look:?}: {frame:?}");
            assert!(vp.wants_frame(), "the snapshot leaves the live window waiting for the highlight");
            assert_eq!(vp.selected_instances(), [left]);
            assert!(vp.render_to(&target).unwrap().is_none(), "presenting the highlight only composites");
            assert!(read_target() == marked.rgba, "{format:?} {look:?}: the live window shows the snapshot's highlight");

            vp.set_selected_instances(&[]);
            assert!(vp.wants_frame());
            assert!(vp.render_to(&target).unwrap().is_none(), "clearing only composites");
            let original = read_target();
            let mut pick = |x| vp.pick(f64::from(x) + 0.5, f64::from(y) + 0.5).map(|p| p.instance);
            assert_eq!(pick(on), Some(left));
            assert_eq!(pick(other), Some(right));
            assert_eq!(pixel(&marked.rgba, on, y), pixel(&original, on, y), "{look:?}: selected interior preserves real material");
            assert_eq!(pixel(&marked.rgba, other, y), pixel(&original, other, y), "{look:?}: unselected plate");
            assert_eq!(pixel(&marked.rgba, 0, 0), pixel(&original, 0, 0), "{look:?}: distant background");
            let halo = (W / 2..on).find(|&x| pixel(&marked.rgba, x, y) != pixel(&original, x, y)).expect("the selection has a silhouette");
            assert!(halo > W / 2);
            assert_eq!(pick(halo), None, "{look:?}: the halo starts outside the plate");
            let edge_in = (halo..=on).find(|&x| pick(x) == Some(left)).expect("plate edge adjacent to halo");
            assert!(edge_in - halo <= 3, "{look:?}: exterior outline + glow stays crisp (<= 3 px)");
            assert_eq!(pixel(&marked.rgba, edge_in, y), pixel(&original, edge_in, y), "{look:?}: pure-exterior outline preserves even the rim pixel");

            vp.set_selected_instances(&[left]);
            assert!(vp.wants_frame());
            assert!(vp.render_to(&target).unwrap().is_none(), "selecting only composites");
            assert!(read_target() == marked.rgba, "{format:?} {look:?}: snapshot and render agree");
            vp.set_selected_instances(&[left, left, u32::MAX]);
            assert!(!vp.wants_frame(), "the same valid selection leaves the resting picture alone");
            let (_, recomposited) = vp.snapshot(1).unwrap();
            assert_eq!(recomposited.unwrap().sample, frame.sample, "the resting sum is kept");

            vp.input(Input::Unselect);
            assert!(vp.selected_instances().is_empty() && vp.wants_frame());
            assert!(vp.render_to(&target).unwrap().is_none(), "unselecting only composites");
            assert!(read_target() == original, "{format:?} {look:?}: original pixels restored");
        }
        vp.set_selected_instances(&[left]);
        vp.reload().unwrap();
        assert_eq!(vp.selected_instances(), [left]);
        vp.load_ink(&file).unwrap();
        assert!(vp.selected_instances().is_empty());
    }
}

fn snapshot_async(vp: &mut Viewport, most: u32) -> Result<(Image, Option<ink_viewport::FrameInfo>), String> {
    vp.start_snapshot(most)?;
    finish_async(vp)
}

fn finish_async(vp: &mut Viewport) -> Result<(Image, Option<ink_viewport::FrameInfo>), String> {
    let began = Instant::now();
    loop {
        if let Some(done) = vp.poll_snapshot() {
            assert!(!vp.snapshot_pending() && vp.poll_snapshot().is_none(), "the result is given once");
            return done;
        }
        assert!(vp.snapshot_pending());
        assert!(vp.next_wake().is_some_and(|t| t <= Instant::now() + Duration::from_millis(2)), "the host is woken soon");
        assert!(began.elapsed() < Duration::from_secs(60), "the snapshot finishes");
    }
}

#[test]
fn an_async_snapshot_is_the_synchronous_ones_picture_and_leaves_the_live_composite_owed() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let file = fixture("assembly.ink");
    for format in [wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureFormat::Bgra8UnormSrgb] {
        let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
        let info = vp.load_ink_with(&file, OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
        let left = info.parts.iter().find(|p| p.path == "root/left").unwrap().instance;
        vp.set_camera(CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 0.0, distance: 100.0, fov: 45.0 });
        let texture = render_texture(&gpu, format);
        let target = texture.create_view(&Default::default());
        let mut green = vec![None; info.parts.len()];
        green[left as usize] = Some([0.0, 1.0, 0.0]);

        vp.snapshot(64).unwrap();
        vp.set_instance_colors(&green);
        let (sync, sync_frame) = vp.snapshot(1).unwrap();
        vp.set_instance_colors(&[]);
        vp.snapshot(64).unwrap();
        vp.set_instance_colors(&green);
        let (image, frame) = snapshot_async(&mut vp, 1).unwrap();
        let (frame, sync_frame) = (frame.unwrap(), sync_frame.unwrap());
        assert!(frame.complete && frame.share == 1.0 && frame.sample == sync_frame.sample, "{format:?}: {frame:?} against {sync_frame:?}");
        assert!(image == sync, "{format:?}: the async snapshot's pixels are the synchronous one's");
        assert!(coloured(&image.rgba) > 200, "{format:?}: the parts are in it");

        let resting = vp.snapshot(64).unwrap().1.unwrap();
        assert!(vp.render_to(&target).unwrap().is_none() && !vp.wants_frame());
        vp.start_snapshot(1).unwrap();
        assert!(!vp.wants_frame(), "{format:?}: a snapshot under way asks the live target for nothing");
        vp.cancel_snapshot();
        vp.set_selected_instances(&[left]);
        let (sync, _) = vp.snapshot(1).unwrap();
        assert!(vp.render_to(&target).unwrap().is_none());
        vp.set_selected_instances(&[]);
        assert!(vp.render_to(&target).unwrap().is_none() && !vp.wants_frame());
        vp.set_selected_instances(&[left]);
        assert!(vp.wants_frame());
        let (marked, frame) = snapshot_async(&mut vp, 1).unwrap();
        assert_eq!(frame.unwrap().sample, resting.sample, "{format:?}: the resting sum is kept");
        assert!(marked == sync, "{format:?}: the highlight is in both snapshots alike");
        assert!(vp.wants_frame(), "{format:?}: the snapshot leaves the live window waiting for the highlight");
        assert!(vp.render_to(&target).unwrap().is_none(), "{format:?}: presenting the highlight only composites");
        let live = target_pixels(&gpu, &texture);
        let live = if format == wgpu::TextureFormat::Bgra8UnormSrgb { live.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], p[3]]).collect() } else { live };
        assert!(live == marked.rgba, "{format:?}: the live window shows the snapshot's picture");
        assert!(!vp.wants_frame());
        assert!(vp.take_warnings().is_empty());
    }
}

#[test]
fn an_async_snapshot_is_cancelled_replaced_and_stopped_cleanly() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let texture = render_texture(&gpu, format);
    let target = texture.create_view(&Default::default());
    let file = fixture("solid.ink");
    let options = OpenOptions { fit_in_background: false, ..Default::default() };
    let mut vp = Viewport::new_in_memory(gpu, format, (W, H), 1.0);
    assert!(vp.poll_snapshot().is_none() && !vp.snapshot_pending());
    vp.load_ink_with(&file, options.clone()).unwrap();
    let (settled, _) = vp.snapshot(64).unwrap();

    for replace in [false, true] {
        vp.start_snapshot(1).unwrap();
        let _first = vp.poll_snapshot();
        if replace {
            vp.start_snapshot(1).unwrap();
            assert!(finish_async(&mut vp).unwrap().0 == settled, "the replacement is whole");
        } else {
            vp.cancel_snapshot();
            assert!(!vp.snapshot_pending() && vp.poll_snapshot().is_none());
            assert!(snapshot_async(&mut vp, 1).unwrap().0 == settled, "the next snapshot is whole");
        }
    }

    vp.set_ao(false);
    let (first, _) = vp.snapshot(1).unwrap();
    vp.set_ao(true);
    vp.snapshot(64).unwrap();
    vp.set_ao(false);
    vp.start_snapshot(1).unwrap();
    assert!(vp.poll_snapshot().is_none(), "the first poll begins the picture and does not wait for its band");
    vp.start_snapshot(1).unwrap();
    assert!(finish_async(&mut vp).unwrap().0 == first, "the replacement is the picture drawn without one before it");
    vp.set_ao(true);
    vp.snapshot(64).unwrap();

    vp.set_ao(false);
    vp.start_snapshot(64).unwrap();
    let mut done = None;
    for _ in 0..100_000 {
        if vp.submit_frame(&target).unwrap() == FrameSubmission::Pending {
            assert!(vp.poll_frame().is_ok())
        }
        if let Some(r) = vp.poll_snapshot() {
            done = Some(r);
            break;
        }
    }
    let (image, frame) = done.expect("the snapshot finishes beside live frames").unwrap();
    assert!(frame.unwrap().complete && coloured(&image.rgba) > 200);
    vp.set_ao(true);
    vp.snapshot(64).unwrap();

    vp.start_snapshot(1).unwrap();
    vp.unload();
    assert!(vp.snapshot_pending());
    let why = vp.poll_snapshot().unwrap().unwrap_err();
    assert!(why.contains("unloaded"), "{why}");
    assert!(!vp.snapshot_pending() && vp.poll_snapshot().is_none() && vp.next_wake().is_none());

    vp.load_ink_with(&file, options.clone()).unwrap();
    let (settled, _) = vp.snapshot(64).unwrap();
    vp.start_snapshot(1).unwrap();
    let first = vp.poll_snapshot();
    vp.unload();
    let (image, _) = first.unwrap_or_else(|| std::iter::repeat_with(|| vp.poll_snapshot()).find_map(|r| r).unwrap()).unwrap();
    assert!(image == settled, "the picture copied before the unload");

    vp.load_ink_with(&file, options.clone()).unwrap();
    vp.start_snapshot(4).unwrap();
    vp.load_ink_with(&file, options.clone()).unwrap();
    assert!(vp.poll_snapshot().unwrap().unwrap_err().contains("another model"));
    vp.snapshot(64).unwrap();
    vp.start_snapshot(4).unwrap();
    vp.input(Input::Resize { width: W / 2, height: H / 2 });
    assert!(vp.poll_snapshot().unwrap().unwrap_err().contains("resized"));
    assert!(!vp.snapshot_pending());
    let (small, _) = snapshot_async(&mut vp, 4).unwrap();
    assert_eq!((small.width, small.height), (W / 2, H / 2));
    assert!(coloured(&small.rgba) > 50);

    vp.start_snapshot(4).unwrap();
    vp.input(Input::Resize { width: W, height: H });
    vp.input(Input::Resize { width: W / 2, height: H / 2 });
    assert!(vp.poll_snapshot().unwrap().unwrap_err().contains("resized"));
    let warnings = vp.take_warnings();
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn an_async_snapshot_while_playing_is_of_its_own_moment_and_leaves_the_live_receipt_to_poll_frame() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu().filter(|g| g.timer) else {
        eprintln!("skipped: no GPU with timestamps on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    vp.load_ink_with(&fixture("turning.ink"), OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.input(Input::Look(LookMode::Plain));
    let target = render_target(&gpu, format);
    vp.input(Input::Play(Some(true)));
    vp.tick(0.1);
    let warm = vp.render_to(&target).unwrap().unwrap();
    assert!(warm.moving && warm.complete && warm.gpu_ms.is_some(), "{warm:?} warnings={:?}", vp.take_warnings());
    let near = |t: Option<f64>, of: f64| t.is_some_and(|t| (t - of).abs() < 1e-9);

    vp.tick(0.1);
    let live = vp.time();
    assert_eq!(vp.submit_frame(&target).unwrap(), FrameSubmission::Submitted);
    vp.tick(0.1);
    let moment = vp.time();
    let (image, frame) = snapshot_async(&mut vp, 1).unwrap();
    let frame = frame.unwrap();
    assert!(frame.moving && frame.complete && near(frame.time, moment), "the snapshot is of its own moment {moment}: {frame:?}");
    assert!(image.rgba.as_chunks::<4>().0.iter().filter(|p| p[..] != image.rgba[..4]).count() > 200, "the bar is in it");
    assert!(vp.frame_pending(), "the live receipt waits for poll_frame");
    let receipt = vp.poll_frame().unwrap().expect("the live picture's receipt");
    assert!(near(receipt.time, live), "the live picture's own receipt, of {live}: {receipt:?}");
    assert!(vp.poll_frame().unwrap().is_none() && !vp.frame_pending());

    vp.tick(0.1);
    let moment = vp.time();
    let (_, frame) = snapshot_async(&mut vp, 1).unwrap();
    assert!(near(frame.unwrap().time, moment), "{frame:?}");
    assert!(vp.poll_frame().unwrap().is_none() && !vp.frame_pending());

    vp.tick(0.1);
    vp.start_snapshot(1).unwrap();
    assert!(vp.poll_snapshot().is_none(), "its picture is queued");
    vp.cancel_snapshot();
    assert!(vp.frame_pending() && vp.submit_frame(&target).unwrap() == FrameSubmission::Pending);
    let began = Instant::now();
    while vp.frame_pending() {
        assert!(vp.poll_frame().unwrap().is_none(), "a cancelled snapshot's picture is no live receipt");
        assert!(began.elapsed() < Duration::from_secs(10));
    }
    vp.tick(0.1);
    assert_eq!(vp.submit_frame(&target).unwrap(), FrameSubmission::Submitted);
    gpu.try_wait().unwrap();
    assert!(vp.poll_frame().unwrap().is_some_and(|f| f.complete));
    let warnings = vp.take_warnings();
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_snapshot_of_a_changed_scene_leaves_the_live_target_owed_its_picture() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let texture = render_texture(&gpu, format);
    let target = texture.create_view(&Default::default());
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    vp.load_ink_with(&fixture("solid.ink"), OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.set_camera(CameraPose { target: [0.0; 3], yaw: -60.0, pitch: 30.0, distance: 60.0, fov: 40.0 });
    for look in [LookMode::Real, LookMode::Plain] {
        vp.input(Input::Look(look));
        let changes = if look == LookMode::Plain { 2 } else { 4 };
        for (k, waiting) in [false, true, false, true].into_iter().enumerate().take(changes) {
            vp.snapshot(64).unwrap();
            vp.render_to(&target).unwrap();
            assert!(!vp.wants_frame(), "{look:?}: the live target shows the settled picture");
            let before = target_pixels(&gpu, &texture);
            if k < 2 {
                vp.set_slice_plane(Some(SlicePlane { origin: [2.0 * k as f64 - 1.0, 0.0, 0.0], normal: [1.0, 0.0, 0.0] }));
            } else {
                vp.set_instance_colors(&[Some([0.0, 1.0, (k - 2) as f32])]);
            }
            let (image, _) = if waiting { vp.snapshot(64) } else { snapshot_async(&mut vp, 64) }.unwrap();
            assert!(image.rgba != before, "{look:?} {k}: the scene changed");
            assert!(vp.wants_frame(), "{look:?} {k} waiting {waiting}: the live target still shows the picture before");
            assert!(vp.render_to(&target).unwrap().is_none(), "{look:?} {k}: the picture is composited, not drawn again");
            assert!(target_pixels(&gpu, &texture) == image.rgba, "{look:?} {k}: the live target shows the snapshot's picture");
            assert!(!vp.wants_frame());
        }
        vp.set_slice_plane(None);
        vp.set_instance_colors(&[]);
    }
    let warnings = vp.take_warnings();
    assert!(warnings.is_empty(), "{warnings:?}");
}

fn greenest(rgba: &[u8], x: u32, y: u32) -> [u8; 4] {
    let px = |y: u32| rgba.as_chunks::<4>().0[(y * W + x) as usize];
    let greenness = |p: [u8; 4]| i32::from(p[1]) - i32::from(p[0].max(p[2]));
    (y - 3..=y + 3).map(px).max_by_key(|&p| greenness(p)).unwrap()
}

#[test]
fn arrows_lie_over_the_model_and_show_faint_where_it_hides_them() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let file = fixture("solid.ink");
    let options = OpenOptions { fit_in_background: false, ..Default::default() };
    let pose = CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 0.0, distance: 40.0, fov: 45.0 };
    let green = [0.1, 0.9, 0.2];
    let front = Arrow { origin: [-4.0, -15.0, 0.0], vector: [8.0, 0.0, 0.0], color: green };
    let k = 55.0 / 25.0;
    let behind = Arrow { origin: [-4.0 * k, 15.0, 0.0], vector: [8.0 * k, 0.0, 0.0], color: green };
    let raise = 6.6;
    let clear = Arrow { origin: [-4.0 * k, 15.0, raise], ..behind };
    let clear_row = (f64::from(H) / 2.0 * (1.0 - raise / 55.0 / (pose.fov.to_radians() / 2.0).tan())) as u32;
    let (x, y) = (W / 2, H / 2);
    for format in [wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureFormat::Rgba8Unorm] {
        let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
        vp.load_ink_with(&file, options.clone()).unwrap();
        vp.set_camera(pose);
        let texture = render_texture(&gpu, format);
        let target = texture.create_view(&Default::default());
        let read_target = || target_pixels(&gpu, &texture);
        for look in [LookMode::Real, LookMode::Plain] {
            vp.input(Input::Look(look));
            let (original, frame) = vp.snapshot(64).unwrap();
            let frame = frame.unwrap();
            assert!(frame.complete && frame.share == 1.0, "{format:?} {look:?}: {frame:?}");
            assert!(vp.render_to(&target).unwrap().is_none());
            let live = read_target();
            assert!(!green_pixel(greenest(&original.rgba, x, y)), "{format:?} {look:?}: the block is not green");

            vp.set_arrows(&[front]);
            assert_eq!(vp.arrows(), [front]);
            assert!(vp.wants_frame(), "{format:?} {look:?}: the arrow is owed to the window");
            let (shown, again) = vp.snapshot(64).unwrap();
            assert_eq!(again.unwrap().sample, frame.sample, "{format:?} {look:?}: the resting sum is kept, not drawn again");
            assert!(vp.render_to(&target).unwrap().is_none(), "{format:?} {look:?}: an arrow only composites");
            assert!(read_target() == shown.rgba, "{format:?} {look:?}: the live window shows the snapshot's arrow");
            let near = greenest(&shown.rgba, x, y);
            assert!(green_pixel(near), "{format:?} {look:?}: the arrow in front is drawn: {near:?}");
            assert_eq!(shown.rgba[..4], original.rgba[..4], "{format:?} {look:?}: the corner is untouched");
            let changed = differ(&shown, &original, 0);
            assert!((50..3000).contains(&changed), "{format:?} {look:?}: {changed} pixels changed");
            vp.set_arrows(&[front, Arrow { vector: [0.0; 3], ..front }, Arrow { origin: [f64::NAN, 0.0, 0.0], ..front }]);
            assert!(!vp.wants_frame(), "{format:?} {look:?}: the same arrows leave the picture alone");

            vp.set_arrows(&[behind]);
            let hidden = greenest(&vp.snapshot(1).unwrap().0.rgba, x, y);
            let gain = |p: [u8; 4]| i32::from(p[1]) - i32::from(greenest(&original.rgba, x, y)[1]);
            assert!(!green_pixel(hidden) && gain(hidden) >= 8, "{format:?} {look:?}: an arrow behind is faint, and there: {hidden:?}");
            assert!(gain(near) > gain(hidden) + 40, "{format:?} {look:?}: in front {near:?}, behind {hidden:?}");
            vp.set_arrows(&[clear]);
            let open = greenest(&vp.snapshot(1).unwrap().0.rgba, x, clear_row);
            assert!(green_pixel(open), "{format:?} {look:?}: as far, with nothing in front, it is whole: {open:?}");

            vp.set_arrows(&[]);
            assert!(vp.arrows().is_empty() && vp.wants_frame());
            assert!(vp.render_to(&target).unwrap().is_none(), "{format:?} {look:?}: clearing only composites");
            assert!(read_target() == live, "{format:?} {look:?}: the original pixels restored");
            assert!(vp.snapshot(1).unwrap().0.rgba == original.rgba, "{format:?} {look:?}: and in a snapshot");
        }
        vp.set_arrows(&[front]);
        vp.reload().unwrap();
        assert_eq!(vp.arrows(), [front]);
        assert!(green_pixel(greenest(&vp.snapshot(64).unwrap().0.rgba, x, y)), "{format:?}: the arrow is drawn on the model read again");
        vp.unload();
        assert!(vp.arrows().is_empty());
        vp.set_arrows(&[front]);
        vp.load_ink_with(&file, options.clone()).unwrap();
        assert!(vp.arrows().is_empty(), "{format:?}: a new file starts with none");
        vp.load_ink_in_background(&file, options.clone());
        vp.set_arrows(&[front]);
        assert!(matches!(next_event(&mut vp, Duration::from_secs(30)), Some(Event::Loaded(_))));
        assert_eq!(vp.arrows(), [front]);
        vp.set_camera(pose);
        assert!(green_pixel(greenest(&vp.snapshot(64).unwrap().0.rgba, x, y)), "{format:?}: the arrow set while loading is drawn");
    }
}

fn the_block_end_on() -> CameraPose {
    CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 0.0, distance: 40.0, fov: 45.0 }
}

#[test]
fn crossing_faint_arrows_show_the_same_in_either_order() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&fixture("solid.ink"), OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.set_camera(the_block_end_on());
    let (original, _) = vp.snapshot(64).unwrap();
    let across = Arrow { origin: [-8.0, 15.0, 0.0], vector: [16.0, 0.0, 0.0], color: [0.1, 0.9, 0.2] };
    let up = Arrow { origin: [0.0, 18.0, -2.5], vector: [0.0, 0.0, 5.0], color: [0.2, 0.3, 0.95] };
    let mut shown = Vec::new();
    for arrows in [[across, up], [up, across]] {
        vp.set_arrows(&arrows);
        shown.push(vp.snapshot(1).unwrap().0);
    }
    let middle = |img: &Image| img.rgba.as_chunks::<4>().0[(H / 2 * W + W / 2) as usize];
    assert!(middle(&shown[0]) != middle(&original), "the arrows are drawn where they cross");
    assert!(!green_pixel(middle(&shown[0])), "and faint there: {:?}", middle(&shown[0]));
    assert!(differ(&shown[0], &shown[1], 0) == 0, "{} pixels differ by the order given", differ(&shown[0], &shown[1], 0));
}

#[test]
fn arrows_are_drawn_to_one_level_of_a_larger_texture() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: 2 * W, height: 2 * H, depth_or_array_layers: 1 },
        mip_level_count: 2,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let level = texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level: 1, mip_level_count: Some(1), ..Default::default() });
    let read_level = || {
        use ink_viewport::readback::{fetch, landing};
        let dst = landing(&gpu.device, u64::from(W * H * 4));
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 1, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &dst, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(W * 4), rows_per_image: Some(H) } },
            wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
        );
        fetch(&gpu.device, &gpu.queue, enc, &dst)
    };
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    vp.load_ink_with(&fixture("solid.ink"), OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.set_camera(the_block_end_on());
    let front = Arrow { origin: [-4.0, -15.0, 0.0], vector: [8.0, 0.0, 0.0], color: [0.1, 0.9, 0.2] };
    vp.set_arrows(&[front]);
    assert!(vp.render_to(&level).unwrap().is_some(), "a fresh picture");
    assert!(green_pixel(greenest(&read_level(), W / 2, H / 2)), "drawn with the arrow");
    assert!(vp.take_warnings().iter().all(|w| !w.contains("arrows")));
    assert!(vp.snapshot(64).unwrap().1.unwrap().complete);
    vp.set_arrows(&[front, Arrow { origin: [-4.0, -15.0, 1.0], ..front }]);
    let (shown, _) = vp.snapshot(1).unwrap();
    assert!(vp.render_to(&level).unwrap().is_none(), "shown again");
    assert!(read_level() == shown.rgba, "the level shows the snapshot's arrows");
}

#[test]
fn arrows_the_device_cannot_hold_are_refused_and_fewer_drawn_after() {
    let _one = one_at_a_time();
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() }))
    else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let most = 16 << 20;
    let mut desc = Gpu::device_descriptor(&adapter);
    (desc.required_limits.max_buffer_size, desc.required_limits.max_storage_buffer_binding_size) = (most, most);
    let (device, queue) = pollster::block_on(adapter.request_device(&desc)).unwrap();
    let gpu = Arc::new(Gpu::from_shared(SharedGpu { device, queue, adapter: Some(adapter), info: None, pipeline_cache: None }));
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&fixture("solid.ink"), OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.set_camera(the_block_end_on());
    let (original, _) = vp.snapshot(64).unwrap();
    vp.take_warnings();
    let bare = vp.memory().picture;
    let front = Arrow { origin: [-4.0, -15.0, 0.0], vector: [8.0, 0.0, 0.0], color: [0.1, 0.9, 0.2] };
    vp.set_arrows(&[front]);
    let one = vp.snapshot(1).unwrap().0;
    assert!(green_pixel(greenest(&one.rgba, W / 2, H / 2)));
    let held = vp.memory().picture;
    assert_eq!(held, bare + 64 + 4 * u64::from(W * H), "one record and the window's depth");

    let many: Vec<Arrow> = (0..(most / 64 + 1)).map(|k| Arrow { origin: [-4.0, -15.0, k as f64 * 1e-3], ..front }).collect();
    vp.set_arrows(&many);
    assert_eq!(vp.arrows().len(), many.len());
    assert!(vp.snapshot(1).unwrap().0.rgba == original.rgba, "refused: none drawn");
    let said = vp.take_warnings();
    assert!(said.iter().filter(|w| w.contains("arrows") && w.contains("max_buffer_size")).count() == 1, "said once: {said:?}");
    assert_eq!(vp.memory().picture, held, "what was held kept, nothing counted that was not made");
    assert!(vp.snapshot(1).unwrap().0.rgba == original.rgba);
    assert!(vp.take_warnings().iter().all(|w| !w.contains("arrows")), "said once, not each picture");

    vp.set_arrows(&many[..2]);
    let two = vp.snapshot(1).unwrap().0;
    assert!(green_pixel(greenest(&two.rgba, W / 2, H / 2)));
    assert_eq!(vp.memory().picture, bare + 2 * 64 + 4 * u64::from(W * H));
    assert!(vp.take_warnings().iter().all(|w| !w.contains("arrows")));
}

#[test]
fn instance_colors_replace_paint_in_live_frames_and_snapshots() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let texture = render_texture(&gpu, format);
    let target = texture.create_view(&Default::default());
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    let file = fixture("assembly.ink");
    let info = vp.load_ink_with(&file, OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    let left = info.parts.iter().find(|p| p.path == "root/left").unwrap().instance;
    let right = info.parts.iter().find(|p| p.path == "root/right").unwrap().instance;
    let original_colors = vec![None; info.parts.len()];
    let mut green = original_colors.clone();
    green[left as usize] = Some([0.0, 1.0, 0.0]);

    let pose = CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 0.0, distance: 100.0, fov: 45.0 };
    vp.set_camera(pose);
    let dx = (30.0 * f64::from(H) / (2.0 * pose.distance * (pose.fov.to_radians() / 2.0).tan())) as u32;
    let (on, other, y) = (W / 2 + dx, W / 2 - dx, H / 2);
    let pixel = |rgba: &[u8], x, y| rgba.as_chunks::<4>().0[(y * W + x) as usize];
    let pick = |vp: &mut Viewport, x| vp.pick(f64::from(x) + 0.5, f64::from(y) + 0.5).map(|p| p.instance);

    for (mode, look) in [(LookMode::Real, ink_viewport::Look::Real), (LookMode::Draft, ink_viewport::Look::Draft)] {
        vp.input(Input::Look(mode));
        let (original, frame) = vp.snapshot(1).unwrap();
        assert!(frame.is_some_and(|f| f.look == look && f.complete));
        assert_eq!((pick(&mut vp, on), pick(&mut vp, other)), (Some(left), Some(right)));

        vp.set_instance_colors(&green);
        assert_eq!(vp.instance_colors(), green);
        assert!(vp.wants_frame());
        let (painted, frame) = vp.snapshot(1).unwrap();
        assert!(frame.is_some_and(|f| f.look == look && f.complete));
        for row in y - 2..=y + 2 {
            assert!(green_pixel(pixel(&painted.rgba, on, row)), "{mode:?}: the left plate is green");
            assert!(!green_pixel(pixel(&original.rgba, on, row)), "{mode:?}: the left plate's own paint has no green");
            assert_eq!(pixel(&painted.rgba, other, row), pixel(&original.rgba, other, row), "{mode:?}: the right plate keeps its paint");
        }

        let resting = vp.snapshot(64).unwrap().1.unwrap();
        show_live(&mut vp, &target);
        let mut same = green.clone();
        same[left as usize] = Some([-1.0, 2.0, 0.0]);
        same[right as usize] = Some([0.0, f32::NAN, 0.0]);
        same.push(Some([1.0; 3]));
        vp.set_instance_colors(&same);
        assert!(!vp.wants_frame(), "{mode:?}: equivalent overrides leave the resting frame alone");
        assert_eq!(vp.snapshot(1).unwrap().1.unwrap().sample, resting.sample);

        vp.set_instance_colors(&[]);
        assert_eq!(vp.instance_colors(), original_colors);
        assert!(vp.snapshot(1).unwrap().0.rgba == original.rgba, "{mode:?}: clearing restores the original picture exactly");

        vp.set_instance_colors(&green);
        assert!(vp.render_to(&target).unwrap().is_some_and(|f| f.look == look && f.complete));
        assert!(green_pixel(pixel(&target_pixels(&gpu, &texture), on, y)), "{mode:?}: the live target shows the override");
        vp.set_instance_colors(&[]);
    }

    vp.set_instance_colors(&green);
    let solid = vp.snapshot(1).unwrap().0;
    let mut modes = vec![InstanceMode::Solid; info.parts.len()];
    modes[left as usize] = InstanceMode::Ghost;
    vp.set_instance_modes(&modes);
    let ghost = vp.snapshot(1).unwrap().0;
    assert_eq!(pick(&mut vp, on), Some(left));
    assert!(!green_pixel(pixel(&ghost.rgba, on, y)));
    modes[left as usize] = InstanceMode::Hidden;
    vp.set_instance_modes(&modes);
    let hidden = vp.snapshot(1).unwrap().0;
    assert_eq!(pick(&mut vp, on), None);
    assert_ne!(pixel(&ghost.rgba, on, y), pixel(&hidden.rgba, on, y));
    vp.set_instance_modes(&[]);
    vp.set_selected_instances(&[left]);
    let selected = vp.snapshot(1).unwrap().0;
    assert_eq!(pixel(&selected.rgba, on, y), pixel(&solid.rgba, on, y), "selected interior keeps its material color");
    assert!((W / 2..on).any(|x| pixel(&selected.rgba, x, y) != pixel(&solid.rgba, x, y)), "selected part has a silhouette outline");
    assert_eq!(pixel(&selected.rgba, other, y), pixel(&solid.rgba, other, y));
    assert_eq!(vp.instance_colors(), green);
    vp.set_selected_instances(&[]);
    assert!(green_pixel(pixel(&vp.snapshot(1).unwrap().0.rgba, on, y)), "visibility and selection leave the color override in place");

    vp.reload().unwrap();
    assert_eq!(vp.instance_colors(), green);
    assert!(green_pixel(pixel(&vp.snapshot(1).unwrap().0.rgba, on, y)));
    vp.unload();
    assert!(vp.instance_colors().is_empty());
    vp.load_ink(&file).unwrap();
    assert_eq!(vp.instance_colors(), original_colors);
}

#[test]
fn the_eye_goes_where_a_host_puts_it_and_frames_what_it_asks() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    assert!(vp.camera().is_none(), "no model, no eye");
    let info = vp.load_ink(&fixture("subsystems.ink")).unwrap();
    let whole = std::array::from_fn(|k| 0.5 * (info.lo[k] + info.hi[k]) as f64);
    let start = vp.camera().expect("a model shown has an eye");
    assert!(near(start.target, whole, 1e-3) && (start.yaw, start.pitch) == (-55.0, 30.0) && (start.fov - 30.0).abs() < 1e-9, "the opening view: {start:?}");
    let (first, _) = vp.snapshot(64).unwrap();

    let tip = centre(&vp, RIGHT_TIP);
    let pose = CameraPose { target: tip, yaw: -90.0, pitch: 10.0, distance: 120.0, fov: 30.0 };
    vp.set_camera(pose);
    let back = vp.camera().unwrap();
    assert!(near(back.target, pose.target, 1e-6) && near(back.eye(), pose.eye(), 1e-6) && (back.yaw, back.pitch) == (-90.0, 10.0), "{back:?}");
    assert!((back.distance - 120.0).abs() < 1e-6 && (back.fov - 30.0).abs() < 1e-9);
    assert!(vp.wants_frame());
    let (img, _) = vp.snapshot(64).unwrap();
    assert_ne!(img.rgba, first.rgba, "the picture moved");
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[RIGHT_TIP]), "the target is at the picture's middle");
    let green = colours(&img)[2];
    vp.set_camera(CameraPose { fov: 15.0, ..pose });
    let (img, _) = vp.snapshot(64).unwrap();
    assert!(colours(&img)[2] > 3 * green, "{} against {green}", colours(&img)[2]);
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[RIGHT_TIP]));
    vp.set_camera(pose);

    vp.set_view_preset(ViewPreset::Top);
    assert!(vp.wants_frame());
    settle(&mut vp);
    let top = vp.camera().unwrap();
    assert!(near(top.target, whole, 1e-3) && (top.yaw, top.pitch) == ViewPreset::Top.angles(), "{top:?}");
    assert!(top.eye()[2] > whole[2] + 100.0, "from above: {top:?}");
    let (img, _) = vp.snapshot(64).unwrap();
    assert!(colours(&img).iter().all(|&n| n > 100), "every part in the picture: {:?}", colours(&img));

    assert!(vp.focus_part(PATHS[LEFT_TIP]));
    assert_eq!(vp.focus(), Some(PATHS[LEFT_TIP]));
    settle(&mut vp);
    let on = vp.camera().unwrap();
    assert!(near(on.target, centre(&vp, LEFT_TIP), 1e-3) && (on.yaw, on.pitch) == ViewPreset::Top.angles(), "{on:?}");
    let (img, _) = vp.snapshot(64).unwrap();
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[LEFT_TIP]));
    assert!(colours(&img)[2] > (W * H / 8) as usize, "the tip fills the picture: {:?}", colours(&img));
    vp.set_view_preset(ViewPreset::Front);
    settle(&mut vp);
    let front = vp.camera().unwrap();
    assert!(near(front.target, centre(&vp, LEFT_TIP), 1e-3) && (front.yaw, front.pitch) == (-90.0, 0.0) && front.eye()[1] < 40.0, "{front:?}");
    vp.snapshot(64).unwrap();
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[LEFT_TIP]));
    assert!(vp.focus_part("root/right"));
    settle(&mut vp);
    let arm = vp.camera().unwrap();
    let (link, tip) = (&info.parts[3], &info.parts[RIGHT_TIP]);
    let both: [f64; 3] = std::array::from_fn(|k| 0.5 * (link.lo[k].min(tip.lo[k]) + link.hi[k].max(tip.hi[k])) as f64);
    assert!(near(arm.target, both, 1e-3), "{arm:?} at {both:?}");
    assert!(!vp.focus_part("root/middle") && !vp.focus_part("root/righ"));
    assert_eq!((vp.camera().unwrap(), vp.focus()), (arm, Some("root/right")));
    vp.input(Input::Home);
    settle(&mut vp);
    assert!(near(vp.camera().unwrap().eye(), start.eye(), 1e-6));
}

#[test]
fn a_moving_parts_bounds_are_where_it_is_at_the_time_shown() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let info = vp.load_ink(&fixture("moving.ink")).unwrap();
    let slider = info.parts.iter().find(|p| p.path == "root/slider").expect("listed");
    assert!(((slider.lo[0] + slider.hi[0]) / 2.0).abs() < 0.01, "at the first moment, at x = 0: {slider:?}");
    for t in [1.0, 0.5] {
        vp.set_time(t);
        let (lo, hi) = vp.bounds_of("root/slider").unwrap();
        assert!(((lo[0] + hi[0]) / 2.0 - 10.0 * t as f32).abs() < 0.01, "at {t} s: {lo:?}..{hi:?}");
        assert!(vp.focus_part("root/slider"));
        settle(&mut vp);
        assert!((vp.camera().unwrap().target[0] - 10.0 * t).abs() < 0.01);
    }
}

/// A host's window left alone, till nothing more is coming: it draws where a frame is wanted, and else sleeps to `next_wake`.
#[track_caller]
fn left_alone(vp: &mut Viewport, target: &wgpu::TextureView) {
    let t = Instant::now();
    while vp.wants_frame() || vp.upgrading() {
        assert!(t.elapsed().as_secs() < 120, "it never came to rest: wants a frame {}, upgrading {}", vp.wants_frame(), vp.upgrading());
        vp.poll_watch();
        vp.tick(0.0);
        if vp.wants_frame() {
            vp.render_to(target).unwrap();
        } else {
            std::thread::sleep(vp.next_wake().map_or(Duration::ZERO, |at| at.saturating_duration_since(Instant::now())));
        }
    }
}

/// While the shaders that march it are made, a ghost drawn from a formula is a film (lit/sheets.wgsl `film_box`): none is left in a
/// window nobody touches, nor in a snapshot.
#[test]
fn a_ghosts_film_gives_way_to_its_formula() {
    let _one = one_at_a_time();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    // At rest on a device of its own, whose shaders for a ghost are not made yet, as its parts are made ghosts.
    let ghosts = || {
        let gpu = host::host_gpu()?;
        let live = render_texture(&gpu, format);
        let target = live.create_view(&Default::default());
        let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
        vp.load_ink_with(&fixture("moving.ink"), OpenOptions { fit: false, ..Default::default() }).unwrap();
        left_alone(&mut vp, &target);
        vp.set_instance_modes(&[InstanceMode::Ghost; 2]);
        Some((vp, gpu, live, target))
    };
    let Some((mut vp, gpu, live, target)) = ghosts() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    left_alone(&mut vp, &target);
    let shown = target_pixels(&gpu, &live);
    let exact = vp.snapshot(16).unwrap().0;
    let (mut vp, ..) = ghosts().unwrap();
    vp.start_snapshot(16).unwrap();
    let kept = std::iter::repeat_with(|| vp.poll_snapshot()).find_map(|r| r).unwrap().unwrap().0;
    let off = |rgba: &[u8]| rgba.iter().zip(&exact.rgba).filter(|(a, b)| a.abs_diff(**b) > 4).count();
    assert_eq!((off(&shown), off(&kept.rgba)), (0, 0), "a film in the window left alone, or in the snapshot asked for as the ghosts came");
}

#[test]
fn parts_isolated_ghosted_and_hidden_without_a_reload() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use InstanceMode::{Ghost, Hidden, Solid};
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let opts = ink_viewport::OpenOptions { fit_in_background: false, ..Default::default() };
    let info = vp.load_ink_with(&fixture("subsystems.ink"), opts).unwrap();
    assert_eq!(info.fitted_bodies, info.bodies, "all still bodies fitted: {info:?}");
    vp.set_camera(CameraPose { target: [34.0, 0.0, 0.0], yaw: -90.0, pitch: 0.0, distance: 150.0, fov: 30.0 });
    let (all, _) = vp.snapshot(64).unwrap();
    let c0 = colours(&all);
    assert!(c0.iter().all(|&n| n > 50), "{c0:?}");
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[RIGHT_TIP]));
    let (made, bytes) = (ink_viewport::lit::SHADERS_MADE.load(std::sync::atomic::Ordering::Relaxed), vp.memory().model);
    let modes = |m: &[(usize, InstanceMode)]| {
        let mut out = [Solid; 5];
        for &(k, x) in m {
            out[k] = x;
        }
        out
    };

    vp.set_instance_modes(&modes(&[(RIGHT_TIP, Hidden)]));
    assert_eq!(vp.instance_modes(), modes(&[(RIGHT_TIP, Hidden)]));
    assert!(vp.wants_frame(), "a new picture is wanted");
    vp.snapshot(64).unwrap();
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[LEFT_TIP]), "seen past the hidden tip");
    vp.set_instance_modes(&modes(&[(LEFT_TIP, Hidden), (RIGHT_TIP, Hidden)]));
    let (hidden, _) = vp.snapshot(64).unwrap();
    assert_eq!(colours(&hidden)[2], 0, "no tip drawn");
    assert_eq!(middle(&mut vp), None, "nothing to pick where the tips were");
    vp.set_instance_modes(&modes(&[(BASE, Hidden)]));
    let (img, _) = vp.snapshot(64).unwrap();
    assert_eq!(colours(&img)[0], 0, "no base drawn");

    vp.set_instance_modes(&modes(&[(RIGHT_TIP, Ghost)]));
    let (img, _) = vp.snapshot(64).unwrap();
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[LEFT_TIP]), "the solid tip behind the ghost is picked");
    assert!(colours(&img)[2] > 50, "the left tip is seen through the ghost: {:?}", colours(&img));
    vp.set_instance_modes(&modes(&[(LEFT_TIP, Ghost), (RIGHT_TIP, Ghost)]));
    let (ghosts, _) = vp.snapshot(64).unwrap();
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[RIGHT_TIP]), "a ghost is picked where nothing solid is behind it");
    assert_eq!(colours(&ghosts)[2], 0);
    let film: Vec<usize> = (0..(W * H) as usize).filter(|&i| ghosts.rgba[4 * i..4 * i + 3] != hidden.rgba[4 * i..4 * i + 3]).collect();
    assert!(film.len() > 500, "the ghosts are drawn: {} pixels", film.len());
    let most = film.iter().map(|&i| (0..3).map(|c| ghosts.rgba[4 * i + c].abs_diff(hidden.rgba[4 * i + c])).max().unwrap()).max().unwrap();
    assert!(most < 120, "faintly: at most {most} levels from what is behind");

    vp.set_focus_prefix(Some("root/left"));
    assert_eq!(vp.instance_modes(), [Ghost, Solid, Solid, Ghost, Ghost]);
    assert_eq!(vp.focus(), Some("root/left"));
    let (img, _) = vp.snapshot(64).unwrap();
    let c = colours(&img);
    assert!(c[0] == 0 && c[1] > 20 && c[2] > 50, "the base a ghost, the left arm solid: {c:?}");
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[LEFT_TIP]));
    vp.input(Input::Look(LookMode::Plain));
    vp.snapshot(4).unwrap();
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[LEFT_TIP]));
    vp.input(Input::Look(LookMode::Real));

    vp.reset_visibility();
    assert_eq!((vp.instance_modes(), vp.focus()), ([Solid; 5].to_vec(), None));
    let (img, _) = vp.snapshot(64).unwrap();
    let off = img.rgba.iter().zip(&all.rgba).filter(|(a, b)| a.abs_diff(**b) > 2).count();
    assert!(off < 50, "the picture as before: {off} values differ");
    assert_eq!(middle(&mut vp).as_deref(), Some(PATHS[RIGHT_TIP]));
    assert_eq!(ink_viewport::lit::SHADERS_MADE.load(std::sync::atomic::Ordering::Relaxed), made, "no shader made");
    assert_eq!(vp.memory().model, bytes, "the model as it was on the GPU");
    assert!(!vp.busy());
}

#[test]
fn a_ghost_casts_no_shadow() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink(&fixture("subsystems.ink")).unwrap();
    assert!(vp.focus_part(PATHS[BASE]));
    settle(&mut vp);
    let (solid, _) = vp.snapshot(64).unwrap();
    let mut modes = [InstanceMode::Solid; 5];
    modes[BASE] = InstanceMode::Hidden;
    vp.set_instance_modes(&modes);
    let (hidden, _) = vp.snapshot(64).unwrap();
    modes[BASE] = InstanceMode::Ghost;
    vp.set_instance_modes(&modes);
    let (ghost, _) = vp.snapshot(64).unwrap();
    let (mut floor, mut shadowed, mut off) = (0, 0, 0);
    let lum = |img: &Image, i: usize| img.rgba[4 * i..4 * i + 3].iter().map(|&v| v as i32).sum::<i32>();
    for y in (2..H).step_by(6) {
        for x in (2..W).step_by(6) {
            if vp.pick(x as f64 + 0.5, y as f64 + 0.5).is_some() {
                continue;
            }
            let i = (y * W + x) as usize;
            floor += 1;
            off += usize::from((lum(&ghost, i) - lum(&hidden, i)).abs() > 24);
            // (Twice what the ghost may darken: the studio floor's lamp shadow is a light one,
            // shade.wgsl `FLOOR_KEY`, its shade mostly the map's round the base.)
            shadowed += usize::from(lum(&hidden, i) - lum(&solid, i) > 48);
        }
    }
    assert!(floor > 300, "{floor} samples of the floor");
    assert!(shadowed > 20, "the solid base's shadow: {shadowed} of {floor}");
    assert!(off <= floor / 200, "the ghost darkens {off} of {floor} samples of the floor");
}

#[test]
fn contact_darkening_stays_in_real_resting_frames_and_respects_visibility() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let info = vp.load_ink_with(&fixture("contact.ink"), OpenOptions { fit_in_background: false, fit_seconds: 0.0, ..Default::default() }).unwrap();
    assert_eq!(info.fitted_bodies, 2, "{info:?}");
    vp.set_camera(CameraPose { target: [0.0, 0.0, 7.0], yaw: -90.0, pitch: 65.0, distance: 108.0, fov: 30.0 });
    assert!(vp.ao());
    let (on, f) = vp.snapshot(64).unwrap();
    assert!(f.is_some_and(|f| f.complete && f.sample == 16), "{f:?}");

    let [mut pocket, mut joint, mut open] = [Vec::new(), Vec::new(), Vec::new()];
    for y in (72..128).step_by(2) {
        for x in (65..90).chain(122..132).chain(218..234).step_by(2) {
            let i = (y * W + x) as usize;
            let Some(p) = vp.pick(x as f64 + 0.5, y as f64 + 0.5) else { continue };
            let [a, b, z] = p.at;
            if p.part != "root/plate" || b.abs() > 8.0 {
                continue;
            }
            if (18.9..20.2).contains(&a) && z.abs() < 0.2 {
                pocket.push(i);
            }
            if (-10.3..-9.0).contains(&a) && (z - 7.0).abs() < 0.2 {
                joint.push(i);
            }
            if (-26.0..-21.0).contains(&a) && (z - 7.0).abs() < 0.2 {
                open.push(i);
            }
        }
    }
    assert!([&pocket, &joint, &open].iter().all(|p| p.len() >= 16), "patch pixels {}, {}, {}", pocket.len(), joint.len(), open.len());
    let difference = |a: &Image, b: &Image, patch: &[usize]| {
        patch.iter().map(|&i| (0..3).map(|c| i32::from(a.rgba[4 * i + c]) - i32::from(b.rgba[4 * i + c])).sum::<i32>()).sum::<i32>() as f64 / (3 * patch.len()) as f64
    };

    vp.set_ao(false);
    assert!(!vp.ao() && vp.wants_frame());
    let (_, first) = vp.snapshot(1).unwrap();
    assert_eq!(first.unwrap().sample, 1, "changing AO restarts the sum");
    let (off, _) = vp.snapshot(64).unwrap();
    let [cavity, contact, exposed] = [&pocket, &joint, &open].map(|patch| difference(&off, &on, patch));
    eprintln!("AO darkening, mean RGB levels: cavity {cavity:.2}, contact {contact:.2}, open {exposed:.2}");
    assert!(cavity > 2.5 && contact > 5.0 && exposed.abs() < 0.5);
    assert!(open.iter().all(|&i| (0..3).all(|c| off.rgba[4 * i + c].abs_diff(on.rgba[4 * i + c]) <= 1)), "AO speckles the open plate");

    for mode in [InstanceMode::Hidden, InstanceMode::Ghost] {
        vp.set_instance_modes(&[InstanceMode::Solid, mode]);
        let (off, _) = vp.snapshot(64).unwrap();
        vp.set_ao(true);
        let (on, _) = vp.snapshot(64).unwrap();
        assert!(difference(&off, &on, &joint).abs() < 0.5, "{mode:?} wall occludes the plate");
        assert!(difference(&off, &on, &pocket) > 2.5, "{mode:?} wall removed the plate's own occlusion");
        vp.set_ao(false);
    }

    vp.set_instance_modes(&[InstanceMode::Solid; 2]);
    vp.set_camera(CameraPose { target: [-31.3, 0.0, -7.0], yaw: -145.0, pitch: 55.0, distance: 62.0, fov: 35.0 });
    let (off, _) = vp.snapshot(64).unwrap();
    let mut floor = Vec::new();
    for y in 96..104 {
        for x in 157..163 {
            assert!(vp.pick(x as f64 + 0.5, y as f64 + 0.5).is_none());
            floor.push((y * W + x) as usize);
        }
    }
    vp.set_ao(true);
    let (on, _) = vp.snapshot(64).unwrap();
    // The floor's shade is its map's (lit/ground.rs), AO or none: AO casts no short rays off it.
    assert!(floor.iter().all(|&i| (0..3).all(|c| off.rgba[4 * i + c].abs_diff(on.rgba[4 * i + c]) <= 1)), "AO darkens the floor, which is its map's");
    vp.set_ao(false);
    vp.set_instance_modes(&[InstanceMode::Hidden, InstanceMode::Solid]);
    let (bare, _) = vp.snapshot(64).unwrap();
    vp.set_instance_modes(&[InstanceMode::Solid; 2]);
    vp.set_ao(true);
    let ground = difference(&bare, &off, &floor);
    eprintln!("the plate's darkening of the floor near its edge, mean RGB levels {ground:.2}");
    assert!(ground > 0.5, "the plate does not darken the floor near its edge");

    for mode in [LookMode::Draft, LookMode::Plain] {
        vp.input(Input::Look(mode));
        vp.set_ao(true);
        let (on, _) = vp.snapshot(64).unwrap();
        vp.set_ao(false);
        let (off, _) = vp.snapshot(64).unwrap();
        assert!(on.rgba == off.rgba, "AO changes {mode:?}");
    }

    vp.input(Input::Look(LookMode::Real));
    vp.input(Input::Cursor { x: 160.0, y: 100.0 });
    vp.input(Input::Press(Drag::Orbit));
    vp.input(Input::Cursor { x: 171.0, y: 103.0 });
    let (off, f) = vp.snapshot(1).unwrap();
    assert!(f.is_some_and(|f| f.moving && f.sample == 0), "{f:?}");
    vp.set_ao(true);
    let (on, f) = vp.snapshot(1).unwrap();
    assert!(f.is_some_and(|f| f.moving && f.sample == 0), "{f:?}");
    assert!(on.rgba == off.rgba, "AO changes the moving Real frame");
}

/// A device capped below the 8 storage buffers a pass needs is rejected at open.
#[test]
fn a_device_made_too_small_is_said_at_open() {
    let _one = one_at_a_time();
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() }))
    else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let mut small = wgpu::DeviceDescriptor::default();
    small.required_limits.max_storage_buffers_per_shader_stage = 6;
    let (device, queue) = pollster::block_on(adapter.request_device(&small)).unwrap();
    let gpu = Arc::new(Gpu::from_shared(SharedGpu { device, queue, adapter: Some(adapter.clone()), info: None, pipeline_cache: None }));
    if std::env::var_os("INK_VIEWPORT_MEMORY").is_none() {
        let without_adapter = Arc::new(Gpu::from_shared(SharedGpu { device: gpu.device.clone(), queue: gpu.queue.clone(), adapter: None, info: None, pipeline_cache: None }));
        let vp = Viewport::new_in_memory(without_adapter, wgpu::TextureFormat::Rgba8Unorm, (W, H), 1.0);
        assert_eq!(vp.memory().budget, None, "another GPU's adapter must not supply this budget");
    }
    assert!(gpu.check_limits().unwrap_err().contains("storage buffers"));
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let e = vp.load_ink(&fixture("solid.ink")).unwrap_err();
    assert_eq!(e.stage, Stage::Gpu, "{e}");
    assert!(vp.model().is_none(), "nothing shown");
    let mut desc = Gpu::device_descriptor(&adapter);
    (desc.required_limits.max_buffer_size, desc.required_limits.max_storage_buffer_binding_size) = (1 << 20, 1 << 20);
    let (device, queue) = pollster::block_on(adapter.request_device(&desc)).unwrap();
    let gpu = Arc::new(Gpu::from_shared(SharedGpu { device, queue, adapter: Some(adapter), info: None, pipeline_cache: None }));
    assert!(gpu.check_limits().is_ok());
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let e = vp.load_ink(&fixture("solid.ink")).unwrap_err();
    assert_eq!(e.stage, Stage::Gpu, "{e}");
}

#[test]
fn the_draft_holds_moving_and_at_rest_and_the_rate_is_the_hosts() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut vp = Viewport::new_in_memory(gpu.clone(), format, (W, H), 1.0);
    assert!((vp.target_fps() - 60.0).abs() < 1e-9, "{}", vp.target_fps());
    for (asked, got) in [(144.0, 144.0), (1000.0, 240.0), (10.0, 30.0), (f64::NAN, 60.0), (120.0, 120.0)] {
        vp.set_target_fps(asked);
        assert!((vp.target_fps() - got).abs() < 1e-9, "{asked}: {}", vp.target_fps());
    }
    vp.load_ink(&fixture("solid.ink")).unwrap();
    let (real, f) = vp.snapshot(64).unwrap();
    assert_eq!(f.map(|f| f.look), Some(ink_viewport::Look::Real));
    vp.input(Input::Look(LookMode::Draft));
    assert_eq!(vp.look(), LookMode::Draft);
    let (draft, f) = vp.snapshot(64).unwrap();
    let f = f.unwrap();
    assert!(f.look == ink_viewport::Look::Draft && !f.moving && f.complete, "{f:?}");
    assert!(coloured(&draft.rgba) > 200, "the block's own red");
    let differ = real.rgba.as_chunks::<4>().0.iter().zip(draft.rgba.as_chunks::<4>().0).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 8)).count();
    assert!(differ > 100, "the real look's shadow is not the draft's: {differ} pixels differ");
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    vp.input(Input::Cursor { x: W as f64 / 2.0, y: H as f64 / 2.0 });
    vp.input(Input::Press(Drag::Orbit));
    for k in 1..6 {
        vp.input(Input::Cursor { x: W as f64 / 2.0 + 10.0 * k as f64, y: H as f64 / 2.0 });
        let f = vp.render_to(&view).unwrap().expect("a moving picture");
        assert!(f.moving && f.look == ink_viewport::Look::Draft, "{f:?}");
    }
    vp.input(Input::Release);
    let (_, f) = vp.snapshot(64).unwrap();
    let f = f.unwrap();
    assert!(f.look == ink_viewport::Look::Draft && !f.moving, "{f:?}");
}

fn reds(img: &Image) -> usize {
    img.rgba.as_chunks::<4>().0.iter().filter(|p| p[0] as i32 > p[1] as i32 + 60 && p[0] as i32 > p[2] as i32 + 60).count()
}

fn differ(a: &Image, b: &Image, by: u8) -> usize {
    a.rgba.as_chunks::<4>().0.iter().zip(b.rgba.as_chunks::<4>().0).filter(|(p, q)| (0..3).any(|k| p[k].abs_diff(q[k]) > by)).count()
}

fn drawn_with(vp: &mut Viewport, march: ink_viewport::March) -> (Image, ink_viewport::FrameInfo) {
    let t = Instant::now();
    loop {
        let (img, f) = vp.snapshot(64).unwrap();
        let f = f.expect("a picture");
        if f.march == Some(march) && !f.moving {
            return (img, f);
        }
        assert!(t.elapsed() < Duration::from_secs(120), "never drawn with {march:?}: {f:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn fitted_refused_boxes_are_drawn_proved_and_cast_shadows() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::March;
    let file = fixture("twisted.ink");
    let coarse = OpenOptions { fit_in_background: false, fit_seconds: 0.0, seconds: 0.0, fit_grid: 20.0, ..Default::default() };
    let pose = CameraPose { target: [0.0, 0.0, 2.0], yaw: -60.0, pitch: 35.0, distance: 70.0, fov: 30.0 };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let i = vp.load_ink_with(&file, coarse.clone()).unwrap();
    assert!(i.fitted_bodies == 2 && i.refused_boxes * 2 > i.fitted_boxes, "the bar's boxes refused: {i:?}");
    vp.set_camera(pose);
    let (sampled, f) = vp.snapshot(64).unwrap();
    let f = f.unwrap();
    assert!(f.complete && f.march == Some(March::Sampling), "{f:?}");
    let bar = reds(&sampled);
    assert!(bar > 400, "the bar drawn: {bar} red pixels");
    vp.load_ink_with(&file, OpenOptions { fit: false, ..coarse.clone() }).unwrap();
    vp.set_camera(pose);
    let (formula, _) = vp.snapshot(64).unwrap();
    let off = differ(&sampled, &formula, 24);
    eprintln!("refused boxes fitted against formulas: {off} of {} pixels differ, red {bar} against {}", W * H, reds(&formula));
    assert!(off * 100 < (W * H) as usize && reds(&formula).abs_diff(bar) * 20 < bar, "{off} pixels differ");
    vp.load_ink_with(&file, coarse).unwrap();
    vp.set_camera(pose);
    vp.input(Input::March(Some(March::Proving)));
    let (proved, f) = drawn_with(&mut vp, March::Proving);
    assert!(f.complete, "{f:?}");
    let off = differ(&sampled, &proved, 24);
    eprintln!("proved against sampled: {off} pixels differ, {} unsure", f.unsure);
    assert!(off * 100 < (W * H) as usize && reds(&proved).abs_diff(bar) * 20 < bar, "{off} pixels differ");
    vp.set_ao(false);
    let samples: Vec<_> = (2..H).step_by(4).flat_map(|y| (2..W).step_by(4).map(move |x| (x, y))).collect();
    let on_plate = |vp: &mut Viewport, (x, y): (u32, u32)| vp.pick(x as f64 + 0.5, y as f64 + 0.5).is_some_and(|p| p.part == "root/plate");
    let lum = |img: &Image, i: usize| img.rgba[4 * i..4 * i + 3].iter().map(|&v| v as i32).sum::<i32>();
    for march in [March::Proving, March::Sampling] {
        vp.input(Input::March(Some(march)));
        let (solid, _) = drawn_with(&mut vp, march);
        let plate_in_solid: Vec<_> = samples.iter().copied().filter(|&xy| on_plate(&mut vp, xy)).collect();

        vp.set_instance_modes(&[InstanceMode::Hidden]);
        let (hidden, _) = drawn_with(&mut vp, march);
        let shadowed = plate_in_solid
            .into_iter()
            .filter(|&(x, y)| {
                let i = (y * W + x) as usize;
                on_plate(&mut vp, (x, y)) && lum(&hidden, i) - lum(&solid, i) > 60
            })
            .count();
        vp.set_instance_modes(&[]);
        assert!(shadowed > 20, "{march:?}: the bar's shadow on the plate in {shadowed} samples");
    }
}

fn layers(gpu: Arc<Gpu>) -> (Viewport, PathBuf) {
    let file = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-ghost-layers.ink");
    std::fs::write(
        &file,
        r##"
        (import "std")
        (body wall (shape (box 9 1 9)) (attr transmission 0.35) (attr color "#00FF00"))
        (body panel (shape (box 8 2 8)) (attr color "#00C000"))
        (assembly root
          (instance near panel (at (move 0 -10 0)))
          (instance clear wall)
          (instance far panel (at (move 0 10 0))))
    "##,
    )
    .unwrap();
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&file, OpenOptions { fit_in_background: false, fit_grid: 60.0, ..Default::default() }).unwrap();
    vp.set_camera(CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 0.0, distance: 30.0, fov: 30.0 });
    (vp, file)
}

fn middle_blue(a: &Image, b: &Image) -> f64 {
    let (mut sum, mut n) = (0i64, 0i64);
    for y in H / 2 - 40..H / 2 + 40 {
        for x in W / 2 - 40..W / 2 + 40 {
            let i = 4 * (y * W + x) as usize + 2;
            sum += a.rgba[i] as i64 - b.rgba[i] as i64;
            n += 1;
        }
    }
    sum as f64 / n as f64
}

fn middle_off(a: &Image, b: &Image) -> f64 {
    let (mut sum, mut n) = (0u64, 0u64);
    for y in H / 2 - 40..H / 2 + 40 {
        for x in W / 2 - 40..W / 2 + 40 {
            let i = 4 * (y * W + x) as usize;
            sum += (0..3).map(|k| a.rgba[i + k].abs_diff(b.rgba[i + k]) as u64).sum::<u64>();
            n += 3;
        }
    }
    sum as f64 / n as f64
}

#[test]
fn ghosts_lie_in_depth_order_among_clear_walls_in_every_look() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use InstanceMode::{Ghost, Hidden, Solid};
    let (mut vp, file) = layers(gpu);
    let shot = |vp: &mut Viewport, modes: [InstanceMode; 3]| {
        vp.set_instance_modes(&modes);
        let (img, f) = vp.snapshot(64).unwrap();
        assert!(f.is_some_and(|f| f.complete), "{modes:?}: {f:?}");
        img
    };
    let one = shot(&mut vp, [Ghost, Hidden, Hidden]);
    let two = shot(&mut vp, [Ghost, Hidden, Ghost]);
    assert_eq!(middle(&mut vp).as_deref(), Some("root/near"), "the nearer ghost picked");
    let none = shot(&mut vp, [Hidden, Hidden, Hidden]);
    let (near, both) = (middle_off(&one, &none), middle_off(&two, &none));
    eprintln!("a ghost: {near:.2} levels from nothing; two: {both:.2}");
    assert!(near > 1.5 && both > near * 1.3, "the far ghost seen through the near one: {near:.2} then {both:.2}");
    let wall = shot(&mut vp, [Hidden, Solid, Hidden]);
    let front = middle_blue(&shot(&mut vp, [Ghost, Solid, Hidden]), &wall);
    let behind = middle_blue(&shot(&mut vp, [Hidden, Solid, Ghost]), &wall);
    eprintln!("a ghost's blue in front of the green wall: {front:+.2} levels on the wall alone's; behind it: {behind:+.2}");
    assert!(front > 2.0 && behind < 0.4 * front, "the ghost's blue: {front:+.2} in front of the wall, {behind:+.2} behind it");
    assert_eq!(middle(&mut vp).as_deref(), Some("root/clear"), "the wall, nearer than the ghost, picked");
    vp.input(Input::Look(LookMode::Plain));
    let plain_none = shot(&mut vp, [Hidden, Hidden, Hidden]);
    let plain_one = shot(&mut vp, [Ghost, Hidden, Hidden]);
    let y = (f64::from(H / 2) + 0.5) / f64::from(H);
    let transmit = 0.93_f64.powi(2);
    let srgb = |linear: f64| (255.0 * (1.055 * linear.powf(1.0 / 2.4) - 0.055)).round() as u8;
    let mid = 4 * (H / 2 * W + W / 2) as usize;
    for (c, (low, high, film)) in [(0.60, 0.86, 0.19), (0.63, 0.88, 0.27), (0.68, 0.91, 0.48)].into_iter().enumerate() {
        let backdrop = (low * y + high * (1.0 - y)).powf(2.2);
        assert!(plain_none.rgba[mid + c].abs_diff(srgb(backdrop)) <= 1);
        let expected = srgb((1.0 - transmit) * film + transmit * backdrop);
        let actual = plain_one.rgba[mid + c];
        assert!(actual.abs_diff(expected) <= 2, "channel {c}: got {actual}, expected {expected} after the linear blend");
    }
    assert_eq!(middle(&mut vp).as_deref(), Some("root/near"));
    let solid = shot(&mut vp, [Ghost, Hidden, Solid]);
    assert_eq!(middle(&mut vp).as_deref(), Some("root/far"), "the solid behind the ghost picked");
    assert!(middle_off(&solid, &shot(&mut vp, [Hidden, Hidden, Solid])) > 1.5, "the ghost over the solid far panel");
    std::fs::remove_file(file).unwrap();
}

#[test]
fn a_clear_part_drawn_from_its_formula_is_painted_and_proved() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::March;
    let file = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-clear-paint.ink");
    std::fs::write(
        &file,
        r##"
        (import "std")
        (body ball (shape (sphere 6)) (attr transmission 0.6)
          (attr color (mix (vec 1 0 0) (vec 0 0 1) (clamp (+ 0.5 (/ x 2)) 0 1))))
        (body wall (shape (box 40 2 40)) (attr color "#FFFFFF"))
        (assembly root (instance ball ball) (instance wall wall (at (move 0 12 0))))
    "##,
    )
    .unwrap();
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&file, OpenOptions { fit: false, seconds: 0.0, ..Default::default() }).unwrap();
    vp.set_camera(CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 0.0, distance: 40.0, fov: 30.0 });
    let tint = |img: &Image, dx: i32| {
        let mut s = 0i64;
        for y in H / 2 - 10..H / 2 + 10 {
            for x in 0..20 {
                let i = 4 * (y * W + (W as i32 / 2 + dx + x - 10) as u32) as usize;
                s += img.rgba[i] as i64 - img.rgba[i + 2] as i64;
            }
        }
        s as f64 / 400.0
    };
    for march in [March::Sampling, March::Proving] {
        vp.input(Input::March(Some(march)));
        let (img, f) = drawn_with(&mut vp, march);
        assert!(f.complete, "{march:?}: {f:?}");
        let (left, right) = (tint(&img, -25), tint(&img, 25));
        eprintln!("{march:?}: red less blue through the ball's left {left:.1}, right {right:.1}");
        assert!(left > right + 20.0, "{march:?}: the ball's paint tints the wall red on its left, blue on its right: {left:.1}, {right:.1}");
        assert_eq!(middle(&mut vp).as_deref(), Some("root/wall"), "the solid wall behind the clear ball picked");
    }
    std::fs::remove_file(file).unwrap();
}

#[test]
fn a_clear_shells_opaque_region_hides_what_is_behind_and_its_clear_region_shows_it() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::March;
    // One body, opaque where x < 0 and clear where x > 0, before a wall green or red.
    let file = |wall: &str| {
        let f = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("viewport-shell-{wall}.ink"));
        let text = format!(
            "(import \"std\")\n(body shell (shape (box 30 2 20)) (attr color \"#C8C8C8\") (attr transmission (select x 0 0.7)))\n\
             (body wall (shape (box 60 2 40)) (attr color \"{wall}\"))\n\
             (assembly root (instance shell shell) (instance wall wall (at (move 0 12 0))))\n"
        );
        std::fs::write(&f, text).unwrap();
        f
    };
    let (green, red) = (file("#00FF00"), file("#FF0000"));
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    // (Each half's middle: a box of pixels about 6 mm either side of x = 0.)
    let half = |img: &Image, dx: i32| -> Vec<[u8; 3]> {
        let mut px = Vec::new();
        for y in H / 2 - 10..H / 2 + 10 {
            for x in 0..20 {
                let i = 4 * (y * W + (W as i32 / 2 + dx + x - 10) as u32) as usize;
                px.push([img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]);
            }
        }
        px
    };
    let greener = |p: &[[u8; 3]]| p.iter().map(|c| c[1] as f64 - c[0] as f64).sum::<f64>() / p.len() as f64;
    // (Drawn from its formula, both marches; and fitted, with none.)
    for (fit, march) in [(false, Some(March::Sampling)), (false, Some(March::Proving)), (true, None)] {
        {
            let mut drawn = |f: &PathBuf| {
                vp.load_ink_with(f, OpenOptions { fit, seconds: if fit { 30.0 } else { 0.0 }, ..Default::default() }).unwrap();
                settle(&mut vp);
                vp.set_camera(CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 0.0, distance: 40.0, fov: 30.0 });
                match march {
                    Some(march) => {
                        vp.input(Input::March(Some(march)));
                        drawn_with(&mut vp, march).0
                    }
                    None => {
                        let (img, f) = vp.snapshot(64).unwrap();
                        assert!(f.is_some_and(|f| f.complete && !f.moving), "fitted: {f:?}");
                        img
                    }
                }
            };
            let (g, r) = (drawn(&green), drawn(&red));
            let (opaque_g, opaque_r, clear_g, clear_r) = (half(&g, -60), half(&r, -60), half(&g, 60), half(&r, 60));
            let bled = opaque_g.iter().zip(&opaque_r).flat_map(|(a, b)| (0..3).map(move |k| a[k].abs_diff(b[k]))).max().unwrap();
            let (through_g, through_r) = (greener(&clear_g), greener(&clear_r));
            eprintln!("fit {fit} {march:?}: opaque half differs by {bled} between walls; clear half green less red {through_g:.1} (green wall), {through_r:.1} (red)");
            assert!(bled <= 2, "fit {fit} {march:?}: the wall shows through the opaque half (differs by {bled})");
            assert!(greener(&opaque_g).abs() < 30.0, "fit {fit} {march:?}: the opaque half is its own grey: {:.1}", greener(&opaque_g));
            assert!(through_g > through_r + 60.0, "fit {fit} {march:?}: the wall shows through the clear half: {through_g:.1} vs {through_r:.1}");
        }
    }
    std::fs::remove_file(green).unwrap();
    std::fs::remove_file(red).unwrap();
}

#[test]
fn brushed_steel_mirrors_the_studio_as_brightly_as_smooth_steel() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    // The same steel cylinder smooth and brushed along its axis, seen from the same eye.
    let file = |grain: &str| {
        let f = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("viewport-steel{grain}.ink"));
        let text = format!(
            "(import \"std\")\n(body steel (shape (cylinder-z 20 80)) (attr color (vec .82 .84 .86)) (attr metallic .95) (attr roughness .22){grain})\n\
             (assembly root (instance steel steel (at (move 0 0 40))))\n"
        );
        std::fs::write(&f, text).unwrap();
        f
    };
    let (smooth, brushed) = (file(""), file(" (attr grain \"brushed\")"));
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let pose = CameraPose::look_at([190.6, -287.9, 231.4], [0.0, -15.7, 39.6], 30.0).unwrap();
    for studio in [ink_viewport::StudioPreset::Dark, ink_viewport::StudioPreset::Lightbox] {
        // Its brightest hundredth and its mean, by the brightest channel.
        let mut seen = |f: &PathBuf| {
            vp.load_ink_with(f, OpenOptions { seconds: 0.0, ..Default::default() }).unwrap();
            settle(&mut vp);
            vp.set_studio(studio);
            vp.set_camera(pose);
            let (img, _) = vp.snapshot(64).unwrap();
            let mut v = Vec::new();
            for y in 0..H {
                for x in 0..W {
                    if vp.pick(x as f64 + 0.5, y as f64 + 0.5).is_some_and(|p| p.part == "root/steel" && p.at[2] < 75.0) {
                        let i = 4 * (y * W + x) as usize;
                        v.push(img.rgba[i..i + 3].iter().copied().max().unwrap() as f64);
                    }
                }
            }
            assert!(v.len() > 500, "{studio:?}: too few pixels of the cylinder's side: {}", v.len());
            v.sort_by(f64::total_cmp);
            (v[v.len() * 99 / 100], v.iter().sum::<f64>() / v.len() as f64)
        };
        let (s, b) = (seen(&smooth), seen(&brushed));
        eprintln!("{studio:?}: smooth top {:.0} mean {:.1}; brushed top {:.0} mean {:.1}", s.0, s.1, b.0, b.1);
        assert!(b.0 >= 0.88 * s.0, "{studio:?}: brushed steel's highlights are dull: {b:?} against smooth {s:?}");
        assert!(b.1 >= 0.9 * s.1, "{studio:?}: brushed steel is darker than smooth: {b:?} against smooth {s:?}");
    }
    std::fs::remove_file(smooth).unwrap();
    std::fs::remove_file(brushed).unwrap();
}

#[test]
fn sliced_formula_plate_leaves_no_shade_in_the_air_below_it() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let file = written("plate-shadow", "(body plate (shape (move (box 100 100 1) 0 0 0.95)))");
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&file, OpenOptions { fit: false, ..Default::default() }).unwrap();
    vp.set_ao(false);
    vp.set_camera(CameraPose { target: [0.0; 3], yaw: -90.0, pitch: 80.0, distance: 220.0, fov: 30.0 });
    let sample = |vp: &mut Viewport, visible| {
        let (image, frame) = vp.snapshot(4).unwrap();
        assert!(frame.is_some_and(|f| f.complete && !f.moving));
        [W / 2 - 30, W / 2, W / 2 + 30].map(|x| {
            assert_eq!(vp.pick(f64::from(x) + 0.5, f64::from(H / 2) + 0.5).is_some(), visible);
            let at = 4 * ((H / 2) * W + x) as usize;
            <[u8; 3]>::try_from(&image.rgba[at..at + 3]).unwrap()
        })
    };
    sample(&mut vp, true);
    // Keep the air just below the plate. The cut still intersects its enclosing cells.
    vp.set_slice_plane(Some(SlicePlane { origin: [0.0, 0.0, 0.40], normal: [0.0, 0.0, -1.0] }));
    let cut = sample(&mut vp, false);
    vp.set_instance_modes(&[InstanceMode::Hidden]);
    let hidden = sample(&mut vp, false);
    std::fs::remove_file(file).unwrap();
    eprintln!("floor under plate: cut {cut:?}, hidden {hidden:?}");
    assert!(cut.iter().flatten().zip(hidden.iter().flatten()).all(|(a, b)| a.abs_diff(*b) <= 3));
}

#[test]
fn the_floor_clears_on_the_first_frame_after_playback_wraps() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&fixture("moving.ink"), OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.input(Input::Look(LookMode::Draft));
    vp.set_ao(false);
    vp.set_camera(CameraPose { target: [9.9, 0.0, -3.0], yaw: -90.0, pitch: 85.0, distance: 32.0, fov: 30.0 });
    let center = |vp: &mut Viewport, t| {
        vp.set_time(t);
        let (img, frame) = vp.snapshot(64).unwrap();
        assert!(frame.is_some_and(|f| f.complete && !f.moving));
        let picked = vp.pick(f64::from(W / 2) + 0.5, f64::from(H / 2) + 0.5);
        assert_eq!(picked.is_some(), t > 0.5);
        img.rgba[4 * ((H / 2) * W + W / 2) as usize]
    };
    let shown = center(&mut vp, 0.99);
    let texture = render_texture(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    vp.input(Input::Play(Some(true)));
    vp.tick(0.02);
    let frame = vp.render_to(&texture.create_view(&Default::default())).unwrap().unwrap();
    assert!(frame.complete && frame.moving && frame.time.unwrap() < 0.02, "{frame:?}");
    assert!(vp.pick(f64::from(W / 2) + 0.5, f64::from(H / 2) + 0.5).is_none());
    let live = target_pixels(&gpu, &texture)[4 * ((H / 2) * W + W / 2) as usize];
    vp.input(Input::Play(Some(false)));
    let t = vp.time();
    let rested = center(&mut vp, t);
    vp.set_instance_modes(&[InstanceMode::Hidden]);
    let hidden = center(&mut vp, t);
    assert!(shown.abs_diff(hidden) > 3, "the slider should cover the probe before the wrap");
    assert!(rested.abs_diff(hidden) <= 3);
    assert!(live.abs_diff(hidden) <= 3, "the slider left its shade on the floor after the loop, red {live} vs {hidden}");
}

#[test]
fn absent_formula_casts_no_shadow_before_it_appears() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    // The same ball as appears.ink, plus a distant tile to keep the floor in place.
    let file = written(
        "future-shadow",
        "(t-span 0 1s)
        (body ball (shape (max (sphere 10) (- 0.5 (/ t 1s)))))
        (body tile (shape (box 10 10 2)))
        (assembly root (instance ball ball (at (move 30 0 10))) (instance tile tile (at (move -55 0 1))))",
    );
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&file, OpenOptions { fit: false, ..Default::default() }).unwrap();
    vp.set_ao(false);
    vp.set_camera(CameraPose { target: [30.0, 0.0, 0.0], yaw: -90.0, pitch: 75.0, distance: 150.0, fov: 30.0 });
    let center = |vp: &mut Viewport, t| {
        vp.set_time(t);
        let (img, frame) = vp.snapshot(64).unwrap();
        assert!(frame.is_some_and(|f| f.complete && !f.moving));
        let picked = vp.pick(f64::from(W / 2) + 0.5, f64::from(H / 2) + 0.5);
        assert_eq!(picked.is_some(), t > 0.5);
        img.rgba[4 * ((H / 2) * W + W / 2) as usize]
    };
    let before = center(&mut vp, 0.49);
    center(&mut vp, 0.51);
    vp.set_instance_modes(&[InstanceMode::Hidden]);
    let hidden = center(&mut vp, 0.49);
    std::fs::remove_file(file).unwrap();
    assert!(before.abs_diff(hidden) <= 3, "before the ball appears, floor red {before}, hidden {hidden}");
}

/// The studio floor's soft contact shade (lit/ground.rs: a map of the floor, made when what it
/// shows changes): the floor round a block is darker than with the block hidden on every side of
/// it (a lamp's shadow falls on one or two), and the map follows the block hidden, shown again
/// and cut away (lit/ground.wgsl walks the cut).
#[test]
fn studio_ground_shade_softly_darkens_floor_under_part_and_updates_on_hide_and_slice() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let file = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-ground-shade.ink");
    std::fs::write(
        &file,
        "(import \"std\")\n(body block (shape (box 20 20 12)))\n(body tile (shape (box 10 10 2)))\n\
         (assembly root (instance block block (at (move 30 0 6))) (instance tile tile (at (move -55 0 1))))\n",
    )
    .unwrap();
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink(&file).unwrap();
    // Start with the fitted model, then check the same block drawn from its formula.
    match next_event(&mut vp, Duration::from_secs(60)) {
        Some(Event::Refined(i)) => assert_eq!(i.fit_pending, 0, "{i:?}"),
        e => panic!("shown fitted: {e:?}"),
    }
    vp.set_ao(false);
    let pose = CameraPose { target: [30.0, 0.0, 0.0], yaw: -90.0, pitch: 75.0, distance: 150.0, fov: 30.0 };
    vp.set_camera(pose);
    // (Where a point of the world is in the picture: nav.rs `Pose::project`.)
    let (eye, (y, p)) = (pose.eye(), (pose.yaw.to_radians(), pose.pitch.to_radians()));
    let f = [-p.cos() * y.cos(), -p.cos() * y.sin(), -p.sin()];
    let n = f[0].hypot(f[1]);
    let r = [f[1] / n, -f[0] / n, 0.0];
    let u = [r[1] * f[2], -r[0] * f[2], r[0] * f[1] - r[1] * f[0]];
    let scale = (0.5 * pose.fov).to_radians().tan();
    let (w, h) = (f64::from(W), f64::from(H));
    let project = |q: [f64; 3]| {
        let v = [q[0] - eye[0], q[1] - eye[1], q[2] - eye[2]];
        let dot = |a: [f64; 3]| a[0] * v[0] + a[1] * v[1] + a[2] * v[2];
        let z = dot(f);
        ((dot(r) / z / (w / h * scale) + 1.0) * 0.5 * w, (1.0 - dot(u) / z / scale) * 0.5 * h)
    };
    // The floor 5 mm out from the middle of each of the block's sides.
    let sides = [[15.0, 0.0, 0.0], [45.0, 0.0, 0.0], [30.0, -15.0, 0.0], [30.0, 15.0, 0.0]].map(project);
    let floor = |vp: &mut Viewport| -> [f64; 4] {
        let (img, _) = vp.snapshot(64).unwrap();
        sides.map(|(x, y)| {
            assert!(vp.pick(x, y).is_none(), "the floor at ({x:.0}, {y:.0}) is in sight");
            let mut sum = 0.0;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let i = 4 * ((y as i64 + dy) as usize * W as usize + (x as i64 + dx) as usize);
                    sum += img.rgba[i..i + 3].iter().map(|&c| f64::from(c)).sum::<f64>() / 3.0;
                }
            }
            sum / 9.0
        })
    };
    let ratio = |a: [f64; 4], b: [f64; 4]| -> [f64; 4] { std::array::from_fn(|k| a[k] / b[k]) };
    let shown = floor(&mut vp);
    vp.set_instance_modes(&[InstanceMode::Hidden]);
    let hidden = floor(&mut vp);
    vp.set_instance_modes(&[]);
    let again = floor(&mut vp);
    vp.set_slice_plane(Some(SlicePlane { origin: [0.0; 3], normal: [-1.0, 0.0, 0.0] }));
    let cut = floor(&mut vp);
    eprintln!("floor beside the block: shown {shown:.1?}, hidden {hidden:.1?}, shown again {again:.1?}, cut away {cut:.1?}");
    let dimmed = ratio(shown, hidden);
    assert!(dimmed.iter().all(|&k| k < 0.96), "the block's contact shade is missing on some side of it: shown / hidden {dimmed:.3?}");
    assert!(ratio(again, shown).iter().all(|&k| (k - 1.0).abs() < 0.02), "shown again, the floor is not as it was: {again:.1?} against {shown:.1?}");
    assert!(ratio(cut, hidden).iter().all(|&k| (k - 1.0).abs() < 0.03), "cut away, the block still shades the floor: {cut:.1?} against hidden {hidden:.1?}");

    vp.set_slice_plane(None);
    let info = vp.load_ink_with(&file, OpenOptions { fit: false, ..Default::default() }).unwrap();
    assert_eq!(info.fitted_bodies, 0);
    vp.set_camera(pose);
    let formula = floor(&mut vp);
    vp.set_instance_modes(&[InstanceMode::Hidden]);
    let hidden = floor(&mut vp);
    eprintln!("floor beside the formula block: shown {formula:.1?}, hidden {hidden:.1?}");
    assert!(ratio(formula, hidden).iter().all(|&k| k < 0.96), "the formula block's contact shade is missing: {formula:.1?} against {hidden:.1?}");
    assert!(ratio(formula, shown).iter().all(|&k| (k - 1.0).abs() < 0.02), "floor beside formula {formula:.1?} differs from fitted {shown:.1?}");
    std::fs::remove_file(file).unwrap();
}

fn written(name: &str, src: &str) -> PathBuf {
    let file = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("viewport-cut-{name}.ink"));
    std::fs::write(&file, format!("(import \"std\")\n{src}\n")).unwrap();
    file
}

type Sample = (Option<([f64; 3], String)>, [u8; 3]);

fn sampled(vp: &mut Viewport, img: &Image, step: u32) -> Vec<Sample> {
    let mut out = Vec::new();
    for y in (step / 2..H).step_by(step as usize) {
        for x in (step / 2..W).step_by(step as usize) {
            let i = 4 * (y * W + x) as usize;
            let p = vp.pick(x as f64 + 0.5, y as f64 + 0.5).map(|p| (p.at, p.part));
            out.push((p, [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]));
        }
    }
    out
}

fn height(p: [f64; 3], (o, n): ([f64; 3], [f64; 3])) -> f64 {
    let len = (0..3).map(|k| n[k] * n[k]).sum::<f64>().sqrt();
    (0..3).map(|k| (p[k] - o[k]) * n[k]).sum::<f64>() / len
}

fn cut_picture(vp: &mut Viewport, file: &Path, options: &OpenOptions, cut: Option<ink_viewport::SlicePlane>, pose: CameraPose, march: ink_viewport::March) -> Vec<Sample> {
    vp.load_ink_with(file, options.clone()).unwrap();
    assert_eq!(vp.slice_plane(), None, "a new file is shown whole");
    vp.set_ao(false);
    vp.set_camera(pose);
    vp.set_slice_plane(cut);
    vp.input(Input::March(Some(march)));
    let t = Instant::now();
    let (img, f) = loop {
        let (img, f) = vp.snapshot(64).unwrap();
        let f = f.expect("a picture");
        if f.march.is_none_or(|m| m == march) && !f.moving {
            break (img, f);
        }
        assert!(t.elapsed() < Duration::from_secs(120), "never drawn with {march:?}: {f:?}");
        std::thread::sleep(Duration::from_millis(50));
    };
    eprintln!("{} cut {}: {} unsure", file.display(), cut.is_some(), f.unsure);
    assert!(f.complete && f.unsure <= 8, "{f:?}");
    sampled(vp, &img, 8)
}

#[test]
fn a_cut_body_is_drawn_as_its_kept_half() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::{March, SlicePlane};
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let fitted = OpenOptions { fit_in_background: false, fit_seconds: 0.0, seconds: 0.0, ..Default::default() };
    let formula = OpenOptions { fit: false, seconds: 0.0, ..Default::default() };
    let shapes = [("solid", "(box 40 40 40)"), ("hollow", "(subtract (box 40 40 40) (box 30 30 30))"), ("ball", "(sphere 20)")];
    let n = 1.0f64 / (1.0f64 + 0.35 * 0.35 + 0.2 * 0.2).sqrt();
    let cuts = [([0.0; 3], [1.0, 0.0, 0.0]), ([2.0, 1.0, -1.0], [n, 0.35 * n, 0.2 * n])];
    let pose = CameraPose { target: [0.0; 3], yaw: 195.0, pitch: 20.0, distance: 115.0, fov: 30.0 };
    let cases = [(0, 0, 0), (0, 1, 0), (0, 1, 1), (0, 0, 2), (1, 1, 0), (1, 0, 1), (1, 1, 2), (2, 1, 1), (2, 0, 2), (2, 1, 0)];
    for (s, k, m) in cases {
        let ((name, shape), (o, nn)) = (shapes[s], cuts[k]);
        {
            let whole = written(name, &format!("(body part (shape {shape}) (attr color \"#D02020\") (attr roughness 0.5))"));
            let d = (0..3).map(|j| nn[j] * o[j]).sum::<f64>();
            let half = written(
                &format!("{name}-half-{k}"),
                &format!("(body part (shape (max {shape} (half-space {} {} {} {}))) (attr color \"#D02020\") (attr roughness 0.5))", -nn[0], -nn[1], -nn[2], -d),
            );
            let kinds: [(&str, &OpenOptions, March); 3] = [("fitted", &fitted, March::Sampling), ("sampled", &formula, March::Sampling), ("proved", &formula, March::Proving)];
            {
                let (kind, options, march) = kinds[m];
                let cut = SlicePlane { origin: o, normal: nn.map(|v| 3.0 * v) };
                let seen = cut_picture(&mut vp, &whole, options, Some(cut), pose, march);
                if kind == "fitted" {
                    assert_eq!(vp.model().unwrap().fitted_bodies, 1, "{name}: fitted");
                }
                let want = cut_picture(&mut vp, &half, options, None, pose, march);
                let (mut both, mut missed, mut extra, mut apart, mut off, mut faces) = (0, 0, 0, 0, 0, 0);
                for ((s, sc), (w, wc)) in seen.iter().zip(&want) {
                    match (s, w) {
                        (Some((p, _)), Some((q, _))) => {
                            both += 1;
                            let gap = (0..3).map(|j| (p[j] - q[j]).powi(2)).sum::<f64>().sqrt();
                            apart += usize::from(gap > 0.05);
                            off += usize::from((0..3).any(|j| sc[j].abs_diff(wc[j]) > 24));
                            if height(*q, (o, nn)).abs() < 0.01 {
                                faces += 1;
                                assert!(height(*p, (o, nn)).abs() < 0.01, "{name} {kind} cut {k}: the cut face's pick {p:?} is on the plane");
                            }
                        }
                        (None, Some(_)) => missed += 1,
                        (Some(_), None) => extra += 1,
                        (None, None) => {}
                    }
                }
                eprintln!("{name} {kind} cut {k}: {both} picked in both ({faces} on the cut), {missed} missed, {extra} extra, {apart} apart, {off} off in colour");
                assert!(both > 150 && faces > 60, "{name} {kind} cut {k}: the cut face in the picture: {both}, {faces}");
                assert!(
                    (missed + extra) * 50 <= both && apart * 50 <= both && off * 30 <= both,
                    "{name} {kind} cut {k}: {missed} missed, {extra} extra, {apart} apart, {off} off of {both}"
                );
                if name == "hollow" {
                    let inner = want.iter().filter(|(w, _)| w.as_ref().is_some_and(|(q, _)| height(*q, (o, nn)) > 5.0)).count();
                    assert!(inner > 40, "{name} {kind} cut {k}: the inside seen through the cut: {inner}");
                }
            }
            std::fs::remove_file(whole).unwrap();
            std::fs::remove_file(half).unwrap();
        }
    }
}

#[test]
fn a_nearer_cut_face_wins_over_nested_rear_walls() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::{March, SlicePlane};
    let file = written(
        "nested",
        "(body shell (shape (subtract (box 88 88 88) (box 64 64 64))) (attr color \"#D02020\"))
         (body core (shape (box 80 24 24)) (attr color \"#20B040\"))
         (assembly root
           (instance shell shell)
           (instance core core))",
    );
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let pose = CameraPose { target: [0.0; 3], yaw: 180.0, pitch: 0.0, distance: 160.0, fov: 30.0 };
    let plane = SlicePlane { origin: [0.0; 3], normal: [1.0, 0.0, 0.0] };
    for fit in [true, false] {
        vp.load_ink_with(&file, OpenOptions { grid: 100.0, fit_grid: 64.0, fit, fit_in_background: false, fit_seconds: 0.0, seconds: 0.0, ..Default::default() })
            .unwrap_or_else(|e| panic!("fit={fit}: {e:?}"));
        assert_eq!(vp.model().unwrap().fitted_bodies, if fit { 2 } else { 0 });
        vp.set_camera(pose);
        vp.set_ao(false);
        vp.set_slice_plane(Some(plane));
        for march in [March::Sampling, March::Proving] {
            vp.input(Input::March(Some(march)));
            let f = if fit { vp.snapshot(64).unwrap().1.unwrap() } else { drawn_with(&mut vp, march).1 };
            assert!(f.complete, "{fit} {march:?}: {f:?}");
            let p = vp.pick(W as f64 / 2.0, H as f64 / 2.0).expect("the core or the shell under the center");
            assert!(p.part == "root/core" && p.at[0].abs() < 0.01, "{fit} {march:?}: {p:?}");
            let p = vp.pick(W as f64 / 2.0 + 32.0, H as f64 / 2.0).expect("the shell beside the core");
            assert!(p.part == "root/shell" && (p.at[0] - 32.0).abs() < 0.01, "{fit} {march:?}: {p:?}");
        }
    }
    std::fs::remove_file(file).unwrap();
}

#[test]
fn picking_an_unproved_cut_face_reports_uncertainty() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::{March, SlicePlane};
    let file = written(
        "unproved",
        "(body block
           (shape (max (box 40 40 40)
             (- (+ 100000 (* x 0.000001)) (+ 100000.0078125 (* x 0.000002))))))",
    );
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&file, OpenOptions { grid: 100.0, fit: false, seconds: 0.0, ..Default::default() }).unwrap();
    vp.set_camera(CameraPose { target: [0.0; 3], yaw: 180.0, pitch: 0.0, distance: 100.0, fov: 30.0 });
    vp.set_ao(false);
    vp.set_slice_plane(Some(SlicePlane { origin: [0.0; 3], normal: [1.0, 0.0, 0.0] }));
    vp.input(Input::March(Some(March::Proving)));
    let (_, f) = drawn_with(&mut vp, March::Proving);
    assert!(f.complete, "{f:?}");
    let pick = vp.pick(W as f64 / 2.0, H as f64 / 2.0).expect("the block is cut across the middle");
    assert!(pick.part == "block" && pick.at[0].abs() < 0.01 && !pick.sure, "{pick:?}");
    std::fs::remove_file(file).unwrap();
}

#[test]
fn what_a_cut_takes_away_casts_no_shadow() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::SlicePlane;
    let file = written(
        "shadows",
        "(body plate (shape (box 80 80 2)) (attr color \"#D0D0D0\"))
         (body post (shape (box 8 8 30)) (attr color \"#2040D0\"))
         (body block (shape (box 16 16 2)) (attr color \"#20B040\"))
         (assembly root
           (instance plate plate (at (move 0 0 -1)))
           (instance post post (at (move 0 0 25)))
           (instance block block (at (move -18 0 4))))",
    );
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&file, OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.set_ao(false);
    vp.set_camera(CameraPose { target: [0.0, 0.0, 0.0], yaw: -60.0, pitch: 55.0, distance: 170.0, fov: 30.0 });
    let n = 1.0f64 / (1.0f64 + 0.1 * 0.1 + 0.05 * 0.05).sqrt();
    let cut = SlicePlane { origin: [0.0, 0.0, 8.0], normal: [-0.1 * n, -0.05 * n, -n] };
    let (whole, _) = vp.snapshot(64).unwrap();
    let plate: Vec<(u32, u32)> = (2..H)
        .step_by(5)
        .flat_map(|y| (2..W).step_by(5).map(move |x| (x, y)))
        .filter(|&(x, y)| vp.pick(x as f64 + 0.5, y as f64 + 0.5).is_some_and(|p| p.part == "root/plate"))
        .collect();
    vp.set_slice_plane(Some(cut));
    let (sliced, f) = vp.snapshot(64).unwrap();
    assert!(f.is_some_and(|f| f.complete));
    let plate_still = plate.iter().filter(|&&(x, y)| vp.pick(x as f64 + 0.5, y as f64 + 0.5).is_some_and(|p| p.part == "root/plate")).count();
    assert!(plate_still * 10 >= plate.len() * 9, "the plate is kept: {plate_still} of {}", plate.len());
    vp.set_slice_plane(None);
    vp.set_instance_modes(&[InstanceMode::Solid, InstanceMode::Hidden, InstanceMode::Solid]);
    let (hidden, _) = vp.snapshot(64).unwrap();
    vp.set_instance_modes(&[InstanceMode::Solid, InstanceMode::Hidden, InstanceMode::Hidden]);
    let (bare, _) = vp.snapshot(64).unwrap();
    let lum = |img: &Image, (x, y): (u32, u32)| img.rgba[4 * (y * W + x) as usize..][..3].iter().map(|&v| v as i32).sum::<i32>();
    let shadowed = |a: &Image, b: &Image| plate.iter().filter(|&&p| lum(b, p) - lum(a, p) > 60).count();
    let (post, block, ghost) = (shadowed(&whole, &hidden), shadowed(&hidden, &bare), plate.iter().filter(|&&p| (lum(&sliced, p) - lum(&hidden, p)).abs() > 24).count());
    eprintln!("of {} samples of the plate: the post's shadow {post}, the block's {block}; the cut picture off the post hidden's in {ghost}", plate.len());
    assert!(post > 20 && block > 2, "the shadows were there: the post's {post}, the block's {block}");
    assert!(ghost * 100 <= plate.len(), "the post cut away casts no shadow and the block kept casts its own: {ghost} of {} off", plate.len());
    std::fs::remove_file(file).unwrap();
}

#[test]
fn a_cut_takes_clear_walls_and_ghosts_away() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use InstanceMode::{Ghost, Hidden, Solid};
    let file = written(
        "clear",
        "(body glass (shape (box 20 20 20)) (attr transmission 0.8) (attr color \"#40FF40\"))
         (body wall (shape (box 60 2 40)) (attr color \"#D02020\"))
         (assembly root (instance glass glass (at (move 0 -10 10))) (instance wall wall (at (move 0 12 10))))",
    );
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&file, OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.set_ao(false);
    vp.set_camera(CameraPose { target: [0.0, 0.0, 10.0], yaw: -90.0, pitch: 10.0, distance: 130.0, fov: 30.0 });
    let cut = ink_viewport::SlicePlane { origin: [0.0, 4.0, 0.0], normal: [0.0, 1.0, 0.0] };
    for mode in [Solid, Ghost] {
        vp.set_slice_plane(None);
        vp.set_instance_modes(&[mode, Solid]);
        let (whole, _) = vp.snapshot(64).unwrap();
        vp.set_instance_modes(&[Hidden, Solid]);
        let (hidden, _) = vp.snapshot(64).unwrap();
        vp.set_instance_modes(&[mode, Solid]);
        vp.set_slice_plane(Some(cut));
        let (sliced, f) = vp.snapshot(64).unwrap();
        assert!(f.is_some_and(|f| f.complete));
        let (shown, left) = (differ(&whole, &hidden, 24), differ(&sliced, &hidden, 24));
        eprintln!("{mode:?}: the block changes {shown} pixels; cut away, {left}");
        assert!(shown > 1000 && left * 200 <= shown, "{mode:?}: cut away, the block leaves {left} of {shown} pixels");
        assert_eq!(middle(&mut vp).as_deref(), Some("root/wall"), "{mode:?}: the wall picked through where the block was");
    }
    std::fs::remove_file(file).unwrap();
}

#[test]
fn a_cut_is_set_kept_and_let_go_of() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::SlicePlane;
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-cut-api");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("block.ink");
    std::fs::copy(fixture("solid.ink"), &file).unwrap();
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&file, OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    let live = render_target(vp.gpu(), wgpu::TextureFormat::Rgba8UnormSrgb);
    assert_eq!(vp.slice_plane(), None);
    vp.set_camera(CameraPose { target: [0.0; 3], yaw: 200.0, pitch: 25.0, distance: 60.0, fov: 30.0 });
    let (before, _) = vp.snapshot(64).unwrap();
    show_live(&mut vp, &live);
    vp.set_slice_plane(None);
    assert!(!vp.wants_frame(), "no cut, none asked: nothing to draw");

    let cut = SlicePlane { origin: [1.0, 0.0, 0.0], normal: [2.0, 0.0, 0.0] };
    vp.set_slice_plane(Some(cut));
    assert_eq!(vp.slice_plane(), Some(SlicePlane { origin: [1.0, 0.0, 0.0], normal: [1.0, 0.0, 0.0] }));
    assert!(vp.wants_frame(), "a cut: a new picture");
    let (sliced, f) = vp.snapshot(64).unwrap();
    assert!(f.is_some_and(|f| f.complete));
    show_live(&mut vp, &live);
    assert!(differ(&before, &sliced, 24) > 500, "the cut changed the picture");
    for normal in [[2.0, 0.0, 0.0], [0.5, 0.0, 0.0], [1e-200, 0.0, 0.0], [1e200, 0.0, 0.0]] {
        vp.set_slice_plane(Some(SlicePlane { normal, ..cut }));
        assert!(!vp.wants_frame(), "the same cut again restarts nothing");
    }
    let p = vp.pick(W as f64 / 2.0, H as f64 / 2.0).expect("the cut face under the middle");
    assert!(p.part == "block" && p.sure && (p.at[0] - 1.0).abs() < 0.01, "the cut face picked on the plane: {p:?}");
    vp.input(Input::Look(LookMode::Plain));
    vp.snapshot(64).unwrap();
    let p = vp.pick(W as f64 / 2.0, H as f64 / 2.0).expect("the cut face under the middle, plain");
    assert!(p.part == "block" && (p.at[0] - 1.0).abs() < 0.01, "plain: {p:?}");
    vp.input(Input::Look(LookMode::Real));

    vp.reload().unwrap();
    assert_eq!(vp.slice_plane().map(|c| c.origin), Some([1.0, 0.0, 0.0]));
    assert_eq!(vp.snapshot(64).unwrap().0, sliced, "the reload is cut the same");
    vp.set_slice_plane(None);
    assert!(vp.wants_frame());
    assert_eq!(vp.snapshot(64).unwrap().0, before, "no cut: the picture never cut");
    show_live(&mut vp, &live);
    for normal in [[0.0; 3], [f64::NAN, 0.0, 1.0], [f64::INFINITY, 0.0, 0.0]] {
        vp.set_slice_plane(Some(SlicePlane { normal, ..cut }));
        assert_eq!(vp.slice_plane(), None, "{normal:?}: no cut");
    }
    assert!(!vp.wants_frame());
    vp.set_slice_plane(Some(cut));
    vp.load_ink(&file).unwrap();
    assert_eq!(vp.slice_plane(), None, "a file opened is shown whole");
    vp.set_slice_plane(Some(SlicePlane { origin: [1.0, 0.0, 0.0], normal: [1.0; 3] }));
    vp.snapshot(64).unwrap();
    show_live(&mut vp, &live);
    vp.set_slice_plane(Some(SlicePlane { origin: [1.0, 0.0, 0.0], normal: [3.0; 3] }));
    assert!(!vp.wants_frame(), "a scaled oblique normal is the same cut");
    vp.set_slice_plane(Some(SlicePlane { origin: [13.0, -7.0, -5.0], normal: [3.0; 3] }));
    assert!(!vp.wants_frame(), "moving the origin along the plane is the same cut");
    vp.unload();
    assert_eq!(vp.slice_plane(), None, "unloading lets go of the cut");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sim_overlay_renders_scalar_colormap_colorbar_witness_and_clears_cleanly() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::{Colormap, FocusTarget, PolylineOverlay, ScalarFieldOverlay, ScalarVolume, SimOverlay, VectorOverlay, WitnessGeometry, WitnessOverlay, WitnessSeverity};
    use std::collections::BTreeMap;

    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (480, 320), 1.0);
    vp.load_ink_with(&fixture("solid.ink"), OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    let (baseline, _) = vp.snapshot(16).unwrap();

    // Build a linear X-gradient scalar volume + witness + polyline + vector across the solid block.
    let (nx, ny, nz) = (8u32, 4u32, 4u32);
    let mut vals = Vec::with_capacity((nx * ny * nz) as usize);
    for _z in 0..nz {
        for _y in 0..ny {
            for x in 0..nx {
                vals.push(20.0 + 80.0 * (x as f32 / (nx - 1) as f32));
            }
        }
    }
    let ov = SimOverlay {
        id: "test:thermal".into(),
        title: "Temperature".into(),
        visible: true,
        scalar: Some(ScalarFieldOverlay {
            units: "°C".into(),
            min: 20.0,
            max: 100.0,
            center: None,
            colormap: Colormap::Inferno,
            opacity: 1.0,
            volume: Some(ScalarVolume { origin_mm: [-15.0, -15.0, -15.0], step_mm: [4.5, 9.0, 9.0], dims: [nx, ny, nz], values: vals }),
            part_values: BTreeMap::new(),
            part_filter: Vec::new(),
            fluid: false,
        }),
        vectors: vec![VectorOverlay { origin_mm: [0.0, 0.0, 14.0], vector_mm: [0.0, 0.0, -8.0], color: [0.95, 0.62, 0.12] }],
        polylines: vec![PolylineOverlay {
            points_mm: vec![[-12.0, 0.0, 12.0], [0.0, 0.0, 14.0], [12.0, 0.0, 12.0]],
            values: vec![20.0, 60.0, 100.0],
            colormap: Colormap::Viridis,
            min: 20.0,
            max: 100.0,
            color: [0.2, 0.7, 0.9],
            radius_mm: 0.6,
            directed: true,
            animated: false,
        }],
        witnesses: vec![WitnessOverlay {
            id: "hot".into(),
            label: "Peak 100 °C".into(),
            detail: "Hotspot".into(),
            severity: WitnessSeverity::Error,
            geometry: WitnessGeometry::Point { at_mm: [6.0, 0.0, 5.0] },
            radius_mm: 3.0,
            parts: Vec::new(),
            camera_focus: Some(FocusTarget { target_mm: [6.0, 0.0, 5.0], radius_mm: 4.0, direction: None }),
        }],
    };
    vp.set_sim_overlays(vec![ov]);
    let (with_overlay, _) = vp.snapshot(16).unwrap();
    assert!(differ(&baseline, &with_overlay, 16) > 4000, "overlay should visibly shade surface, colorbar, and markers");

    // Focusing the witness smoothly targets its coordinates.
    let pose = vp.focus_witness("test:thermal", "hot").expect("witness found");
    assert_eq!(pose.target, [6.0, 0.0, 5.0]);

    // Clearing overlays restores the exact baseline image (zero residual HUD or tint).
    vp.clear_sim_overlays();
    vp.input(Input::Home);
    for _ in 0..8 {
        vp.tick(0.1);
    }
    let (cleared, _) = vp.snapshot(16).unwrap();
    assert!(differ(&baseline, &cleared, 4) < 50, "clearing overlays should restore clean studio render");
}

#[test]
fn sim_overlay_renders_fluid_cut_plane_and_4x_msaa_streamlines() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::sim_bridge::{flow_field_to_overlay, trace_velocity_streamlines};
    use ink_viewport::{Colormap, InstanceMode, ScalarVolume, SlicePlane, StudioPreset};

    let pipe_ink = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../sim/examples/pipe.ink");
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (480, 320), 1.0);
    vp.set_studio(StudioPreset::Dark);
    vp.load_ink_with(&pipe_ink, OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.set_slice_plane(Some(SlicePlane { origin: [0.0, 0.0, 0.0], normal: [0.0, 0.0, -1.0] }));
    let cam = CameraPose::look_at([-2.0, -24.0, 20.0], [0.0, 0.0, 0.0], 32.0).unwrap();
    vp.set_camera(cam);
    let (sliced_base, _) = vp.snapshot(8).unwrap();

    // Synthetic Poiseuille fluid volume (NaN inside solid block, finite inside r < 2 mm bore).
    let origin = [-10.0, -2.5, -2.5];
    let h = 0.25;
    let dims = [80usize, 20, 20];
    let [nx, ny, nz] = dims;
    let mut vel = vec![[f64::NAN; 3]; nx * ny * nz];
    let mut speed_m_s = vec![f32::NAN; nx * ny * nz];
    for iz in 0..nz {
        let z = origin[2] + (iz as f64 + 0.5) * h;
        for iy in 0..ny {
            let y = origin[1] + (iy as f64 + 0.5) * h;
            let r2 = y * y + z * z;
            if r2 < 4.0 {
                let vx = 320.0 * (1.0 - r2 / 4.0);
                for ix in 0..nx {
                    let idx = ix + nx * (iy + ny * iz);
                    vel[idx] = [vx, 0.0, 0.0];
                    speed_m_s[idx] = (vx * 1e-3) as f32;
                }
            }
        }
    }
    let lines = trace_velocity_streamlines(origin, h, dims, &vel, &speed_m_s, 0.0, 0.32, Colormap::Viridis, 16, None);
    assert!(!lines.is_empty());
    let vol = ScalarVolume { origin_mm: [-10.0, -2.5, -2.5], step_mm: [0.25, 0.25, 0.25], dims: [80, 20, 20], values: speed_m_s };
    let ov = flow_field_to_overlay("flow:pipe:velocity", "Velocity", "m/s", Colormap::Viridis, None, vol, lines).unwrap();

    vp.set_sim_overlays(vec![ov]);
    let (sliced_flow, _) = vp.snapshot(8).unwrap();
    assert!(differ(&sliced_base, &sliced_flow, 16) > 5000, "fluid slice cut-plane + 4x MSAA streamlines should visibly render inside the bore");

    // Ghosted glass mode without slice should also render 4x MSAA 3D streamlines cleanly.
    vp.set_slice_plane(None);
    vp.set_instance_modes(&[InstanceMode::Ghost]);
    let (ghost_flow, _) = vp.snapshot(8).unwrap();
    vp.clear_sim_overlays();
    let (ghost_base, _) = vp.snapshot(8).unwrap();
    assert!(differ(&ghost_base, &ghost_flow, 16) > 2000, "4x MSAA streamlines should render visibly inside ghosted housing");
}

#[test]
fn sim_overlay_renders_ghosted_sliced_fluid_cut_plane_and_streamlines() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    use ink_viewport::sim_bridge::{flow_field_to_overlay, trace_velocity_streamlines};
    use ink_viewport::{Colormap, InstanceMode, ScalarVolume, SlicePlane, StudioPreset};

    let pipe_ink = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../sim/examples/pipe.ink");
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (480, 320), 1.0);
    vp.set_studio(StudioPreset::Dark);
    vp.load_ink_with(&pipe_ink, OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.set_instance_modes(&[InstanceMode::Ghost]);
    vp.set_slice_plane(Some(SlicePlane { origin: [0.0, 0.0, 0.0], normal: [0.0, 0.0, -1.0] }));
    // Look down from above the Z=0 cut plane so the bore wall runs along the view rays.
    let cam = CameraPose::look_at([0.0, -6.0, 28.0], [0.0, 0.0, 0.0], 32.0).unwrap();
    vp.set_camera(cam);
    let (ghost_sliced_base, _) = vp.snapshot(8).unwrap();

    // Fill the entire fluid grid bounding box (extending past the r=2 mm bore into the surrounding
    // ghosted solid pipe wall up to r=3.5 mm) so an untrimmed overlay would paint straight across
    // the ghosted metal cut cap, while VEIL_EXIT trimming must confine it strictly to the bore.
    let origin = [-10.0, -3.5, -3.5];
    let h = 0.25;
    let dims = [80usize, 28, 28];
    let [nx, ny, nz] = dims;
    let mut vel = vec![[f64::NAN; 3]; nx * ny * nz];
    let mut speed_m_s = vec![f32::NAN; nx * ny * nz];
    let mut speed_overhang = vec![0.25f32; nx * ny * nz];
    for iz in 0..nz {
        let z = origin[2] + (iz as f64 + 0.5) * h;
        for iy in 0..ny {
            let y = origin[1] + (iy as f64 + 0.5) * h;
            let r2 = y * y + z * z;
            if r2 < 4.0 {
                let vx = 320.0 * (1.0 - r2 / 4.0);
                for ix in 0..nx {
                    let idx = ix + nx * (iy + ny * iz);
                    vel[idx] = [vx, 0.0, 0.0];
                    speed_m_s[idx] = (vx * 1e-3) as f32;
                    speed_overhang[idx] = (vx * 1e-3) as f32;
                }
            }
        }
    }
    let lines = trace_velocity_streamlines(origin, h, dims, &vel, &speed_m_s, 0.0, 0.32, Colormap::Viridis, 16, None);
    assert!(!lines.is_empty());

    // 1. Cut-plane alone with overhanging volume values: must render inside the bore, and stay
    //    trimmed off the ghosted cut-metal wall.
    let vol = ScalarVolume { origin_mm: [-10.0, -3.5, -3.5], step_mm: [0.25, 0.25, 0.25], dims: [80, 28, 28], values: speed_overhang };
    let ov_cut = flow_field_to_overlay("flow:pipe:cut", "Velocity", "m/s", Colormap::Viridis, None, vol.clone(), vec![]).unwrap();
    vp.set_sim_overlays(vec![ov_cut]);
    let (ghost_sliced_cut, _) = vp.snapshot(8).unwrap();
    let cut_diff = differ(&ghost_sliced_base, &ghost_sliced_cut, 16);
    assert!(cut_diff > 2000, "ghosted sliced fluid cut-plane should render inside the bore (diff={cut_diff})");

    // Verify pixels over the ghosted cut-metal wall (around |y| in [2.3, 3.2] mm, inside the 3.5 mm
    // grid overhang but outside the 2.0 mm bore) are NOT painted by the fluid cut-plane, and picking
    // there still returns instance 0 (with VEIL_EXIT masked off).
    let (w, h_px) = (480usize, 320usize);
    let mut metal_checked = 0usize;
    let mut metal_painted = 0usize;
    for py in (40..h_px - 40).step_by(6) {
        for px in (160..320).step_by(6) {
            if let Some(hit) = vp.pick(px as f64 + 0.5, py as f64 + 0.5) {
                assert_eq!(hit.instance, 0, "VEIL_EXIT must be masked out of pick instance id");
                // Points on the ghosted metal cut wall at |y| in [2.3, 3.2] mm, |x| < 6 mm.
                let y = hit.at[1].abs();
                let x = hit.at[0].abs();
                if x < 6.0 && (2.3..=3.2).contains(&y) && hit.at[2] < -0.5 {
                    metal_checked += 1;
                    let off = (py * w + px) * 4;
                    let max_d = (0..3).map(|c| ghost_sliced_base.rgba[off + c].abs_diff(ghost_sliced_cut.rgba[off + c])).max().unwrap();
                    if max_d > 16 {
                        metal_painted += 1;
                    }
                }
            }
        }
    }
    assert!(metal_checked > 10, "expected to sample ghosted cut-metal wall pixels (checked={metal_checked})");
    assert_eq!(metal_painted, 0, "fluid cut-plane must not bleed onto ghosted cut-metal wall ({metal_painted}/{metal_checked} painted)");

    // 2. Adding 4x MSAA streamlines in ghosted sliced mode must visibly draw streamlines inside the bore.
    let ov_both = flow_field_to_overlay("flow:pipe:both", "Velocity", "m/s", Colormap::Viridis, None, vol, lines).unwrap();
    vp.set_sim_overlays(vec![ov_both]);
    let (ghost_sliced_both, _) = vp.snapshot(8).unwrap();
    let stream_diff = differ(&ghost_sliced_cut, &ghost_sliced_both, 16);
    assert!(stream_diff > 1000, "4x MSAA streamlines should render visibly inside ghosted sliced bore (diff={stream_diff})");
}

/// A marched picture is the same picture every run, however its bands fall: an unfitted model
/// drawn wholly from its formulas (a one-field lattice, and an assembly of many bodies).
#[test]
fn unfitted_snapshots_are_byte_identical_across_runs() {
    let _lock = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no hardware GPU");
        return;
    };
    for model in ["gyroid-heat-exchanger.ink", "desk-lamp.ink"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/examples").join(model);
        snapshots_are_byte_identical(&gpu, &path);
    }
}

fn snapshots_are_byte_identical(gpu: &Arc<Gpu>, path: &Path) {
    let opts = OpenOptions { fit: false, ..Default::default() };
    let mut baseline: Option<Image> = None;
    for run in 0..5 {
        let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb, (640, 400), 1.0);
        vp.input(Input::Look(LookMode::Real));
        vp.set_ao(true);
        vp.load_ink_with(path, opts.clone()).unwrap();
        let (img, info) = vp.snapshot(8).unwrap();
        let info = info.expect("snapshot frame info");
        assert!(info.complete, "{} run {run} incomplete: {info:?}", path.display());
        assert_eq!(info.sample, 8, "{} run {run} stopped early: {info:?}", path.display());
        if let Some(base) = &baseline {
            let diffs = base.rgba.as_chunks::<4>().0.iter().zip(img.rgba.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
            assert_eq!(diffs, 0, "unfitted {} snapshot run {run} differed from run 0 at {diffs} pixels", path.display());
        } else {
            baseline = Some(img);
        }
    }
}

/// A wire of 40 mm from a fixed point to the slider of moving.ink: two straights and the half turn between them.
fn hung(from: [f64; 3], to: [f64; 3]) -> Vec<strands::Piece> {
    let (r, long) = (0.5 * (to[0] - from[0]), 40.0);
    let low = |p: [f64; 3]| [p[0], p[1], p[2] - 0.5 * (long - std::f64::consts::PI * r)];
    let bend = strands::Bend { centre: [from[0] + r, from[1], low(from)[2]], axis: [0.0, -1.0, 0.0], radius: r, angle: std::f64::consts::PI };
    let straight = |from, to| strands::Piece { from, to, bend: None };
    vec![straight(from, low(from)), strands::Piece { from: low(from), to: low(to), bend: Some(bend) }, straight(low(to), to)]
}

#[test]
fn a_strand_is_a_part_that_follows_the_model_and_stills_wait_for_it() {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let (made, takes_ms, fails) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let ends = |t: f64| [[-20.0, 0.0, 0.0], [10.0 * t, 0.0, 0.0]];
    let make = {
        let (made, takes_ms, fails) = (made.clone(), takes_ms.clone(), fails.clone());
        strands::Make(Arc::new(move |_| {
            made.fetch_add(1, SeqCst);
            let (takes_ms, fails) = (takes_ms.clone(), fails.clone());
            vec![strands::Run {
                strands: vec![strands::Strand { path: "root/wire".into(), on: None, radius: 0.5, color: [0.1, 0.8, 0.1], roughness: 0.5 }],
                settle: Box::new(move |pose, _, _| {
                    std::thread::sleep(Duration::from_millis(takes_ms.load(SeqCst)));
                    if fails.load(SeqCst) == 0 { Ok(vec![hung(ends(pose.t)[0], ends(pose.t)[1])]) } else { Err("no rest".into()) }
                }),
                ends: Box::new(move |pose| vec![ends(pose.t)]),
            }]
        }))
    };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let info = vp.load_ink_with(&fixture("moving.ink"), OpenOptions { fit_in_background: false, strands: Some(make), ..Default::default() }).unwrap();
    let wire: Vec<_> = info.parts.iter().filter(|p| p.path == "root/wire").collect();
    assert_eq!((wire.len(), wire.iter().filter(|p| p.piece_of.is_none()).count()), (strands::PIECES, 1), "one part, of many pieces");
    let right = |vp: &mut Viewport| f64::from(vp.bounds_of("root/wire").unwrap().1[0]) - 0.5;

    vp.set_view_preset(ViewPreset::Front);
    settle(&mut vp);
    takes_ms.store(150, SeqCst);
    for t in [0.0, 1.0] {
        vp.set_time(t);
        let (img, _) = vp.snapshot(1).unwrap();
        assert!(!vp.strands_behind() && (right(&mut vp) - 10.0 * t).abs() < 0.1, "a still at {t} s is of the wire there: {}", right(&mut vp));
        assert!(img.rgba.as_chunks::<4>().0.iter().filter(|p| green_pixel(**p)).count() > 50, "and shows it");
    }
    let place = (0..H).flat_map(|y| (0..W).map(move |x| (x, y))).step_by(7).find_map(|(x, y)| vp.pick(x.into(), y.into()).filter(|p| p.part == "root/wire"));
    assert_eq!(place.map(|p| p.instance), Some(wire[0].instance), "picked whole");

    vp.set_time(0.0);
    let began = Instant::now();
    vp.tick(0.0);
    assert!(began.elapsed() < Duration::from_millis(100), "a slow settle holds up no frame: {:?}", began.elapsed());
    assert!(vp.strands_behind() && right(&mut vp).abs() < 1.5, "till it comes it is carried with where it is held, not left at 10: {}", right(&mut vp));
    let until = Instant::now() + Duration::from_secs(20);
    while vp.strands_behind() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
        vp.tick(0.0);
    }
    assert!(!vp.strands_behind());
    takes_ms.store(0, SeqCst);
    vp.snapshot(1).unwrap();
    vp.set_time(0.5);
    vp.snapshot(1).unwrap();

    fails.store(1, SeqCst);
    vp.set_time(1.0);
    assert!(vp.snapshot(1).unwrap_err().contains("root/wire not drawn: no rest"));
    fails.store(0, SeqCst);
    assert_eq!(made.load(SeqCst), 1);
    vp.reload().unwrap();
    assert_eq!(made.load(SeqCst), 2, "a model opened again has its strands made again");
    vp.snapshot(1).unwrap();
    vp.unload();
    assert!(!vp.strands_behind());
}

#[test]
fn a_strand_stands_in_for_the_body_of_its_path() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-strand");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("wired.ink");
    let wire = r##"(body wire (shape (box 60 1 1)) (attr color "#1acc1a") (attr material "abs"))"##;
    let root = "(assembly root (instance plate plate) (instance wire wire (at (move 0 0 90))) (instance wire-2 wire (at (move 0 0 50))))";
    std::fs::write(&file, format!("(import \"std\")\n(body plate (shape (box 9 9 9)))\n{wire}\n{root}\n")).unwrap();
    let from = [[0.0, 0.0, 10.0], [40.0, 0.0, 110.0]];
    let make = strands::Make(Arc::new(move |_| {
        vec![strands::Run {
            strands: vec![strands::Strand { path: "root/wire".into(), on: None, radius: 1.0, color: [1.0, 0.0, 0.0], roughness: 0.5 }],
            settle: Box::new(move |_, _, _| Ok(vec![vec![strands::Piece { from: from[0], to: from[1], bend: None }]])),
            ends: Box::new(move |_| vec![from]),
        }]
    }));
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let info = vp.load_ink_with(&file, OpenOptions { fit_in_background: false, strands: Some(make), ..Default::default() }).unwrap();
    let whole: Vec<_> = info.parts.iter().filter(|p| p.piece_of.is_none()).map(|p| (p.path.as_str(), p.material.as_deref())).collect();
    assert_eq!(whole, [("root/plate", None), ("root/wire-2", Some("abs")), ("root/wire", Some("abs"))]);
    let green = |path: &str| info.parts.iter().find(|p| p.path == path).unwrap().color;
    assert_eq!(green("root/wire"), green("root/wire-2"), "its colour is the body's");
    let highest = |vp: &mut Viewport| vp.corners_at(0.0).iter().map(|p| p[2]).fold(f64::MIN, f64::max);
    assert!(highest(&mut vp) > 109.0, "what a film is framed by has it, before a picture is drawn: {}", highest(&mut vp));
    let away = vp.camera().unwrap().target[2] - f64::from(0.5 * (info.lo[2] + info.hi[2]));
    assert!(away.abs() > 1.0, "it opens on all of it, its wire too: {away}");
    vp.snapshot(1).unwrap();
    let (lo, hi) = vp.bounds_of("root/wire").unwrap();
    assert!(lo[2] > 8.5 && hi[2] > 109.0 && hi[0] > 39.0, "where its arcs are, not where the body was: {lo:?} {hi:?}");
}

/// A strand from a fixed point to one 200 mm on in x by the end of a second, for the cases below: how long its settle takes,
/// and from what moment on it has none.
struct Lead {
    takes_ms: std::sync::atomic::AtomicU64,
    fails_from: std::sync::atomic::AtomicU64,
}

fn lead() -> (Arc<Lead>, strands::Make) {
    use std::sync::atomic::Ordering::SeqCst;
    let lead = Arc::new(Lead { takes_ms: 0.into(), fails_from: 1000.into() });
    let given = lead.clone();
    let ends = |t: f64| [[-20.0, 0.0, 5.0], [200.0 * t, 0.0, 5.0]];
    let make = strands::Make(Arc::new(move |_| {
        let lead = given.clone();
        let settle = move |pose: &ink_core::eval::Ctx, _: strands::How, _: &(dyn Fn() -> bool + Sync)| {
            std::thread::sleep(Duration::from_millis(lead.takes_ms.load(SeqCst)));
            let [from, to] = ends(pose.t);
            if (pose.t * 100.0) as u64 >= lead.fails_from.load(SeqCst) { Err(format!("no rest at t={}", pose.t)) } else { Ok(vec![vec![strands::Piece { from, to, bend: None }]]) }
        };
        vec![strands::Run {
            strands: vec![strands::Strand { path: "root/wire".into(), on: None, radius: 0.5, color: [0.1, 0.8, 0.1], roughness: 0.5 }],
            settle: Box::new(settle),
            ends: Box::new(move |pose| vec![ends(pose.t)]),
        }]
    }));
    (lead, make)
}

fn until(vp: &mut Viewport, what: &str, done: impl Fn(&Viewport) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done(vp) {
        assert!(Instant::now() < end, "never {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_late_settle_counts_for_the_pose_wanted_and_is_asked_for() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let (lead, make) = lead();
    let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let woken = Arc::new(AtomicUsize::new(0));
    let count = woken.clone();
    vp.set_wake(move || _ = count.fetch_add(1, SeqCst));
    vp.load_ink_with(&fixture("moving.ink"), OpenOptions { strands: Some(make.clone()), ..Default::default() }).unwrap();
    vp.set_time(0.0);
    until(&mut vp, "settled", |vp| !vp.strands_behind() || vp.wants_frame());
    while vp.strands_behind() {
        vp.tick(0.0);
    }
    // (Its fits wake it too: done with first.)
    while vp.refining() {
        vp.poll_watch();
        std::thread::sleep(Duration::from_millis(5));
    }
    let right = |vp: &mut Viewport| vp.bounds_of("root/wire").map(|b| f64::from(b.1[0]));
    vp.take_warnings();

    // To where it has no rest and back, before that is known: what is there at 0 stays.
    lead.takes_ms.store(120, SeqCst);
    lead.fails_from.store(50, SeqCst);
    vp.set_time(1.0);
    vp.tick(0.0);
    vp.set_time(0.0);
    vp.tick(0.0);
    let before = woken.load(SeqCst);
    until(&mut vp, "done", |_| woken.load(SeqCst) > before);
    vp.tick(0.0);
    assert!(right(&mut vp).is_some_and(|x| x.abs() < 1.0), "{:?}", right(&mut vp));
    let failed: Vec<_> = vp.take_warnings().into_iter().filter(|w| w.contains("root/wire")).collect();
    assert_eq!(failed, Vec::<String>::new());

    // A window gone to sleep on the last picture is woken for the shape, and asks to draw it.
    let target = render_target(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    lead.takes_ms.store(1500, SeqCst);
    vp.set_time(0.25);
    while vp.wants_frame() {
        vp.tick(0.0);
        vp.render_to(&target).unwrap();
    }
    // (Twice: for one to draw soon, and for it at rest.)
    for _ in 0..2 {
        assert!(vp.strands_behind(), "asleep before it is there");
        let before = woken.load(SeqCst);
        until(&mut vp, "woken", |_| woken.load(SeqCst) > before);
        assert!(vp.wants_frame());
        vp.tick(0.0);
    }
    assert!(!vp.strands_behind());

    // It is told once that it fails, however the words change; and a picture asked for in play is of a settled moment.
    lead.takes_ms.store(0, SeqCst);
    for t in [0.6, 0.7, 0.8] {
        vp.set_time(t);
        until(&mut vp, "done", |vp| vp.wants_frame());
        while vp.strands_behind() {
            vp.tick(0.0);
        }
    }
    assert_eq!(vp.take_warnings().iter().filter(|w| w.contains("root/wire not drawn")).count(), 1);
    lead.takes_ms.store(60, SeqCst);
    lead.fails_from.store(1000, SeqCst);
    vp.set_time(0.1);
    vp.input(Input::Play(Some(true)));
    vp.start_snapshot(1).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while vp.poll_snapshot().map(Result::unwrap).is_none() {
        assert!(Instant::now() < end);
        vp.tick(1.0 / 60.0);
    }
    vp.input(Input::Play(Some(false)));

    // An open off the host's thread holds nothing of it up.
    lead.takes_ms.store(1500, SeqCst);
    vp.load_ink_in_background(&fixture("moving.ink"), OpenOptions { fit_in_background: false, strands: Some(make), ..Default::default() });
    let mut longest = Duration::ZERO;
    let end = Instant::now() + Duration::from_secs(60);
    while vp.busy() {
        assert!(Instant::now() < end);
        let began = Instant::now();
        vp.poll_watch();
        longest = longest.max(began.elapsed());
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(vp.model().is_some() && longest < Duration::from_millis(1000), "{longest:?}");
}

#[test]
fn what_asks_where_a_strand_is_gets_where_it_is_then() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let (_, make) = lead();
    let open = |file: &Path, make: &strands::Make| {
        let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
        let info = vp.load_ink_with(file, OpenOptions { fit_in_background: false, strands: Some(make.clone()), ..Default::default() }).unwrap();
        (vp, info)
    };
    let (mut vp, _) = open(&fixture("moving.ink"), &make);
    let far = vp.corners_at(1.0).iter().map(|p| p[0]).fold(f64::MIN, f64::max);
    assert!((far - 200.0).abs() < 1.0, "a film is framed by where it goes: {far}");
    vp.set_time(1.0);
    assert!(vp.focus_part("root/wire"));
    settle(&mut vp);
    assert!((vp.camera().unwrap().target[0] - 90.0).abs() < 1.0, "{:?}", vp.camera());

    // The floor under it is of where it is, not of where it was when the model was smaller.
    vp.set_view_preset(ViewPreset::Iso);
    settle(&mut vp);
    for t in [0.0, 0.5, 1.0, 0.3] {
        vp.set_time(t);
        vp.snapshot(1).unwrap();
    }
    let (kept, _) = vp.snapshot(16).unwrap();
    let n = vp.model().unwrap().parts.len();
    vp.set_instance_modes(&vec![InstanceMode::Hidden; n]);
    vp.snapshot(1).unwrap();
    vp.reset_visibility();
    assert!(vp.snapshot(16).unwrap().0 == kept, "the floor made afresh is the one kept");

    // A model of nothing else: it opens, plays its motion, and is as large as the strand.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-strand-alone");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("alone.ink");
    std::fs::write(&file, "(import \"std\")\n(t-span 0 1s)\n(body wire (shape (box 4 4 4)))\n(assembly root (instance wire wire))\n").unwrap();
    let (mut vp, info) = open(&file, &make);
    assert!(info.boxes < 10_000, "{}", info.boxes);
    assert_eq!(vp.time_span(), Some((0.0, 1.0)));
    let (lo, hi) = vp.reach().unwrap();
    assert!((lo[0] + 20.0).abs() < 1.0 && hi[0].abs() < 1.0 && lo[2] > 4.0, "{lo:?} {hi:?}");
    vp.set_time(1.0);
    let (img, _) = vp.snapshot(1).unwrap();
    assert!((vp.bounds_of("root/wire").unwrap().1[0] - 200.0).abs() < 1.0);
    assert!(img.rgba.len() == (4 * W * H) as usize);
}

#[test]
fn a_strand_dragged_is_drawn_before_it_rests_and_rests_where_it_is_left() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    // A solver of 200 ms, that has something near by the time it is told to stop: 1 mm low.
    let (soon, given_up) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let ends = |t: f64| [[-20.0, 0.0, 5.0], [200.0 * t, 0.0, 5.0]];
    let counts = (soon.clone(), given_up.clone());
    let make = strands::Make(Arc::new(move |_| {
        let (soon, given_up) = counts.clone();
        let settle = move |pose: &ink_core::eval::Ctx, how: strands::How, stop: &(dyn Fn() -> bool + Sync)| {
            let began = Instant::now();
            while began.elapsed() < Duration::from_millis(200) && !stop() {
                std::thread::sleep(Duration::from_micros(200));
            }
            let rest = began.elapsed() >= Duration::from_millis(200);
            if how == strands::How::Whole && !rest {
                given_up.fetch_add(1, SeqCst);
                return Err("stopped".into());
            }
            soon.fetch_add(usize::from(!rest), SeqCst);
            let [from, to] = ends(pose.t).map(|p| [p[0], p[1], if rest { p[2] } else { p[2] - 1.0 }]);
            Ok(vec![vec![strands::Piece { from, to, bend: None }]])
        };
        vec![strands::Run {
            strands: vec![strands::Strand { path: "root/wire".into(), on: None, radius: 0.5, color: [0.1, 0.8, 0.1], roughness: 0.5 }],
            settle: Box::new(settle),
            ends: Box::new(move |pose| vec![ends(pose.t)]),
        }]
    }));
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    vp.load_ink_with(&fixture("moving.ink"), OpenOptions { fit_in_background: false, strands: Some(make), ..Default::default() }).unwrap();
    let now = |vp: &Viewport| {
        let (lo, hi) = vp.rods_drawn().expect("it is drawn");
        (f64::from(hi[0]), f64::from(lo[2]))
    };
    let mut near = 0;
    for k in 1..=60 {
        // (Each pose for two frames: at the second it is to be settled.)
        let t = f64::from((k + 1) / 2) / 30.0;
        vp.set_time(t);
        vp.tick(0.0);
        near += usize::from((now(&vp).0 - 200.0 * t).abs() < 1.0);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(near, 60, "its end is on its clamp in every frame");
    assert!(soon.load(SeqCst) > 20 && given_up.load(SeqCst) > 20, "drawn soon at {soon:?} poses, {given_up:?} settles left");
    let failed = |vp: &mut Viewport| vp.take_warnings().into_iter().filter(|w| w.contains("root/wire")).collect::<Vec<_>>();
    assert!(vp.strands_behind());
    assert_eq!(failed(&mut vp), Vec::<String>::new(), "what was told to stop has not failed");
    // Left and come back to while it settles, then left alone.
    for t in [1.0, 0.9, 1.0] {
        vp.set_time(t);
        vp.tick(0.0);
        std::thread::sleep(Duration::from_millis(15));
    }
    let end = Instant::now() + Duration::from_secs(20);
    let mut between = 0;
    while vp.strands_behind() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
        vp.tick(0.0);
        between += usize::from((3.6..4.4).contains(&now(&vp).1));
    }
    assert!(between > 3, "it passes over to its rest: {between}");
    assert_eq!(failed(&mut vp), Vec::<String>::new());
    assert!(now(&vp).1 > 4.3, "at rest: {:?}", now(&vp));
    vp.set_time(0.5);
    vp.snapshot(1).unwrap();
    assert!(!vp.strands_behind() && now(&vp).1 > 4.3, "a still is of it at rest: {:?}", now(&vp));
}

#[test]
fn a_free_wire_follows_a_slider_its_still_shape_was_laid_at_one_value_of() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/examples/filament-tube.ink");
    let sweep = ink_viewport::ink_open::Sweep { name: "head-x".into(), lo: -125.0, hi: 125.0, t: 0.0 };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);
    let info = vp.load_ink_with(&file, OpenOptions { fit_in_background: false, sweep: Some(sweep), ..Default::default() }).unwrap();
    let whole: Vec<_> = info.parts.iter().filter(|p| p.piece_of.is_none()).map(|p| p.path.clone()).collect();
    let tube = whole.iter().find(|p| p.ends_with("/tube")).unwrap_or_else(|| panic!("{whole:?}"));
    assert_eq!(whole.len(), 3, "the tube once, beside its two fittings: {whole:?}");
    for (u, x) in [(0.0, -125.0), (1.0, 125.0), (0.25, -62.5)] {
        vp.set_time(u);
        vp.snapshot(1).unwrap();
        let (lo, hi) = vp.bounds_of(tube).unwrap();
        // (2 mm in radius, and it may bow a little past where it is held.)
        let end = f64::from(if x < 0.0 { lo[0] } else { hi[0] });
        assert!((end - x).abs() < 12.0 && hi[2] > 100.0, "the head at {x}: {lo:?} {hi:?}");
    }
}
