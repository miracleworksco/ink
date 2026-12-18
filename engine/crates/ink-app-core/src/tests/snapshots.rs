use super::*;

#[test]
fn viewer_snapshot_draws_only_what_is_seen() {
    let (mut c, _) = core("snapshot");
    open(&mut c, "a.ink").unwrap();
    let e = ask(&mut c, |tx| ViewerCall::Snapshot(SnapshotRequest { t: Some(1.0), view: Some(ViewPreset::Top), ..Default::default() }, tx));
    assert!(e.unwrap_err().to_string().contains("view, t cannot be drawn off screen"));
    let size = |c: &mut AppCore, width, height| {
        let s = ask(c, |tx| ViewerCall::Snapshot(SnapshotRequest { width, height, ..Default::default() }, tx)).unwrap();
        let png = image::load_from_memory(&s.png).unwrap();
        assert_eq!((png.width(), png.height()), (s.width, s.height), "as the PNG says");
        (s.width, s.height)
    };
    assert_eq!(size(&mut c, None, None), (80, 40), "the view's own size");
    assert_eq!(size(&mut c, Some(40), None), (40, 20), "the width asked, its shape kept");
    assert_eq!(size(&mut c, None, Some(10)), (20, 10));
    assert_eq!(size(&mut c, Some(30), Some(30)), (30, 15), "within both");
    assert_eq!(size(&mut c, Some(4000), Some(4000)), (80, 40), "never larger than the view");
}

