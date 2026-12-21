mod checks;
mod forces;
mod materials_and_mass;
mod parts;
mod project_lifecycle;
mod snapshots;
mod viewport_interaction;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use ink_agent::viewer_mcp::{BuildStatus, CameraRequest, ForceStatus, InspectRequest, OpenRequest, SnapshotRequest, ViewPreset, ViewerController};
use ink_viewport::{CameraPose, SlicePlane, ViewPreset as VpViewPreset};
use tokio::sync::oneshot;

use crate::AppCore;
use crate::assembly::{self, test_robot};
use crate::backend::{Captured, Pick, Pointer, Rgba, ViewEvent, ViewportBackend};
use crate::live_agent::ViewerCall;
use crate::state::{AgentBridge, MockAgent};

/// The state letter `ps` gives `pid` (`Z` a zombie), or None once it is reaped: alike on Linux and macOS.
#[cfg(unix)]
pub(crate) fn process_state(pid: u32) -> Option<char> {
    let out = std::process::Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().chars().next()
}

/// Waits up to half a second for `pid` to be reaped.
#[cfg(unix)]
pub(crate) fn reaped(pid: u32) -> bool {
    let t = std::time::Instant::now();
    while process_state(pid).is_some() && t.elapsed() < Duration::from_millis(500) {
        std::thread::sleep(Duration::from_millis(5));
    }
    process_state(pid).is_none()
}

#[derive(Default)]
struct Seen {
    file: Option<PathBuf>,
    sources: Option<u128>,
    events: VecDeque<ViewEvent>,
    camera: Option<CameraPose>,
    preset: Option<VpViewPreset>,
    focus: Option<String>,
    solo: Option<Vec<String>>,
    slice: Option<SlicePlane>,
    real_look: Option<bool>,
    time: f64,
    pointer: Vec<Pointer>,
    framed: Vec<String>,
    framed_box: Vec<Vec<String>>,
    selection: Vec<Option<String>>,
    selected: Vec<Vec<String>>,
    part_colors: Vec<(String, [f32; 3])>,
    arrows: Vec<ink_viewport::Arrow>,
    cad_report: bool,
    cad_moves_camera: bool,
    cad_pending_move: bool,
    cad_asked: Vec<bool>,
    snapshot_steps: usize,
    taking: Option<usize>,
    taking_size: (u32, u32),
    size: Option<(u32, u32)>,
    begun: usize,
    cancelled: usize,
}

impl Seen {
    fn current_size(&self) -> (u32, u32) {
        self.size.unwrap_or((80, 40))
    }
}

fn fake_picture(camera: Option<CameraPose>, (w, h): (u32, u32)) -> Rgba {
    let blue = camera.map_or(0, |c| c.yaw.rem_euclid(256.0) as u8);
    Rgba { width: w, height: h, pixels: [200, 200, blue, 255].repeat((w * h) as usize) }
}

struct Fake(Rc<RefCell<Seen>>);

const POSE: CameraPose = CameraPose { target: [0.0; 3], yaw: 45.0, pitch: 30.0, distance: 500.0, fov: 30.0 };

