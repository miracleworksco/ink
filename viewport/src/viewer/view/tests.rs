use super::pace::{LEAST, Remembered, WAIT_FIRST};
use super::*;
use crate::lit::Counts;
use crate::viewer::draw::Gpu;
use std::sync::Arc;

fn open_test_viewer(fixture: &str) -> Option<(Viewer, wgpu::Texture)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let gpu = Arc::new(Gpu::new(&instance, None).ok()?);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (w, h) = (128, 100);
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink").join(fixture);
    let opts = crate::OpenOptions { fit_in_background: false, ..Default::default() };
    let (model, _, _) = crate::load::open(&gpu, &file, &opts, &crate::ink_open::BodyCache::new(), crate::ink_open::FitNow::All, crate::March::Sampling, (w * h).into()).unwrap();
    let mut v = Viewer::new(gpu, format, (w, h), 1.0);
    v.loaded(model);
    Some((v, texture))
}

#[test]
fn selection_halo_stops_at_unfinished_pixels() {
    use crate::{frame::Seen, lit::shots::Cam, readback};
    use wgpu::{BufferUsages as Usage, util::DeviceExt};
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("solid.ink") else { return };
    let gpu = v.gpu.clone();
    let target = texture.create_view(&Default::default());
    let (w, h) = v.size;
    let buffer = |contents: &[u8], usage| gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage });
    let cam = Cam { eye: [0.0, 0.0, 1.0, 0.0], fwd: [0.0, 0.0, -1.0, 0.0], right: [1.0, 0.0, 0.0, 0.0], up: [0.0, 1.0, 0.0, 0.0], width: 3, height: 1, scale: 1.0, aspect: 3.0 };
    let cam = buffer(bytemuck::bytes_of(&cam), Usage::UNIFORM);
    let background = Seen { inst: -1, ..Default::default() };
    let seen = buffer(bytemuck::cast_slice(&[Seen { flags: 4, ..background }, Seen { flags: 1, ..background }, background]), Usage::STORAGE);
    let mut veil = [[0u32; 8]; 3];
    veil[1][4..7].fill(1.0f32.to_bits());
    veil[1][7] = 1 << 30;
    let veil = buffer(bytemuck::cast_slice(&veil), Usage::STORAGE);
    let image = buffer(bytemuck::cast_slice(&[0xff808080u32; 3]), Usage::STORAGE);
    v.shade.bind(&gpu.device, [&cam, &seen, &veil, &image], 0, true);
    v.set_overlay(false);
    v.show_was = Some(([[0.0; 3]; 4], 1.0, None));
    let draw = |v: &mut Viewer, look, selected| {
        v.last = Some(Frame { look, ..Default::default() });
        v.set_selected_instances(selected);
        v.show_again(&target).unwrap();
        let dst = readback::landing(&gpu.device, u64::from(4 * w * h));
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &dst, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: Some(h) } },
            texture.size(),
        );
        let pixels = readback::fetch(&gpu.device, &gpu.queue, enc, &dst);
        [w / 6, w / 2, 5 * w / 6].map(|x| pixels.as_chunks::<4>().0[(w * (h / 2) + x) as usize])
    };
    for look in [Look::Real, Look::Plain] {
        let original = draw(&mut v, look, &[]);
        let marked = draw(&mut v, look, &[0]);
        assert_eq!(marked[0], original[0], "{look:?}: unfinished pixels keep their colour");
        assert_ne!(marked[1], original[1], "{look:?}: an unsure veil hit is highlighted");
        assert_ne!(marked[2], original[2], "{look:?}: the halo reaches the finished background");
    }
}