#[test]
fn visual_markup_draws_picks_annotates_snapshot_and_clears_on_camera_move() {
    use crate::markup::MarkupTool;

    let (mut c, seen) = core("markup");
    c.toggle_markup_mode();
    assert!(!c.markup.active);

    let _dir = open(&mut c, "a.ink").unwrap();
    c.toggle_markup_mode();
    assert!(c.markup.active);

    c.markup_press(40.0, 150.0, (400, 300));
    c.markup_drag(80.0, 150.0, (400, 300));
    c.markup_drag(80.0, 190.0, (400, 300));
    assert!(c.markup_release((400, 300)));
    assert_eq!(c.markup.strokes.len(), 1);
    assert_eq!(c.markup.hit_part_names(), vec!["beam"]);

    c.set_markup_tool(MarkupTool::Arrow);
    c.markup_press(120.0, 150.0, (400, 300));
    c.markup_drag(200.0, 150.0, (400, 300));
    assert!(c.markup_release((400, 300)));
    assert_eq!(c.markup.strokes.len(), 2);

    let st = c.viewer_state();
    assert!(st.notes.iter().any(|n| n.contains("visual markup") && n.contains("viewer_snapshot")), "{:?}", st.notes);

    c.send("check this clearance");
    assert!(!c.markup.active);
    assert_eq!(c.markup.strokes.len(), 2);
    c.tick(0.016);
    let reply = c.state.chat.last().unwrap().text.clone();
    assert!(reply.contains("with your 3D markup"), "{reply}");

    let snap = ask(&mut c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx)).unwrap();
    let decoded = image::load_from_memory(&snap.png).unwrap().to_rgba8();
    let has_red_ink = decoded.pixels().any(|p| p[0] > 200 && p[1] < 110 && p[2] < 110);
    assert!(has_red_ink, "snapshot must contain composited redline markup");

    seen.borrow_mut().events.push_back(ViewEvent::Refined(c.state.assembly.clone()));
    c.tick(0.016);
    assert_eq!(c.markup.strokes.len(), 2);

    let mut reduced = c.state.assembly.clone();
    reduced.parts.retain(|p| p.id != "root/arm/beam");
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(reduced));
    c.tick(0.016);
    assert!(!c.markup.has_strokes(), "watched reload clears stale live marks");

    let frozen = ask(&mut c, |tx| ViewerCall::Snapshot(SnapshotRequest { markup_id: Some(1), ..Default::default() }, tx)).unwrap();
    let frozen_img = image::load_from_memory(&frozen.png).unwrap().to_rgba8();
    assert!(frozen_img.pixels().any(|p| p[0] > 200 && p[1] < 110 && p[2] < 110), "immutable markup_id=1 survives reload & camera move");
    let small = ask(&mut c, |tx| ViewerCall::Snapshot(SnapshotRequest { markup_id: Some(1), width: Some(100), ..Default::default() }, tx)).unwrap();
    assert!(small.width <= 100);
    assert!(ask(&mut c, |tx| ViewerCall::Snapshot(SnapshotRequest { markup_id: Some(999), ..Default::default() }, tx)).is_err());

    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(assembly::Assembly { file: c.state.assembly.file.clone(), name: "a".into(), ..test_robot() }));
    c.tick(0.016);

    c.focus(Some("intake"));
    c.toggle_markup_mode();
    c.markup_press(40.0, 150.0, (400, 300));
    c.markup_release((400, 300));
    assert!(c.markup.hit_part_names().is_empty(), "ghosted arm/beam must not be picked while focused on intake");
    c.focus(None);
    assert!(!c.markup.has_strokes(), "focus change clears stale marks");

    assert!(c.markup.active);
    c.markup_press(40.0, 150.0, (400, 300));
    c.markup_release((400, 300));
    c.markup_press(60.0, 150.0, (400, 300));
    c.markup_release((400, 300));
    assert_eq!(c.markup.strokes.len(), 2);
    assert!(c.undo_markup());
    assert_eq!(c.markup.strokes.len(), 1);

    c.select(Some("root/arm/beam"));
    assert!(c.markup.active);
    c.let_go();
    assert!(!c.markup.active && c.markup.has_strokes() && c.state.selection.is_some());
    c.let_go();
    assert!(!c.markup.has_strokes() && c.state.selection.is_some());
    c.let_go();
    assert!(c.state.selection.is_none());

    c.toggle_markup_mode();
    c.markup_press(50.0, 50.0, (400, 300));
    c.markup_release((400, 300));
    c.zoom(200.0, 150.0, 1.0);
    assert!(!c.markup.has_strokes());

    c.markup_press(50.0, 50.0, (400, 300));
    c.markup_release((400, 300));
    c.scrub(1.5);
    assert!(!c.markup.has_strokes(), "time scrub clears stale marks");

    c.markup_press(50.0, 50.0, (400, 300));
    c.markup_release((400, 300));
    c.toggle_slice();
    assert!(!c.markup.has_strokes(), "slice change clears stale marks");
    c.set_slice_plane(None);

    c.markup_press(50.0, 50.0, (400, 300));
    c.markup_release((400, 300));
    seen.borrow_mut().camera = Some(CameraPose { yaw: 12.0, ..POSE });
    c.tick(0.016);
    assert!(!c.markup.has_strokes(), "silent camera glide/sub-slop drift clears stale marks on tick");

    c.markup_press(50.0, 50.0, (400, 300));
    c.markup_release((400, 300));
    let _ = ask(&mut c, |tx| ViewerCall::Camera(CameraRequest { view: Some(ViewPreset::Top), ..Default::default() }, tx)).unwrap();
    assert!(!c.markup.has_strokes());

    c.markup_press(50.0, 50.0, (400, 300));
    c.markup_release((400, 300));
    let same = c.state.assembly.file.clone();
    c.open_path(&same);
    assert!(!c.markup.has_strokes() && !c.markup.active, "same-file open clears markup immediately");

    c.enable_presentation_tracking();
    c.tick(0.016);
    assert!(!c.view_in_sync());
    c.mark_presented();
    assert!(c.view_in_sync());
    c.toggle_markup_mode();
    c.markup_press(40.0, 150.0, (400, 300));
    assert!(c.markup_release((600, 300)));
    assert!(c.markup.hit_part_names().is_empty(), "mismatched release frame must not pick");
    c.clear_markup_strokes();

    c.toggle_slice();
    assert!(!c.view_in_sync());
    c.mark_presented();
    assert!(c.view_in_sync());

    seen.borrow_mut().events.push_back(ViewEvent::Reloading);
    seen.borrow_mut().events.push_back(ViewEvent::Refined(c.state.assembly.clone()));
    seen.borrow_mut().events.push_back(ViewEvent::Failed { message: "bad save".into(), kept: true });
    c.tick(0.016);
    assert!(c.view_in_sync(), "Reloading, Refined, and kept-model Failed must not block markup");

    let viewer = c.viewer.clone();
    let (mut q, _) = core("markup-pins");
    let _qdir = open(&mut q, "a.ink").unwrap();
    q.toggle_markup_mode();
    for i in 0..20 {
        q.markup_press(50.0 + i as f32, 50.0, (400, 300));
        q.markup_release((400, 300));
        q.send("queued annotated turn");
        q.toggle_markup_mode();
    }
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let async_snap = rt.block_on(q.viewer.snapshot(SnapshotRequest { markup_id: Some(1), ..Default::default() })).unwrap();
    let async_img = image::load_from_memory(&async_snap.png).unwrap().to_rgba8();
    assert!(async_img.pixels().any(|p| p[0] > 200 && p[1] < 110 && p[2] < 110));
    q.tick(0.016);
    assert!(rt.block_on(q.viewer.snapshot(SnapshotRequest { markup_id: Some(1), ..Default::default() })).is_err());
    assert!(rt.block_on(q.viewer.snapshot(SnapshotRequest { markup_id: Some(20), ..Default::default() })).is_ok());
    let _ = viewer;
}

