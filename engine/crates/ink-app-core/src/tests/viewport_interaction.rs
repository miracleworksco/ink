use ink_agent::viewer_mcp::SlicePlane as McpSlicePlane;

use super::*;
use crate::core::{SliceAxis, normalized_slice_t, slice_offset_from_t};
use crate::state::Scope;

#[test]
fn the_empty_stage_answers_every_tool_honestly() {
    let (mut c, _) = core("empty");
    assert!(!c.has_model() && c.state.assembly.parts.is_empty() && c.state.chat_open);
    assert_eq!(c.model_title(), "");
    let s = ask(&mut c, ViewerCall::State);
    assert_eq!((s.file, s.target, s.build, s.camera), (None, None, BuildStatus::Empty, None));
    assert!(s.notes.iter().any(|n| n.contains("viewer_open")), "{:?}", s.notes);
    let snap = ask(&mut c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    assert_eq!(snap.unwrap_err().to_string(), "no model is shown yet");
    let cam = ask(&mut c, |tx| ViewerCall::Camera(CameraRequest::default(), tx));
    assert!(cam.unwrap_err().to_string().contains("no model loaded"));
    let cam = ask(&mut c, |tx| ViewerCall::Camera(CameraRequest { focus: Some("root/arm".into()), ..Default::default() }, tx));
    assert!(cam.is_err(), "nothing to frame");
    let inspect = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { keep: Some(vec!["arm".into()]), ..Default::default() }, tx));
    assert!(inspect.unwrap_err().to_string().contains("no subsystem arm"));
    c.click(10.0, 10.0);
    c.let_go();
    c.scrub(3.0);
    c.toggle_play();
    c.fit();
    assert!(c.state.selection.is_none() && c.state.time == 0.0 && !c.state.playing);
    assert!(!c.tick(0.016), "nothing happened");
}

#[test]
fn viewer_camera_moves_the_eye_and_says_where() {
    let (mut c, seen) = core("camera");
    open(&mut c, "a.ink").unwrap();
    let pose = ask(&mut c, |tx| ViewerCall::Camera(CameraRequest { view: Some(ViewPreset::Top), ..Default::default() }, tx)).unwrap();
    assert_eq!((seen.borrow().preset, c.view), (Some(VpViewPreset::Top), Some(VpViewPreset::Top)), "the view pill follows");
    assert!((pose.target, pose.fov_deg) == ([0.0; 3], Some(30.0)));
    let e = ask(&mut c, |tx| ViewerCall::Camera(CameraRequest { focus: Some("root/nope".into()), ..Default::default() }, tx));
    assert!(e.unwrap_err().to_string().contains("no part or subsystem matched"));
    ask(&mut c, |tx| ViewerCall::Camera(CameraRequest { focus: Some("root/arm".into()), ..Default::default() }, tx)).unwrap();
    assert_eq!(c.view, None, "framed: off the standard view");
    let asked = ink_agent::viewer_mcp::CameraPose {
        eye: [100.0, 0.0, 0.0],
        target: [0.0; 3],
        up: [0.0, 0.0, 1.0],
        projection: ink_agent::viewer_mcp::Projection::Perspective,
        fov_deg: Some(40.0),
    };
    ask(&mut c, |tx| ViewerCall::Camera(CameraRequest { pose: Some(asked), ..Default::default() }, tx)).unwrap();
    let flown = seen.borrow().camera.unwrap();
    assert!((flown.distance - 100.0).abs() < 1e-9 && flown.yaw.abs() < 1e-9 && flown.pitch.abs() < 1e-9 && flown.fov == 40.0, "{flown:?}");
}