#[test]
fn a_resting_preview_is_followed_by_full_size_before_aa() {
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("solid.ink") else { return };
    let (w, h) = v.size;
    let target = texture.create_view(&Default::default());
    let first = v.snapshot_frame(&target).unwrap().unwrap();
    assert_eq!((first.share, first.sample), (1.0, 1));

    v.per_look = Some(f64::MAX);
    v.nav.as_mut().unwrap().pose.yaw += 1.0;
    v.dirty = true;
    let preview = v.frame(&target).unwrap().unwrap();
    assert_eq!((preview.share, preview.sample), (LEAST, 0));
    assert!(!v.rested() && v.wants_frame());
    let mid = v.frame(&target).unwrap().unwrap();
    assert_eq!((mid.share, mid.sample), (0.45, 0));
    assert!(!v.rested() && v.wants_frame());
    let full = v.frame(&target).unwrap().unwrap();
    assert_eq!((full.share, full.sample, full.w, full.h), (1.0, 1, w, h));
    assert!(v.rested());
    assert_eq!(v.frame(&target).unwrap().unwrap().sample, 2);

    v.per_look = Some(f64::MAX);
    v.nav.as_mut().unwrap().pose.yaw += 1.0;
    v.dirty = true;
    let snapshot = v.snapshot_frame(&target).unwrap().unwrap();
    assert_eq!((snapshot.share, snapshot.sample, snapshot.look_ms), (1.0, 1, None));
}

#[test]
fn a_resting_frame_yields_between_bands_and_only_presents_when_complete() {
    use crate::{FrameSubmission, Viewport};
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("solid.ink") else { return };
    let (w, h) = v.size;
    let gpu = v.gpu.clone();
    let target = texture.create_view(&Default::default());
    v.set_overlay(false);
    v.input(Input::Lit(Some(false)));
    let fast = v.submit_frame(&target).unwrap().expect("one band completes in one tick");
    assert_eq!((fast.rounds, fast.unfinished), (1, 0));

    v.per_look = Some(f64::MAX);
    v.nav.as_mut().unwrap().pose.yaw += 1.0;
    v.dirty = true;
    let preview = v.submit_frame(&target).unwrap().unwrap();
    assert_eq!(preview.share, LEAST);
    let mid = v.submit_frame(&target).unwrap().unwrap();
    assert_eq!(mid.share, 0.45);
    v.model.as_ref().unwrap().note_single_round(w, h, Counts { left: 1, ..Default::default() });
    let mut vp = Viewport::new_in_memory(gpu.clone(), texture.format(), (w, h), 1.0);
    vp.v = v;
    let pixels = || {
        let dst = crate::readback::landing(&gpu.device, u64::from(4 * w * h));
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &dst, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: Some(h) } },
            texture.size(),
        );
        crate::readback::try_fetch(&gpu.device, &gpu.queue, enc, &dst).unwrap()
    };
    let previous = pixels();
    let mut submitted_bands = 0;
    let complete = loop {
        assert!(vp.wants_frame());
        match vp.submit_frame(&target).unwrap() {
            FrameSubmission::Pending => {
                submitted_bands += 1;
                assert!(submitted_bands < h, "an easy picture should finish within one band per row");
                assert!(vp.frame_pending(), "the next band is queued");
                assert_eq!(vp.submit_frame(&target).unwrap(), FrameSubmission::Pending, "one band in flight at a time");
                assert_eq!(pixels(), previous, "the target still holds the preview");
                assert!(vp.poll_frame().unwrap().is_none(), "a band does not have a frame receipt");
                assert!(!vp.frame_pending());
            }
            FrameSubmission::Ready(Some(frame)) => break frame,
            other => panic!("unexpected submission {other:?}"),
        }
    };
    assert!(submitted_bands > 1, "the frame advanced on {submitted_bands} separate submissions");
    assert!(complete.complete && complete.share == 1.0 && complete.sample == 1, "{complete:?}");
    assert!(!vp.wants_frame());
    let full = pixels();
    assert_ne!(full, previous);
    vp.v.dirty = true;
    let (sync, frame) = vp.snapshot(1).unwrap();
    assert!(frame.unwrap().complete);
    assert_eq!(sync.rgba, full, "progressive and synchronous pictures match");
}