fn yaw_of(png: &[u8]) -> u8 {
    image::load_from_memory(png).unwrap().to_rgba8().get_pixel(0, 0)[2]
}

fn mcp_pose(yaw: f64) -> ink_agent::viewer_mcp::CameraPose {
    let (s, c) = yaw.to_radians().sin_cos();
    ink_agent::viewer_mcp::CameraPose {
        eye: [500.0 * c, 500.0 * s, 0.0],
        target: [0.0; 3],
        up: [0.0, 0.0, 1.0],
        projection: ink_agent::viewer_mcp::Projection::Perspective,
        fov_deg: Some(30.0),
    }
}

#[test]
fn a_viewer_snapshot_is_taken_across_ticks_and_the_calls_after_it_wait() {
    let (mut c, seen) = core("snapshot-async");
    open(&mut c, "a.ink").unwrap();
    seen.borrow_mut().snapshot_steps = 3;
    let mut snap = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest { width: Some(40), ..Default::default() }, tx));
    let mut cam = call(&c, |tx| ViewerCall::Camera(CameraRequest { pose: Some(mcp_pose(90.0)), ..Default::default() }, tx));
    let mut state = call(&c, ViewerCall::State);
    c.tick(0.016);
    assert_eq!(seen.borrow().begun, 1);
    assert!(c.backend.frame_pending(), "the skin polls promptly while it is under way");
    for _ in 0..2 {
        assert!(snap.try_recv().is_err() && cam.try_recv().is_err() && state.try_recv().is_err(), "under way: the calls after it wait");
        assert_eq!(seen.borrow().camera, Some(POSE), "the eye is not moved under the snapshot asked first");
        c.tick(0.016);
    }
    c.tick(0.016);
    let s = snap.try_recv().unwrap().unwrap();
    assert_eq!((s.width, s.height), (40, 20), "made smaller as asked");
    assert_eq!(yaw_of(&s.png), 45, "of the eye before the camera call that came after it");
    assert!(cam.try_recv().unwrap().is_ok() && state.try_recv().unwrap().camera.is_some(), "then the rest, in order, the same tick");
    assert!((seen.borrow().camera.unwrap().yaw - 90.0).abs() < 1e-9);
    assert_eq!(c.served.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(), [("viewer_camera", 1), ("viewer_snapshot", 1), ("viewer_state", 1)]);
    assert!(!c.backend.frame_pending(), "nothing left to poll fast for");

    let mut first = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    let mut second = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    let ticks = ticks_until(&mut c, 20, |_| second.try_recv().is_ok());
    assert!(first.try_recv().unwrap().is_ok());
    assert_eq!(ticks, 7, "four polls each (the first as begun), one after the other");
    assert_eq!(seen.borrow().cancelled, 0);
}

#[test]
fn a_snapshot_whose_caller_gave_up_is_stopped_and_the_next_call_answered() {
    let (mut c, seen) = core("snapshot-abandoned");
    open(&mut c, "a.ink").unwrap();
    seen.borrow_mut().snapshot_steps = 10;
    let snap = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    let mut state = call(&c, ViewerCall::State);
    c.tick(0.016);
    assert!(state.try_recv().is_err());
    drop(snap);
    c.tick(0.016);
    assert_eq!((seen.borrow().cancelled, c.abandoned), (1, 1), "stopped, not taken");
    assert_eq!(c.served.get("viewer_snapshot"), None, "given up on: dropped, not answered");
    assert!(state.try_recv().unwrap().file.is_some(), "the call after it answered the same tick");
    assert!(!c.backend.frame_pending());
    let mut snap = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    let cam = call(&c, |tx| ViewerCall::Camera(CameraRequest { pose: Some(mcp_pose(10.0)), ..Default::default() }, tx));
    c.tick(0.016);
    drop(cam);
    ticks_until(&mut c, 12, |_| snap.try_recv().is_ok());
    c.tick(0.016);
    assert_eq!((c.abandoned, seen.borrow().camera), (2, Some(POSE)), "the eye was not moved for a caller that gave up");
}