/// A pose is aimed as the viewport aims one: straight down reads like the top view, and an eye on
/// its target or a lens no viewer draws is refused rather than flown to.
#[test]
fn viewer_camera_aims_a_pose_as_the_viewport_does_and_refuses_impossible_ones() {
    let (mut c, seen) = core("camera-pose");
    open(&mut c, "a.ink").unwrap();
    let pose = |eye, fov_deg| ink_agent::viewer_mcp::CameraPose { eye, target: [0.0; 3], up: [0.0, 0.0, 1.0], projection: ink_agent::viewer_mcp::Projection::Perspective, fov_deg };
    let fly = |c: &mut AppCore, p| ask(c, |tx| ViewerCall::Camera(CameraRequest { pose: Some(p), ..Default::default() }, tx));
    fly(&mut c, pose([0.0, 0.0, 100.0], Some(40.0))).unwrap();
    let down = seen.borrow().camera.unwrap();
    assert_eq!(down.yaw, VpViewPreset::Top.angles().0, "screen-up is the model's back, as in the top view: {down:?}");
    assert!(down.pitch <= 89.5 && down.target == [0.0; 3] && (down.distance - 100.0).abs() < 1e-9, "{down:?}");
    for bad in [pose([0.0; 3], Some(40.0)), pose([100.0, 0.0, 0.0], Some(0.0)), pose([100.0, 0.0, 0.0], Some(-30.0)), pose([100.0, 0.0, 0.0], Some(500.0))] {
        assert!(fly(&mut c, bad.clone()).is_err(), "{bad:?}");
        assert_eq!(seen.borrow().camera, Some(down), "{bad:?} moved the eye");
    }
    fly(&mut c, pose([100.0, 0.0, 0.0], None)).unwrap();
    assert_eq!(seen.borrow().camera.unwrap().fov, 40.0, "no fov keeps the lens");
}

#[test]
fn playback_controls_the_same_clock_as_the_user_without_toggling_on_retries() {
    use ink_agent::viewer_mcp::PlaybackAction::{Pause, Play, Restart};
    let (mut c, seen) = core("playback");
    let send = |c: &mut AppCore, action| ask(c, |tx| ViewerCall::Playback(action, tx));
    assert!(send(&mut c, Play).is_err());
    open(&mut c, "a.ink").unwrap();
    c.state.assembly.time_span = (1.0, 4.0);
    assert_eq!(c.viewer_state().time_span, Some([1.0, 4.0]));
    c.scrub(2.0);
    c.state.select(Some("root/arm/beam"), Some([1.0; 3]));
    send(&mut c, Play).unwrap();
    ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { t: Some(2.0), ..Default::default() }, tx)).unwrap();
    assert!(!c.state.playing, "explicit seek pauses even at the current time");
    send(&mut c, Play).unwrap();
    send(&mut c, Play).unwrap();
    c.tick(0.25);
    assert!(c.state.playing);
    assert_eq!(seen.borrow().time, 2.25);
    assert_eq!(c.viewer_state().selection.unwrap().point, None);
    send(&mut c, Pause).unwrap();
    send(&mut c, Pause).unwrap();
    c.tick(0.25);
    assert!(!c.state.playing);
    assert_eq!(seen.borrow().time, 2.25);
    send(&mut c, Restart).unwrap();
    assert!(c.state.playing);
    assert_eq!(seen.borrow().time, 1.0);
    c.tick(0.25);
    send(&mut c, Restart).unwrap();
    assert!(c.state.playing);
    assert_eq!(seen.borrow().time, 1.0);
    c.scrub(4.0);
    send(&mut c, Play).unwrap();
    assert_eq!(seen.borrow().time, 1.0);
    send(&mut c, Pause).unwrap();
    c.state.assembly.time_span = (0.0, 0.0);
    assert_eq!(c.viewer_state().time_span, None);
    assert!(send(&mut c, Play).is_err());
    assert!(!c.state.playing);
}