#[test]
fn an_async_snapshot_yields_between_bands_and_matches_the_synchronous_one() {
    use crate::Viewport;
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("solid.ink") else { return };
    let (w, h) = v.size;
    let gpu = v.gpu.clone();
    let target = texture.create_view(&Default::default());
    v.set_overlay(false);
    v.input(Input::Lit(Some(false)));
    v.submit_frame(&target).unwrap().unwrap();
    let mut vp = Viewport::new_in_memory(gpu, texture.format(), (w, h), 1.0);
    vp.v = v;
    let bands = |vp: &mut Viewport| {
        vp.v.model.as_ref().unwrap().note_single_round(w, h, Counts { left: 1, ..Default::default() });
        vp.v.dirty = true;
    };
    bands(&mut vp);
    let (sync, sync_frame) = vp.snapshot(1).unwrap();
    bands(&mut vp);
    vp.start_snapshot(1).unwrap();
    let (mut waits, mut between_bands) = (0, 0);
    let (image, frame) = loop {
        match vp.poll_snapshot() {
            None => {
                assert!(vp.snapshot_pending() && vp.next_wake().is_some_and(|t| t <= Instant::now() + std::time::Duration::from_millis(2)));
                waits += 1;
                if vp.v.resting_in_progress() {
                    vp.tick(0.0);
                    assert!(vp.v.snapshot_accumulating && !vp.v.in_snapshot);
                    between_bands += 1;
                }
                assert!(waits < 10_000, "the snapshot finishes");
                // Poll as the window does. A busy loop can exhaust the poll
                // budget before Metal delivers its completion callback.
                #[cfg(target_os = "macos")]
                std::thread::sleep(vp.next_wake().unwrap().saturating_duration_since(Instant::now()));
            }
            Some(done) => break done.unwrap(),
        }
    };
    assert!(between_bands > 1, "the snapshot's picture was drawn over several polls ({between_bands} with a picture under way)");
    assert!(!vp.snapshot_pending() && vp.poll_snapshot().is_none());
    assert!(!vp.v.snapshot_accumulating && !vp.v.in_snapshot);
    let (frame, sync_frame) = (frame.unwrap(), sync_frame.unwrap());
    assert!(frame.complete && frame.share == 1.0 && frame.width == w, "{frame:?}");
    assert_eq!((frame.sample, frame.look), (sync_frame.sample, sync_frame.look));
    assert_eq!(image, sync, "the async snapshot's pixels are the synchronous one's");

    bands(&mut vp);
    vp.start_snapshot(1).unwrap();
    assert!(vp.poll_snapshot().is_none() && vp.v.resting_in_progress());
    vp.cancel_snapshot();
    assert!(!vp.snapshot_pending() && vp.poll_snapshot().is_none());
    assert!(!vp.v.snapshot_accumulating && !vp.v.in_snapshot);
    bands(&mut vp);
    vp.start_snapshot(1).unwrap();
    let again = std::iter::repeat_with(|| vp.poll_snapshot()).find_map(|r| r).unwrap().unwrap().0;
    assert_eq!(again, sync);
    assert!(vp.take_warnings().is_empty());
}