#[test]
fn marks_sent_are_taken_first_and_an_agents_snapshot_is_begun_again_after() {
    let (mut c, seen) = core("markup-async");
    open(&mut c, "a.ink").unwrap();
    seen.borrow_mut().snapshot_steps = 2;
    let mut agent = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    c.tick(0.016);
    assert_eq!(seen.borrow().begun, 1);
    send_marks(&mut c, "this edge");
    send_marks(&mut c, "and this one");
    assert_eq!(seen.borrow().begun, 2, "the marks' picture; the second turn over the same view shares it");
    assert_eq!(seen.borrow().cancelled, 1, "the agent's stopped for it");
    ticks_until(&mut c, 20, |_| agent.try_recv().is_ok());
    assert_eq!(seen.borrow().begun, 3, "the agent's begun again after");
    assert_eq!(c.served.get("viewer_snapshot"), Some(&1), "counted once, though begun twice");
    for id in [1, 2] {
        let frozen = c.markup_store.resolve_blocking(id, None, None).unwrap();
        assert!(red_ink(&frozen.png), "turn {id}'s marks over its picture");
        assert_eq!(yaw_of(&frozen.png), 45);
    }
    assert!(!c.state.chat.iter().any(|m| m.text.contains("Could not capture")));
}

#[test]
fn the_view_changed_before_the_marked_up_picture_was_taken_fails_it_never_misaligns() {
    type Change = fn(&mut AppCore, &Rc<RefCell<Seen>>);
    let changes: [(&str, Change); 9] = [
        ("a cut", |c, _| c.set_slice_plane(Some(SlicePlane { origin: [0.0; 3], normal: [1.0, 0.0, 0.0] }))),
        ("Solo", |c, _| c.set_solo(Some(vec!["root/arm/beam".into()]))),
        ("the time", |c, _| c.scrub(1.0)),
        ("colours", |c, _| c.set_part_colors(vec![("root/arm/beam".into(), [1.0, 0.0, 0.0])])),
        ("the look", |c, _| c.toggle_real_look()),
        ("a click selecting", |c, _| c.click(10.0, 10.0)),
        ("a save read again", |c, seen| {
            let a = c.state.assembly.clone();
            seen.borrow_mut().events.push_back(ViewEvent::Reloaded(a));
        }),
        ("another model opened", |c, _| c.open_path(&c.project.join("b.ink"))),
        ("an eye's glide", |_, seen| seen.borrow_mut().camera = Some(CameraPose { yaw: 120.0, ..POSE })),
    ];
    for (n, (what, change)) in changes.into_iter().enumerate() {
        let (mut c, seen) = core(&format!("markup-changed-{n}"));
        open(&mut c, "a.ink").unwrap();
        seen.borrow_mut().snapshot_steps = 3;
        send_marks(&mut c, "look here");
        assert!(c.capture.is_some(), "{what}: under way after Send returned");
        change(&mut c, &seen);
        for _ in 0..5 {
            c.tick(0.016);
        }
        let e = c.markup_store.resolve_blocking(1, None, None).unwrap_err().to_string();
        assert!(e.contains("markup snapshot 1 was not taken") && e.contains("3D view changed"), "{what}: {e}");
        assert!(c.state.chat.iter().any(|m| m.text.contains("Could not capture the 3D markup snapshot")), "{what}: the user is told");
        assert!(c.capture.is_none() && !c.backend.frame_pending(), "{what}: stopped, nothing left to poll");
        assert!(seen.borrow().cancelled >= 1, "{what}: the view's snapshot stopped, not read");
    }

    let (mut c, seen) = core("markup-unchanged");
    open(&mut c, "a.ink").unwrap();
    seen.borrow_mut().snapshot_steps = 3;
    send_marks(&mut c, "third");
    let mut cam = call(&c, |tx| ViewerCall::Camera(CameraRequest { pose: Some(mcp_pose(90.0)), ..Default::default() }, tx));
    let mut frozen = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest { markup_id: Some(1), ..Default::default() }, tx));
    let ticks = ticks_until(&mut c, 20, |_| frozen.try_recv().is_ok());
    assert!(ticks >= 3, "answered once the picture was taken");
    assert!(cam.try_recv().unwrap().is_ok());
    let f = c.markup_store.resolve_blocking(1, None, None).unwrap();
    assert!(red_ink(&f.png) && yaw_of(&f.png) == 45, "of the eye the marks were drawn over, not the agent's after");
}