#[test]
fn viewer_inspect_moves_time_and_ghosts_and_says_what_it_cannot() {
    let (mut c, seen) = core("inspect");
    open(&mut c, "a.ink").unwrap();
    c.toggle_play();
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { t: Some(2.5), keep: Some(vec!["arm".into()]), forces: Some(true), ..Default::default() }, tx)).unwrap();
    assert_eq!((s.t, s.focus.as_deref(), s.ghosting, s.forces_shown), (2.5, Some("arm"), true, false));
    assert_eq!(s.forces.as_ref().map(|f| f.status), Some(ForceStatus::NoInk), "{:?}", s.forces);
    assert_eq!((seen.borrow().time, seen.borrow().focus.as_deref(), c.state.playing), (2.5, Some("arm"), false));
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { keep: Some(vec!["arm".into()]), ..Default::default() }, tx)).unwrap();
    assert_eq!(s.focus.as_deref(), Some("arm"));
    let e = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { keep: Some(vec!["arm".into(), "intake".into()]), ..Default::default() }, tx));
    assert!(e.unwrap_err().to_string().contains("one subsystem"));
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { ghost: Some(false), ..Default::default() }, tx)).unwrap();
    assert_eq!((s.focus, s.ghosting, seen.borrow().focus.clone()), (None, false, None));
    let slice = McpSlicePlane { origin: [0.0, 0.0, 40.0], normal: [0.0, 0.0, 2.0] };
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { slice: Some(slice), ..Default::default() }, tx)).unwrap();
    assert_eq!(s.slice, Some(McpSlicePlane { origin: [0.0, 0.0, 40.0], normal: [0.0, 0.0, 1.0] }));
    assert!(!s.notes.iter().any(|n| n.contains("Slice is not drawn")), "{:?}", s.notes);
    let e = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { slice: Some(McpSlicePlane { origin: [0.0; 3], normal: [0.0; 3] }), ..Default::default() }, tx));
    assert!(e.unwrap_err().to_string().contains("non-zero normal"));
    let e = ask(&mut c, |tx| {
        ViewerCall::Inspect(InspectRequest { slice: Some(McpSlicePlane { origin: [0.0; 3], normal: [1.0, 0.0, 0.0] }), clear_slice: Some(true), ..Default::default() }, tx)
    });
    assert!(e.unwrap_err().to_string().contains("clear_slice"));
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { clear_slice: Some(true), ..Default::default() }, tx)).unwrap();
    assert!(s.slice.is_none());
}

#[test]
fn the_viewer_is_answered_by_the_apps_loop() {
    let (mut c, _) = core("loop");
    open(&mut c, "a.ink").unwrap();
    let viewer = c.viewer.clone();
    let asked = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        rt.block_on(async {
            let state = viewer.state().await.unwrap();
            let focus = |part: &str| CameraRequest { focus: Some(part.into()), ..Default::default() };
            assert_eq!(viewer.camera(focus("root/arm")).await.unwrap(), None);
            assert!(viewer.camera(focus("root/nope")).await.is_err());
            let mut pose = state.camera.clone().unwrap();
            pose.eye = [100.0, 0.0, 0.0];
            pose.fov_deg = None;
            let exact = CameraRequest { pose: Some(pose.clone()), ..Default::default() };
            assert_eq!(viewer.camera(exact).await.unwrap(), Some(pose));
            (state, viewer.snapshot(SnapshotRequest::default()).await)
        })
    });
    let t = std::time::Instant::now();
    while !asked.is_finished() && t.elapsed() < Duration::from_secs(10) {
        c.tick(0.016);
        std::thread::sleep(Duration::from_millis(1));
    }
    let (state, snap) = asked.join().unwrap();
    assert_eq!(state.file.as_deref(), Some("a.ink"));
    assert!(snap.is_ok());
    assert_eq!(c.served.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(), [("viewer_camera", 3), ("viewer_snapshot", 1), ("viewer_state", 1)]);
}

#[test]
fn clicks_keys_and_a_new_model() {
    let (mut c, seen) = core("clicks");
    open(&mut c, "a.ink").unwrap();
    c.click(10.0, 10.0);
    assert_eq!(c.state.selection.as_ref().map(|s| (s.part_id.as_str(), s.point)), Some(("root/arm/beam", Some([1.0, 2.0, 3.0]))));
    c.focus(Some("arm"));
    c.set_solo(Some(vec!["root/arm/beam".into()]));
    seen.borrow_mut().selection.clear();
    c.let_go();
    assert!(c.state.selection.is_none() && c.solo.is_none() && seen.borrow().solo.is_none());
    assert_eq!(seen.borrow().selection, [None], "the view was told the part is let go of");
    assert_eq!(c.state.scope, Scope::Subsystem("arm".into()));
    c.let_go();
    assert_eq!((c.state.scope.clone(), seen.borrow().focus.clone()), (Scope::Project, None));
    c.click(500.0, 10.0);
    assert!(c.state.selection.is_none(), "a click on nothing");
    c.view_preset(VpViewPreset::Front);
    c.pointer(Pointer::Down { x: 1.0, y: 1.0, pan: false });
    c.pointer(Pointer::Move { x: 9.0, y: 1.0 });
    c.pointer(Pointer::Up);
    assert_eq!(seen.borrow().pointer[..], [Pointer::Down { x: 1.0, y: 1.0, pan: false }, Pointer::Move { x: 9.0, y: 1.0 }, Pointer::Up]);
    assert_eq!(c.view, Some(VpViewPreset::Front));
    c.zoom(5.0, 6.0, 1.0);
    assert_eq!((c.view, seen.borrow().pointer.last()), (None, Some(&Pointer::Move { x: 5.0, y: 6.0 })), "zoomed at the pointer");
    c.send("hello");
    assert!(c.open_text("(body p (shape (box 2 2 2)))"));
    assert!(!c.open_text("  "), "nothing to open");
    c.tick(0.016);
    assert_eq!((c.loads, c.state.assembly.file.file_name().unwrap().to_str()), (2, Some("pasted.ink")));
    assert!(c.state.chat.iter().any(|m| m.text == "hello"));
}