#[test]
fn picking_and_sync_redraw_and_unchanged_inputs_work_during_progressive_rest() {
    use crate::{Drag, FrameSubmission, Input as PublicInput, Viewport};
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("solid.ink") else { return };
    let (w, h) = v.size;
    let gpu = v.gpu.clone();
    let target = texture.create_view(&Default::default());
    v.set_overlay(false);
    v.input(Input::Lit(Some(false)));
    v.submit_frame(&target).unwrap().unwrap();
    v.per_look = Some(f64::MAX);
    v.nav.as_mut().unwrap().pose.yaw += 1.0;
    v.dirty = true;
    let preview = v.submit_frame(&target).unwrap().unwrap();
    assert_eq!(preview.share, LEAST);
    let mid = v.submit_frame(&target).unwrap().unwrap();
    assert_eq!(mid.share, 0.45);
    v.model.as_ref().unwrap().note_single_round(w, h, Counts { left: 1, ..Default::default() });
    let mut vp = Viewport::new_in_memory(gpu, texture.format(), (w, h), 1.0);
    vp.v = v;

    assert_eq!(vp.submit_frame(&target).unwrap(), FrameSubmission::Pending);
    assert!(vp.v.resting_in_progress());

    let same_time = vp.v.time;
    let same_pose = vp.v.nav.as_ref().unwrap().pose;
    vp.set_time(same_time);
    vp.v.input(Input::Eye(same_pose));
    assert!(vp.v.resting_in_progress(), "unchanged time/eye keeps progressive resting frame alive");

    vp.input(PublicInput::SpaceMouse([0.04, 0.0, 0.0, 0.0, 1.0, 0.0]));
    vp.input(PublicInput::SpaceMouseButton(27));
    vp.input(PublicInput::SpaceMouse([0.0, 0.0, 0.0, 0.0, 0.0, 1.0]));
    assert!(vp.v.resting_in_progress(), "idle and rotation-locked axes keep a resting frame alive");
    vp.input(PublicInput::SpaceMouse([0.0; 6]));
    vp.input(PublicInput::SpaceMouseButton(27));

    let (cx, cy) = (w as f64 * 0.5, h as f64 * 0.5);
    assert!(vp.pick(cx, cy).is_some(), "pick succeeds during a progressive resting frame");
    vp.input(PublicInput::Cursor { x: cx, y: cy });
    vp.input(PublicInput::Press(Drag::Orbit));
    vp.input(PublicInput::Release);
    assert!(vp.selected().is_some(), "click-select keeps selection during progressive rest");

    vp.v.model.as_ref().unwrap().note_single_round(w, h, Counts { left: 1, ..Default::default() });
    vp.v.dirty = true;
    assert_eq!(vp.submit_frame(&target).unwrap(), FrameSubmission::Pending);
    assert!(vp.v.resting_in_progress());
    vp.v.dirty = true;
    assert!(vp.render_to(&target).is_ok(), "synchronous render_to drains cancelled resting band without validation error");
}

#[test]
fn input_discards_an_incomplete_resting_frame() {
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("turning.ink") else { return };
    let view = texture.create_view(&Default::default());
    v.input(Input::Lit(Some(false)));
    v.snapshot_frame(&view).unwrap();
    for change in 0..3 {
        let (w, h) = v.full();
        v.model.as_ref().unwrap().note_single_round(w, h, Counts { left: 1, ..Default::default() });
        v.dirty = true;
        assert!(v.submit_frame(&view).unwrap().is_none());
        assert!(v.frame_pending() && v.wants_frame(), "the first band is queued");
        match change {
            0 => {
                let mut pose = v.nav.as_ref().unwrap().pose;
                pose.yaw += 15.0;
                v.input(Input::Eye(pose));
            }
            1 => v.input(Input::Time(0.5)),
            _ => assert!(v.set_modes(&[crate::InstanceMode::Hidden])),
        }
        assert!(!v.resting_in_progress() && v.frame_pending(), "input cancelled the picture with at most one band left on the GPU");
        v.gpu.try_wait().unwrap();
        assert!(v.poll_frame().unwrap().is_none() && v.wants_frame());
        assert!(!v.frame_pending(), "the cancelled band had no successor");
        let next = v.snapshot_frame(&view).unwrap().unwrap();
        assert_eq!((next.share, next.unfinished), (1.0, 0));
        assert_eq!(next.moment.unwrap().1, v.time);
    }
    assert!(v.under_part(64.0, 50.0).is_none(), "the hidden instance is gone");
}

#[test]
fn paused_scrubbing_takes_a_fresh_trial_and_uses_the_remembered_cost() {
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("turning.ink") else { return };
    let view = texture.create_view(&Default::default());
    v.input(Input::Lit(Some(false)));
    v.snapshot_frame(&view).unwrap();
    v.per_look = Some(f64::MAX);
    let ceiling = Some(Remembered { top: 0.75, then: None, wait: WAIT_FIRST, since: 0, fitted: 0 });
    v.ceiling = ceiling;
    v.input(Input::Time(0.5));
    let f = v.frame(&view).unwrap().unwrap();
    assert!(!f.moving && f.look_ms.is_some() && f.share == LEAST, "{f:?}");
    assert_eq!(f.moment.unwrap().1, 0.5);
    assert_eq!(v.ceiling, ceiling);
}