#[test]
fn an_agents_snapshot_carries_the_marks_shown_only_over_the_view_they_were_drawn_on() {
    let (mut c, seen) = core("agent-marks");
    open(&mut c, "a.ink").unwrap();
    c.toggle_markup_mode();
    c.markup_press(30.0, 20.0, (80, 40));
    c.markup_drag(50.0, 20.0, (80, 40));
    assert!(c.markup_release((80, 40)));
    seen.borrow_mut().snapshot_steps = 2;
    let mut snap = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    ticks_until(&mut c, 10, |_| snap.try_recv().is_ok_and(|s| red_ink(&s.unwrap().png)));
    let mut snap = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    c.tick(0.016);
    c.set_part_colors(vec![("root/arm/beam".into(), [0.0, 0.0, 1.0])]);
    assert!(c.markup.has_strokes());
    let mut got = None;
    ticks_until(&mut c, 10, |_| {
        got = snap.try_recv().ok();
        got.is_some()
    });
    assert!(!red_ink(&got.unwrap().unwrap().png), "no marks over a picture other than theirs");
}

#[test]
fn a_snapshot_while_the_motion_plays_holds_time_steady_then_resumes() {
    let (mut c, seen) = core("snapshot-playing");
    open(&mut c, "a.ink").unwrap();
    c.toggle_play();
    assert!(c.state.playing);
    c.tick(0.016);
    let t_before = seen.borrow().time;
    assert!(t_before > 0.0);
    seen.borrow_mut().snapshot_steps = 3;
    let mut snap = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    let mut state = call(&c, ViewerCall::State);
    let mut during = Vec::new();
    ticks_until(&mut c, 10, |c| {
        if c.capture.is_some() {
            during.push(seen.borrow().time);
        }
        snap.try_recv().is_ok()
    });
    assert!(!during.is_empty() && during.iter().all(|&t| t == t_before), "playback seeks pause during capture so resting renders finish: {during:?}");
    assert!(state.try_recv().is_ok(), "queued viewer_state completes right after the snapshot");
    assert!(c.state.playing);
    assert!(seen.borrow().time > t_before, "playback resumes immediately once capture finishes");
}

#[test]
fn resizing_between_markup_sends_starts_a_new_snapshot_at_the_new_size() {
    let (mut c, seen) = core("snapshot-resize-markup");
    open(&mut c, "a.ink").unwrap();
    let narrow = (128, 80);
    let wide = (192, 80);
    seen.borrow_mut().size = Some(narrow);
    seen.borrow_mut().snapshot_steps = 3;

    c.toggle_markup_mode();
    c.markup_press(40.0, 40.0, narrow);
    c.markup_drag(70.0, 40.0, narrow);
    assert!(c.markup_release(narrow));
    c.send("narrow mark");
    assert_eq!(seen.borrow().begun, 1);

    seen.borrow_mut().size = Some(wide);
    c.markup_press(175.0, 40.0, wide);
    c.markup_drag(185.0, 40.0, wide);
    assert!(c.markup_release(wide));
    c.send("wide edge mark");

    assert_eq!(seen.borrow().cancelled, 1, "narrow capture must not be shared with wide markup");
    assert_eq!(seen.borrow().begun, 2, "second send must begin a fresh capture at the new size");
    ticks_until(&mut c, 10, |c| c.capture.is_none());

    let err1 = c.markup_store.resolve_blocking(1, None, None).unwrap_err().to_string();
    assert!(err1.contains("3D view changed"), "first turn reports view change cleanly: {err1}");

    let shot2 = c.markup_store.resolve_blocking(2, None, None).unwrap();
    let img = image::load_from_memory(&shot2.png).unwrap().to_rgba8();
    assert_eq!((img.width(), img.height()), wide);
    let right_edge_red = (170..192).any(|x| {
        (30..50).any(|y| {
            let p = img.get_pixel(x, y);
            p[0] > 180 && p[1] < 120 && p[2] < 120
        })
    });
    assert!(right_edge_red, "second turn's mark near the right edge of 192x80 must not be clipped");
}