#[test]
fn viewer_inspect_without_ghosting_lets_go_of_solo_too() {
    let (mut c, seen) = core("inspect-solo");
    open(&mut c, "a.ink").unwrap();
    c.set_solo(Some(vec!["root/arm/beam".into()]));
    assert!(ask(&mut c, ViewerCall::State).ghosting, "parts alone are ghosting");
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { ghost: Some(false), ..Default::default() }, tx)).unwrap();
    assert!(!s.ghosting && c.solo.is_none() && seen.borrow().solo.is_none());
}

#[test]
fn a_call_given_up_on_is_not_carried_out() {
    let (mut c, _) = core("abandoned");
    let viewer = c.viewer.clone();
    let (tx, rx) = oneshot::channel();
    drop(rx);
    viewer.send_for_test(ViewerCall::Open(OpenRequest { file: "a.ink".into(), target: None }, tx));
    c.tick(0.016);
    c.tick(0.016);
    assert_eq!((c.loads, c.abandoned, c.served.len()), (0, 1, 0), "not opened");
    assert!(!c.has_model());
}

#[test]
fn a_drag_is_not_a_click_and_moves_the_eye_off_the_view() {
    let (mut c, seen) = core("drag");
    open(&mut c, "a.ink").unwrap();
    c.view_preset(VpViewPreset::Front);
    c.press(10.0, 10.0, false, true);
    c.drag_to(12.0, 11.0);
    assert!(c.release());
    assert_eq!(c.state.selection.as_ref().map(|s| s.part_id.as_str()), Some("root/arm/beam"));
    assert_eq!(c.view, Some(VpViewPreset::Front), "a click leaves the view where it is");
    c.select(None);
    c.press(10.0, 10.0, true, false);
    c.drag_to(40.0, 10.0);
    c.release();
    assert!(c.state.selection.is_none() && c.view.is_none());
    c.press(10.0, 10.0, true, false);
    c.release();
    assert!(c.state.selection.is_none());
    seen.borrow_mut().pointer.clear();
    c.press(10.0, 10.0, false, true);
    c.drag_to(90.0, 10.0);
    c.press(20.0, 20.0, false, true);
    assert_eq!(
        seen.borrow().pointer[..],
        [Pointer::Down { x: 10.0, y: 10.0, pan: false }, Pointer::Move { x: 90.0, y: 10.0 }, Pointer::Up, Pointer::Down { x: 20.0, y: 20.0, pan: false }]
    );
    assert!(c.release() && !c.release(), "one release a press");
}

#[test]
fn solo_never_outlives_what_it_was_of() {
    let (mut c, seen) = core("solo-rules");
    open(&mut c, "a.ink").unwrap();
    let alone = |c: &AppCore| (c.solo.clone(), seen.borrow().solo.clone());
    c.click(10.0, 10.0);
    c.toggle_solo_selected();
    assert!(c.solo.is_some());
    c.click(500.0, 10.0);
    assert_eq!(alone(&c), (None, None), "the sky clicked: nothing alone");
    c.select(Some("root/arm/beam"));
    c.toggle_solo_selected();
    c.select(None);
    assert_eq!(alone(&c), (None, None));
    c.select(Some("root/arm/beam"));
    c.toggle_solo_selected();
    c.select(Some("root/arm/beam"));
    assert!(c.state.selection.is_none());
    assert_eq!(alone(&c), (None, None));
    c.select(Some("root/arm/beam"));
    c.toggle_solo_selected();
    c.focus(Some("intake"));
    assert_eq!(alone(&c), (None, None));
    c.focus(None);
    c.select(Some("root/arm/beam"));
    c.toggle_solo_selected();
    c.focus(Some("arm"));
    let beam = Some(vec!["root/arm/beam".to_string()]);
    assert_eq!(alone(&c), (beam.clone(), beam));
    ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { keep: Some(vec!["intake".into()]), ..Default::default() }, tx)).unwrap();
    assert_eq!(alone(&c), (None, None));
    assert!(!ask(&mut c, ViewerCall::State).ghosting || c.state.scope != Scope::Project);
}