#[test]
fn a_slow_playback_frame_sizes_the_next_one_without_a_blocking_trial() {
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("turning.ink").filter(|(v, _)| v.gpu.timer) else {
        eprintln!("skipped: needs GPU timestamps");
        return;
    };
    let view = texture.create_view(&Default::default());
    v.set_overlay(false);
    v.input(Input::Lit(Some(false)));
    v.input(Input::Play(Some(true)));
    v.tick(0.1);
    let first = v.frame(&view).unwrap().unwrap();
    assert!(first.moving && first.gpu_ms.is_some() && first.unfinished == 0 && first.unsure == [0, 0], "{first:?}");

    // Make the timing input slow on every GPU. Still submit and read the actual next frame.
    v.moving_was.as_mut().unwrap().1 = 2.0 * v.moving_ms;
    v.tick(0.1);
    assert!(v.submit_frame(&view).unwrap().is_none() && v.frame_pending());
    v.gpu.try_wait().unwrap();
    let next = v.poll_frame().unwrap().unwrap();
    assert!(next.look_ms.is_none() && next.unfinished == 0 && next.unsure == [0, 0], "{next:?}");
    assert!(next.moment.unwrap().1 > first.moment.unwrap().1);
    v.tick(0.1);
    let sync = v.frame(&view).unwrap().unwrap();
    assert!(sync.look_ms.is_none() && sync.moment.unwrap().1 > next.moment.unwrap().1, "{sync:?}");
}

#[test]
fn seeking_while_playing_takes_a_fresh_trial_without_resetting_pacing() {
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("turning.ink") else { return };
    let view = texture.create_view(&Default::default());
    v.set_overlay(false);
    v.input(Input::Lit(Some(false)));
    v.input(Input::Play(Some(true)));
    let first = v.frame(&view).unwrap().unwrap();
    assert!(first.moving);
    v.per_look = Some(f64::MAX);
    v.moving_was = Some((0.5, 3.0, 0.1));
    v.step = 1.0;
    let ceiling = Some(Remembered { top: 0.75, then: None, wait: WAIT_FIRST, since: 0, fitted: 0 });
    v.ceiling = ceiling;
    v.input(Input::Time(0.5));
    assert_eq!(v.moving_was, Some((0.5, 3.0, 0.1)));
    let f = v.submit_frame(&view).unwrap().expect("the seek takes a fresh trial");
    assert!(f.moving && f.look_ms.is_some() && f.share == LEAST, "{f:?}");
    assert_eq!(f.moment.unwrap().1, 0.5);
    assert_eq!(v.ceiling, ceiling);
}