#[test]
fn moving_the_agents_to_another_folder_drops_their_snapshot_and_calls_waiting() {
    let (mut c, seen) = core("snapshot-switch");
    open(&mut c, "a.ink").unwrap();
    seen.borrow_mut().snapshot_steps = 10;
    let mut snap = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    let mut cam = call(&c, |tx| ViewerCall::Camera(CameraRequest { pose: Some(mcp_pose(10.0)), ..Default::default() }, tx));
    c.tick(0.016);
    let elsewhere = project("snapshot-switch-elsewhere");
    assert!(c.switch_project(&elsewhere));
    assert!(c.capture.is_none() && c.viewer_queue.is_empty() && seen.borrow().cancelled == 1);
    assert!(snap.try_recv().is_err() && cam.try_recv().is_err(), "dropped: the old agent's calls fail");
    c.tick(0.016);
    assert_eq!(seen.borrow().camera, Some(POSE));
}

fn host_device() -> Option<(wgpu::Device, wgpu::Queue, wgpu::Adapter)> {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(desc);
    let adapter = rt.block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok()?;
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        return None;
    }
    let (device, queue) = rt.block_on(adapter.request_device(&ink_viewport::Gpu::device_descriptor(&adapter))).ok()?;
    Some((device, queue, adapter))
}