#[test]
fn slice_controls_cut_flip_preserve_across_reloads_and_clear_on_new_model() {
    let (mut c, seen) = core("slice");
    c.toggle_slice();
    assert!(c.slice_plane().is_none());
    let e = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { slice: Some(McpSlicePlane { origin: [0.0; 3], normal: [1.0, 0.0, 0.0] }), ..Default::default() }, tx));
    assert!(e.unwrap_err().to_string().contains("no model is shown"));
    assert!(c.viewer_state().slice.is_none());

    open(&mut c, "a.ink").unwrap();
    let e = ask(&mut c, |tx| {
        ViewerCall::Inspect(
            InspectRequest { t: Some(3.0), keep: Some(vec!["arm".into()]), slice: Some(McpSlicePlane { origin: [0.0; 3], normal: [0.0; 3] }), ..Default::default() },
            tx,
        )
    });
    assert!(e.is_err());
    assert_eq!((c.state.time, c.state.scope.clone(), c.slice_plane()), (0.0, Scope::Project, None));

    let k = 2.0_f64.powi(185);
    let e = ask(&mut c, |tx| {
        ViewerCall::Inspect(InspectRequest { slice: Some(McpSlicePlane { origin: [k, k, -36.75 * k], normal: [1.0, 0.1484375, 0.03125] }), ..Default::default() }, tx)
    });
    assert!(e.unwrap_err().to_string().contains("too large"));
    assert!(c.slice_plane().is_none());

    let s =
        ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { slice: Some(McpSlicePlane { origin: [10.0, 20.0, 30.0], normal: [0.0, 0.0, 1e-200] }), ..Default::default() }, tx))
            .unwrap();
    assert_eq!(s.slice, Some(McpSlicePlane { origin: [10.0, 20.0, 30.0], normal: [0.0, 0.0, 1.0] }));
    c.set_slice_offset(55.0);
    assert_eq!(c.slice_plane(), Some(SlicePlane { origin: [10.0, 20.0, 55.0], normal: [0.0, 0.0, 1.0] }));
    let _ =
        ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { slice: Some(McpSlicePlane { origin: [0.0; 3], normal: [1.0, 2.0_f64.powi(-21), 0.0] }), ..Default::default() }, tx))
            .unwrap();
    assert_eq!(c.slice_axis(), None);
    c.set_slice_plane(None);

    assert!((normalized_slice_t(-100.0, 100.0, 0.0) - 0.5).abs() < 1e-6);
    assert!((normalized_slice_t(-40.0, -20.0, -30.0) - 0.5).abs() < 1e-6);
    assert!((normalized_slice_t(-50.0, 0.0, -25.0) - 0.5).abs() < 1e-6);
    assert!((normalized_slice_t(5.0, 5.0, 5.0) - 0.5).abs() < 1e-6);
    assert!((slice_offset_from_t(-40.0, -20.0, 0.5) - (-30.0)).abs() < 1e-9);
    c.toggle_slice();
    assert_eq!(c.slice_axis(), Some(SliceAxis::X));
    assert_eq!(c.slice_plane(), Some(SlicePlane { origin: [0.0, 0.0, 100.0], normal: [-1.0, 0.0, 0.0] }));
    assert_eq!(c.slice_slider_range(), Some(((-100.0, 100.0), 0.0)));

    c.set_slice_axis(SliceAxis::Z);
    assert_eq!(c.slice_plane(), Some(SlicePlane { origin: [0.0, 0.0, 100.0], normal: [0.0, 0.0, -1.0] }));
    c.set_slice_offset(42.0);
    assert_eq!(c.slice_plane(), Some(SlicePlane { origin: [0.0, 0.0, 42.0], normal: [0.0, 0.0, -1.0] }));
    c.flip_slice();
    assert_eq!(c.slice_plane(), Some(SlicePlane { origin: [0.0, 0.0, 42.0], normal: [0.0, 0.0, 1.0] }));

    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(c.state.assembly.clone()));
    c.tick(0.016);
    assert_eq!(c.slice_plane(), Some(SlicePlane { origin: [0.0, 0.0, 42.0], normal: [0.0, 0.0, 1.0] }));
    seen.borrow_mut().events.push_back(ViewEvent::Refined(c.state.assembly.clone()));
    c.tick(0.016);
    assert_eq!(c.slice_plane(), Some(SlicePlane { origin: [0.0, 0.0, 42.0], normal: [0.0, 0.0, 1.0] }));

    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { slice: Some(McpSlicePlane { origin: [10.0, 20.0, 30.0], normal: [3.0, 4.0, 0.0] }), ..Default::default() }, tx))
        .unwrap();
    assert_eq!(s.slice, Some(McpSlicePlane { origin: [10.0, 20.0, 30.0], normal: [0.6, 0.8, 0.0] }));
    assert_eq!(c.slice_axis(), None);
    assert_eq!(c.slice_slider_range(), None);
    c.flip_slice();
    let flipped = c.slice_plane().unwrap();
    assert_eq!(flipped.origin, [10.0, 20.0, 30.0]);
    assert!(flipped.normal.iter().zip([-0.6, -0.8, 0.0]).all(|(a, b)| (a - b).abs() < 1e-12), "{flipped:?}");

    c.focus(Some("arm"));
    c.select(Some("root/arm/beam"));
    c.let_go();
    assert!(c.state.selection.is_none() && c.state.scope == Scope::Subsystem("arm".into()) && c.slice_plane().is_some());
    c.let_go();
    assert!(c.state.scope == Scope::Project && c.slice_plane().is_some());
    c.let_go();
    assert!(c.slice_plane().is_none());

    c.toggle_slice();
    assert!(c.slice_plane().is_some());
    open(&mut c, "b.ink").unwrap();
    assert!(c.slice_plane().is_none());

    assert!(c.real_look());
    c.dirty = false;
    c.toggle_real_look();
    assert!(!c.real_look() && c.dirty);
    c.toggle_real_look();
    assert!(c.real_look());
}