impl ViewportBackend for Fake {
    fn load_file(&mut self, path: &Path) {
        let mut s = self.0.borrow_mut();
        s.arrows.clear();
        let e = if path.is_file() {
            s.file = Some(path.to_path_buf());
            s.camera = Some(POSE);
            s.slice = None;
            ViewEvent::Loaded(assembly::Assembly { file: path.to_path_buf(), name: "a".into(), sources: s.sources, studies: crate::forces::tests::written(path), ..test_robot() })
        } else {
            ViewEvent::Failed { message: format!("no file {}", path.display()), kept: false }
        };
        s.events.push_back(e);
    }
    fn file(&self) -> Option<PathBuf> {
        self.0.borrow().file.clone()
    }
    fn render_to(&mut self, _: &wgpu::TextureView, size: (u32, u32)) -> Result<bool, String> {
        self.0.borrow_mut().size = Some(size);
        Ok(false)
    }
    fn pointer(&mut self, p: Pointer) {
        self.0.borrow_mut().pointer.push(p);
    }
    fn zoom(&mut self, _: f32) {}
    fn home(&mut self) {}
    fn camera(&self) -> Option<CameraPose> {
        self.0.borrow().camera
    }
    fn fly_camera(&mut self, pose: CameraPose) {
        self.0.borrow_mut().camera = Some(pose);
    }
    fn frame_parts(&mut self, paths: &[String]) -> bool {
        self.0.borrow_mut().framed_box.push(paths.to_vec());
        self.0.borrow().file.is_some()
    }
    fn focus_part(&mut self, query: &str) -> bool {
        self.0.borrow_mut().framed.push(query.to_owned());
        self.0.borrow().file.is_some() && test_robot().parts.iter().any(|p| p.id.starts_with(query))
    }
    fn set_view_preset(&mut self, preset: VpViewPreset) {
        self.0.borrow_mut().preset = Some(preset);
    }
    fn pick(&mut self, x: f32, _: f32) -> Option<Pick> {
        (self.0.borrow().file.is_some() && x < 100.0).then(|| Pick { part_id: "root/arm/beam".into(), point: [1.0, 2.0, 3.0] })
    }
    fn set_time(&mut self, t: f64) {
        self.0.borrow_mut().time = t;
    }
    fn set_focus_subsystem(&mut self, subsystem: Option<&str>) {
        self.0.borrow_mut().focus = subsystem.map(Into::into);
    }
    fn set_selection(&mut self, part_ids: &[String]) {
        let mut m = self.0.borrow_mut();
        m.selection.push(part_ids.first().cloned());
        m.selected.push(part_ids.to_vec());
    }
    fn set_solo(&mut self, part_ids: Option<&[String]>) {
        self.0.borrow_mut().solo = part_ids.map(<[String]>::to_vec);
    }
    fn set_part_colors(&mut self, colors: &[(String, [f32; 3])]) {
        self.0.borrow_mut().part_colors = colors.to_vec();
    }
    fn set_arrows(&mut self, arrows: &[ink_viewport::Arrow]) {
        self.0.borrow_mut().arrows = arrows.to_vec();
    }
    fn set_slice_plane(&mut self, plane: Option<SlicePlane>) {
        let norm = plane.and_then(|p| {
            if !p.origin.iter().chain(&p.normal).all(|v| v.is_finite()) {
                return None;
            }
            let max_abs = p.normal.map(f64::abs).into_iter().fold(0.0, f64::max);
            if max_abs == 0.0 {
                return None;
            }
            let scaled = p.normal.map(|v| v / max_abs);
            let len = (scaled[0] * scaled[0] + scaled[1] * scaled[1] + scaled[2] * scaled[2]).sqrt();
            Some(SlicePlane { origin: p.origin, normal: scaled.map(|v| v / len) })
        });
        self.0.borrow_mut().slice = norm;
    }
    fn slice_plane(&self) -> Option<SlicePlane> {
        self.0.borrow().slice
    }
    fn set_real_look(&mut self, real: bool) {
        self.0.borrow_mut().real_look = Some(real);
    }
    fn real_look(&self) -> bool {
        self.0.borrow().real_look.unwrap_or(true)
    }
    fn size(&self) -> (u32, u32) {
        self.0.borrow().current_size()
    }
    fn snapshot(&mut self) -> Result<Rgba, String> {
        let s = self.0.borrow();
        if s.file.is_none() {
            return Err("no model is shown yet".into());
        }
        let (w, h) = s.current_size();
        Ok(Rgba { width: w, height: h, pixels: vec![200; (w * h * 4) as usize] })
    }
    fn start_snapshot(&mut self) -> Result<(), String> {
        let mut s = self.0.borrow_mut();
        if s.file.is_none() {
            return Err("no model is shown yet".into());
        }
        s.begun += 1;
        s.taking = Some(s.snapshot_steps);
        s.taking_size = s.current_size();
        Ok(())
    }
    fn poll_snapshot(&mut self) -> Option<Result<Captured, String>> {
        let mut s = self.0.borrow_mut();
        let left = s.taking.as_mut()?;
        if *left > 0 {
            *left -= 1;
            return None;
        }
        s.taking = None;
        Some(Ok(Captured { rgba: fake_picture(s.camera, s.taking_size), camera: s.camera }))
    }
    fn cancel_snapshot(&mut self) {
        let mut s = self.0.borrow_mut();
        if s.taking.take().is_some() {
            s.cancelled += 1;
        }
    }
    fn frame_pending(&self) -> bool {
        self.0.borrow().taking.is_some()
    }
    fn update(&mut self, _: f64) -> Vec<ViewEvent> {
        let mut s = self.0.borrow_mut();
        if std::mem::take(&mut s.cad_pending_move)
            && let Some(cam) = s.camera.as_mut()
        {
            cam.yaw += 5.0;
        }
        s.events.drain(..).collect()
    }
    fn wants_frame(&self) -> bool {
        false
    }
    fn notices(&self) -> Vec<String> {
        Vec::new()
    }
    fn cad_mouse(&mut self, focused: bool) -> bool {
        let mut s = self.0.borrow_mut();
        s.cad_asked.push(focused);
        let active = std::mem::take(&mut s.cad_report) && focused;
        let moves = std::mem::take(&mut s.cad_moves_camera);
        if active && moves {
            s.cad_pending_move = true;
        }
        active
    }
}