#[test]
fn a_real_view_takes_snapshots_across_ticks() {
    let Some((device, queue, adapter)) = host_device() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    const SIZE: (u32, u32) = (320, 200);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let make_target = |(w, h): (u32, u32)| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default())
    };
    let target = make_target(SIZE);
    let backend = crate::backend::InkViewportBackend::new(&device, &queue, Some(adapter), format, 1.0);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../viewport/tests/ink");
    let mut c = AppCore::new(Box::new(backend), dir.clone(), Vec::new(), |_, _| Box::new(MockAgent::new(Duration::ZERO)) as Box<dyn AgentBridge>);
    let t = std::time::Instant::now();
    let turn = |c: &mut AppCore| {
        c.tick(0.016);
        c.backend.render_to(&target, SIZE).unwrap();
        std::thread::sleep(Duration::from_millis(1));
        assert!(t.elapsed() < Duration::from_secs(120), "the view never got there");
    };
    let settle = |c: &mut AppCore| {
        while !c.model_shown() || c.backend.wants_frame() || c.backend.frame_pending() {
            turn(c);
        }
    };
    c.open_path(&dir.join("subsystems.ink"));
    settle(&mut c);

    c.zoom(160.0, 100.0, 0.5);
    turn(&mut c);
    let mut snap = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    c.tick(0.016);
    assert!(snap.try_recv().is_err() && c.capture.is_some() && c.backend.frame_pending(), "begun, its pictures and read not waited on");
    while c.capture.is_some() {
        turn(&mut c);
    }
    let s = snap.try_recv().unwrap().unwrap();
    let img = image::load_from_memory(&s.png).unwrap().to_rgba8();
    assert_eq!((img.width(), img.height()), SIZE);
    let coloured = img.pixels().filter(|p| p[0].abs_diff(p[1]) > 40 || p[0].abs_diff(p[2]) > 40).count();
    assert!(coloured > 100, "the model is in it ({coloured} pixels)");

    settle(&mut c);
    let mark = |c: &mut AppCore| {
        if !c.markup.active {
            c.toggle_markup_mode();
        }
        c.markup_press(100.0, 100.0, SIZE);
        c.markup_drag(220.0, 100.0, SIZE);
        assert!(c.markup_release(SIZE));
    };
    mark(&mut c);
    c.send("this");
    while c.capture.is_some() {
        turn(&mut c);
    }
    let frozen = c.markup_store.resolve_blocking(1, None, None).unwrap();
    assert!(red_ink(&frozen.png), "the marks over the picture");
    assert!(!c.state.chat.iter().any(|m| m.text.contains("Could not capture")), "{:?}", c.state.chat.last());

    settle(&mut c);
    c.zoom(160.0, 100.0, 0.5);
    turn(&mut c);
    mark(&mut c);
    c.send("and this");
    assert!(c.capture.is_some());
    c.press(160.0, 100.0, false, false);
    c.drag_to(200.0, 110.0);
    c.release();
    while c.capture.is_some() {
        turn(&mut c);
    }
    let e = c.markup_store.resolve_blocking(2, None, None).unwrap_err().to_string();
    assert!(e.contains("3D view changed"), "{e}");
    assert!(c.state.chat.iter().any(|m| m.text.contains("Could not capture the 3D markup snapshot")));

    settle(&mut c);
    c.zoom(160.0, 100.0, -0.5);
    turn(&mut c);
    let mut snap = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    c.tick(0.016);
    assert!(c.capture.is_some());
    let at_once = c.backend.snapshot().unwrap();
    assert_eq!((at_once.width, at_once.height), SIZE);
    turn(&mut c);
    let e = snap.try_recv().unwrap().unwrap_err().to_string();
    assert!(e.contains("stopped"), "{e}");
    assert!(c.capture.is_none());

    let narrow = (1280, 800);
    let wide = (1920, 800);
    let narrow_target = make_target(narrow);
    let wide_target = make_target(wide);
    c.backend.render_to(&narrow_target, narrow).unwrap();
    while c.backend.wants_frame() || c.backend.frame_pending() {
        c.tick(0.016);
        c.backend.render_to(&narrow_target, narrow).unwrap();
        std::thread::sleep(Duration::from_millis(1));
        assert!(t.elapsed() < Duration::from_secs(120), "the view never got there");
    }
    if !c.markup.active {
        c.toggle_markup_mode();
    }
    c.markup_press(400.0, 400.0, narrow);
    c.markup_drag(600.0, 400.0, narrow);
    assert!(c.markup_release(narrow));
    c.send("before resize");
    c.backend.render_to(&wide_target, wide).unwrap();
    c.markup_press(1760.0, 400.0, wide);
    c.markup_drag(1880.0, 400.0, wide);
    assert!(c.markup_release(wide));
    c.send("after resize");
    while c.capture.is_some() {
        c.tick(0.016);
        c.backend.render_to(&wide_target, wide).unwrap();
        std::thread::sleep(Duration::from_millis(1));
        assert!(t.elapsed() < Duration::from_secs(120), "the view never got there");
    }
    let resized = c.markup_store.resolve_blocking(4, None, None).unwrap();
    let resized_img = image::load_from_memory(&resized.png).unwrap().to_rgba8();
    assert_eq!((resized_img.width(), resized_img.height()), (1600, 667));
    let edge_red = (1450..1590).any(|x| {
        (300..370).any(|y| {
            let p = resized_img.get_pixel(x, y);
            p[0] > 180 && p[1] < 120 && p[2] < 120
        })
    });
    assert!(edge_red, "right-edge markup after resize must land on the wider snapshot");

    let big = narrow;
    let big_target = narrow_target;
    let turn_big = |c: &mut AppCore| {
        c.tick(0.002);
        c.backend.render_to(&big_target, big).unwrap();
        std::thread::sleep(Duration::from_millis(2));
        assert!(t.elapsed() < Duration::from_secs(120), "the view never got there");
    };
    c.open_path(&dir.join("moving.ink"));
    while !c.model_shown() || c.backend.wants_frame() || c.backend.frame_pending() {
        turn_big(&mut c);
    }
    c.toggle_play();
    assert!(c.state.playing);
    turn_big(&mut c);
    let mut snap = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    let mut state = call(&c, ViewerCall::State);
    let snap_start = std::time::Instant::now();
    turn_big(&mut c);
    while c.capture.is_some() {
        turn_big(&mut c);
        assert!(snap_start.elapsed() < Duration::from_secs(15), "playing snapshot timed out");
    }
    let playing_shot = snap.try_recv().unwrap().unwrap();
    let playing_img = image::load_from_memory(&playing_shot.png).unwrap().to_rgba8();
    assert_eq!((playing_img.width(), playing_img.height()), big);
    assert!(state.try_recv().is_ok(), "viewer_state behind playing snapshot answered promptly");
    assert!(c.state.playing);
    let t_after_snap = c.state.time;
    turn_big(&mut c);
    assert!(c.state.time > t_after_snap, "playback resumed after snapshot");
}