#[test]
fn a_cad_mouse_moves_the_eye_only_while_the_window_has_the_keyboard() {
    let (mut c, seen) = core("cad-mouse");
    open(&mut c, "a.ink").unwrap();
    c.view_preset(VpViewPreset::Top);
    c.toggle_markup_mode();
    c.markup_press(50.0, 50.0, (400, 300));
    c.markup_release((400, 300));
    assert!(c.markup.has_strokes());

    assert!(!c.window_active, "a skin says the window has the keyboard; until then, no CAD mouse");
    seen.borrow_mut().cad_report = true;
    seen.borrow_mut().cad_moves_camera = true;
    c.tick(0.016);
    assert_eq!(seen.borrow().cad_asked.last(), Some(&false));
    assert!(c.markup.has_strokes() && c.view == Some(VpViewPreset::Top), "unfocused, nothing the user drew or chose is lost");

    c.window_active = true;
    seen.borrow_mut().cad_report = false;
    seen.borrow_mut().cad_moves_camera = false;
    c.dirty = false;
    assert!(!c.tick(0.016));
    assert_eq!(seen.borrow().cad_asked.last(), Some(&true));
    assert!(c.markup.has_strokes() && c.view == Some(VpViewPreset::Top), "ignored SpaceMouse input must keep markup and preset");

    seen.borrow_mut().cad_report = true;
    seen.borrow_mut().cad_moves_camera = true;
    c.dirty = false;
    assert!(c.tick(0.016));
    assert_eq!(seen.borrow().cad_asked.last(), Some(&true));
    assert!(c.dirty && c.view.is_none() && !c.markup.has_strokes());

    c.view_preset(VpViewPreset::Front);
    seen.borrow_mut().cad_report = true;
    seen.borrow_mut().cad_moves_camera = true;
    let reloaded = c.state.assembly.clone();
    seen.borrow_mut().events.push_back(ViewEvent::Reloaded(reloaded));
    assert!(c.tick(0.016));
    assert!(c.view.is_none(), "same-tick reload must not leave stale Front preset lit");

    c.view_preset(VpViewPreset::Front);
    c.tick(0.016);
    assert_eq!(c.view, Some(VpViewPreset::Front));
}