fn project(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ink-app-core-{name}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.ink"), "(body a (shape (box 1 1 1)))").unwrap();
    std::fs::write(dir.join("b.ink"), "(body b (shape (box 1 1 1)))").unwrap();
    std::fs::write(dir.join("notes.txt"), "").unwrap();
    dir
}

fn core(name: &str) -> (AppCore, Rc<RefCell<Seen>>) {
    let seen = Rc::new(RefCell::new(Seen::default()));
    let core = AppCore::new(Box::new(Fake(seen.clone())), project(name), Vec::new(), |_, _| Box::new(MockAgent::new(Duration::ZERO)) as Box<dyn AgentBridge>);
    (core, seen)
}

fn ask<T>(core: &mut AppCore, call: impl FnOnce(oneshot::Sender<T>) -> ViewerCall) -> T {
    let (tx, mut rx) = oneshot::channel();
    core.answer(call(tx));
    rx.try_recv().expect("answered at once")
}

fn open(core: &mut AppCore, file: &str) -> anyhow::Result<ink_agent::viewer_mcp::ViewerState> {
    let r = ask(core, |tx| ViewerCall::Open(OpenRequest { file: file.into(), target: None }, tx));
    core.tick(0.016);
    r
}

fn checking(c: &mut AppCore, seen: &RefCell<Seen>) {
    use ink_agent::checks::{CheckOutcome, CheckResult, CheckRun, CheckTarget, parse_ink_check_output};
    seen.borrow_mut().sources = Some(1);
    let job: crate::runs::Job<PathBuf, CheckRun> = std::sync::Arc::new(|model: PathBuf| -> crate::runs::Running<CheckRun> {
        Box::pin(async move {
            if model.ends_with("b.ink") {
                return Ok(parse_ink_check_output(r#"{"ok": true, "warnings": [], "sources": "00000000000000000000000000000001"}"#, "", true));
            }
            let r = |id: &str, status, part: Option<&str>| CheckResult {
                id: id.into(),
                name: id.into(),
                status,
                detail: String::new(),
                part: part.map(Into::into),
                target: CheckTarget::PathOrName,
            };
            let results = vec![
                r("mass:arm", CheckOutcome::Pass, Some("arm")),
                r("mass:intake", CheckOutcome::Fail, Some("intake")),
                r("warning:0", CheckOutcome::Warn, Some("root/arm/beam")),
            ];
            Ok(CheckRun { results, passed: 1, failed: 1, sources: Some(1), ..Default::default() })
        })
    });
    c.model_checks = crate::model_checks::ModelChecks::with_job("ink-check", Some(job));
}

fn tick_until(c: &mut AppCore, done: impl Fn(&AppCore) -> bool) {
    let t = std::time::Instant::now();
    while !done(c) && t.elapsed() < Duration::from_secs(10) {
        c.tick(0.016);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn model_checks(c: &AppCore) -> usize {
    c.state.checks.iter().filter(|x| x.source == crate::state::CheckSource::Model).count()
}

fn call<T>(c: &AppCore, make: impl FnOnce(oneshot::Sender<T>) -> ViewerCall) -> oneshot::Receiver<T> {
    let (tx, rx) = oneshot::channel();
    c.viewer.send_for_test(make(tx));
    rx
}

fn ticks_until(c: &mut AppCore, most: usize, mut done: impl FnMut(&mut AppCore) -> bool) -> usize {
    let mut ticks = 0;
    while !done(c) {
        c.tick(0.016);
        ticks += 1;
        assert!(ticks <= most, "not done in {most} ticks");
    }
    ticks
}

fn send_marks(c: &mut AppCore, text: &str) {
    if !c.markup.active {
        c.toggle_markup_mode();
    }
    c.markup_press(30.0, 20.0, (80, 40));
    c.markup_drag(50.0, 20.0, (80, 40));
    assert!(c.markup_release((80, 40)));
    c.send(text);
}

fn red_ink(png: &[u8]) -> bool {
    image::load_from_memory(png).unwrap().to_rgba8().pixels().any(|p| p[0] > 200 && p[1] < 110 && p[2] < 110)
}