#[test]
fn edge_shading_matches_across_band_seams_and_retry_rounds_in_studio() {
    use crate::Viewport;
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("subsystems.ink") else { return };
    let (w, h) = v.size;
    let gpu = v.gpu.clone();
    v.set_overlay(false);
    v.input(Input::Lit(Some(true)));
    let mut vp = Viewport::new_in_memory(gpu.clone(), texture.format(), (w, h), 1.0);
    vp.v = v;

    // Baseline: single band, single round in studio lighting (`edge_at` active).
    vp.v.samples = 0;
    vp.v.dirty = true;
    let (single, _) = vp.snapshot(1).unwrap();
    let single_f = vp.v.last.unwrap();
    assert_eq!((single_f.rounds, single_f.unfinished), (1, 0), "{single_f:?}");

    // Force multi-band splitting across the middle of the geometry: band seam must be bit-exact.
    vp.v.model.as_ref().unwrap().note_single_round(w, h, Counts { left: 1, ..Default::default() });
    vp.v.samples = 0;
    vp.v.dirty = true;
    let (banded, _) = vp.snapshot(1).unwrap();
    let banded_f = vp.v.last.unwrap();
    assert_eq!(banded_f.unfinished, 0, "{banded_f:?}");
    assert!(banded_f.submissions > single_f.submissions, "expected multi-band submissions: {banded_f:?} vs {single_f:?}");
    let seam_diffs = single.rgba.as_chunks::<4>().0.iter().zip(banded.rgba.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
    assert_eq!(seam_diffs, 0, "multi-band studio frame differed at {seam_diffs} pixels across band seams");

    // Force bounded-work retries on a single band: round-0 shade must defer until retries finish gbuf.
    vp.v.model.as_ref().unwrap().bands.set(0.0);
    vp.v.work = 150_000;
    vp.v.samples = 0;
    vp.v.dirty = true;
    let (retry_a, _) = vp.snapshot(1).unwrap();
    let retry_f = vp.v.last.unwrap();
    assert_eq!(retry_f.unfinished, 0, "{retry_f:?}");
    assert!(retry_f.rounds > 1, "expected retry rounds under tight work budget: {retry_f:?}");
    vp.v.model.as_ref().unwrap().bands.set(0.0);
    vp.v.samples = 0;
    vp.v.dirty = true;
    let (retry_b, _) = vp.snapshot(1).unwrap();
    let nondet_diffs = retry_a.rgba.as_chunks::<4>().0.iter().zip(retry_b.rgba.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
    assert_eq!(nondet_diffs, 0, "retried studio captures differed at {nondet_diffs} pixels");
    let retry_diffs = single.rgba.as_chunks::<4>().0.iter().zip(retry_a.rgba.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
    assert_eq!(retry_diffs, 0, "retried studio frame differed from single-round frame at {retry_diffs} pixels");
}

#[test]
fn marched_picture_is_identical_across_band_counts() {
    use crate::{Input, LookMode, OpenOptions, Viewport};

    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let Ok(gpu) = Gpu::new(&instance, None).map(Arc::new) else { return };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/subsystems.ink");
    let opts = OpenOptions { fit: false, ..Default::default() };
    let (w, h) = (192u32, 128u32);
    let mpx = f64::from(w) * f64::from(h) / 1e6;

    let mut imgs = Vec::new();
    for &band_count in &[1u32, 2u32, 4u32] {
        let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb, (w, h), 1.0);
        vp.input(Input::Look(LookMode::Real));
        vp.set_ao(true);
        vp.load_ink_with(&path, opts.clone()).unwrap();
        let target_density = if band_count == 1 { 0.0 } else { band_count as f64 / mpx };
        vp.v.model.as_ref().unwrap().bands.set(target_density);
        let (img, info) = vp.snapshot(2).unwrap();
        let info = info.expect("snapshot frame info");
        assert!(info.complete && info.sample == 2, "bands={band_count}: {info:?}");
        imgs.push((band_count, img));
    }
    for (band_count, img) in &imgs[1..] {
        let diffs = imgs[0].1.rgba.as_chunks::<4>().0.iter().zip(img.rgba.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
        assert_eq!(diffs, 0, "unfitted marched picture differed at {diffs} pixels between 1 band and {band_count} bands");
    }
}

/// An animated streamline moves with time alone: at rest the viewer shows its picture again each
/// frame while one is shown, and asks for no frame once none is (hidden, or still).
#[test]
fn animated_streamlines_draw_again_at_rest_only_while_shown() {
    use crate::{SimOverlay, Viewport};
    let _gpu = crate::gpu_test_lock();
    let Some((mut v, texture)) = open_test_viewer("solid.ink") else { return };
    let (w, h) = v.size;
    let target = texture.create_view(&Default::default());
    v.set_overlay(false);
    v.input(Input::Lit(Some(false)));
    let mut vp = Viewport::new_in_memory(v.gpu.clone(), texture.format(), (w, h), 1.0);
    vp.v = v;
    let rest = |vp: &mut Viewport| {
        for _ in 0..64 {
            if !vp.wants_frame() {
                return;
            }
            vp.v.frame(&target).unwrap();
        }
        panic!("the view never rests");
    };
    rest(&mut vp);
    let flow = |visible, animated| -> SimOverlay {
        serde_json::from_value(
            serde_json::json!({ "id": "flow", "title": "flow", "visible": visible, "polylines": [{ "points_mm": [[-5, 0, 0], [5, 0, 0]], "animated": animated }] }),
        )
        .unwrap()
    };
    vp.v.set_sim_overlays(vec![flow(true, true)]);
    for frame in 0..4 {
        assert!(vp.wants_frame(), "frame {frame}: a shown pulse is drawn again");
        vp.v.frame(&target).unwrap();
    }
    vp.v.set_sim_overlays(vec![flow(false, true)]);
    rest(&mut vp);
    vp.v.set_sim_overlays(vec![flow(true, false)]);
    rest(&mut vp);
}
