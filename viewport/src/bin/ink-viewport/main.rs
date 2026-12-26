use ink_viewport::ink_open::Sweep;
use ink_viewport::sim_bridge::FlowOverlayField;
use ink_viewport::{
    CameraPose, Colormap, Drag, Event, FrameSubmission, Gpu, Image, Input, InstanceMode, LookMode, ModelInfo, OpenOptions, Opening, SimOverlay, SlicePlane, SpaceMouse,
    StudioPreset, ViewPreset, Viewport,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

mod video;
use video::Shot;

const TRACKPAD_PX_A_NOTCH: f64 = 50.0;

const USAGE: &str = "usage: ink-viewport FILE.ink [--size WxH] [--scale S] [--no-vsync] [--fps N] [--plain] [--draft] [--draft-always] [--studio lightbox|dark|workshop]
       [--overlay FILE.inkv|FILE.json]... [--solve [STUDY_OR_FLOW]] [--field velocity|pressure] [--colormap viridis|inferno|coolwarm|turbo] [--save-overlay OUT.inkv]
       [--slice OX,OY,OZ:NX,NY,NZ] [--ghost] [--select PART]...
       [--snapshot OUT.png [--fit-seconds S] [--time S] [--focus PART] [--hide PART]... [--view iso|front|back|left|right|top|bottom] [--eye X,Y,Z] [--target X,Y,Z] [--fov DEG]]
       [--video OUT.mp4 [the aim of a --snapshot] [--to AIM]... [--orbit DEG] [--seconds S] [--sweep PARAM=FROM..TO] [--shot ...]... [--dissolve S] [--samples N] [--fps N] [--size WxH]]
       [--no-note]
  A picture says along its foot what it does not show or only guesses; --no-note leaves that off.
  A video with nothing else said goes once round the model while its motion plays. --to moves the camera on to a second aim, and a third; --shot begins another shot.
  A snapshot waits for the model's fits, --fit-seconds at most (600); what is left is drawn roughly, and named.
  --look-at is --target; mm, z up. Unset, the eye and target are where focus and view put them";

/// Where a snapshot is taken from, and when; a video's camera goes from one to the next.
#[derive(Debug, Default, PartialEq)]
struct Aim {
    time: Option<f64>,
    focus: Option<String>,
    view: Option<ViewPreset>,
    eye: Option<[f64; 3]>,
    target: Option<[f64; 3]>,
    fov: Option<f64>,
}

struct Opts {
    file: PathBuf,
    size: Option<(u32, u32)>,
    scale: f64,
    vsync: bool,
    fps: f64,
    look: LookMode,
    studio: StudioPreset,
    overlays: Vec<PathBuf>,
    solve: Option<Option<String>>,
    field: FlowOverlayField,
    colormap: Option<Colormap>,
    save_overlay: Option<PathBuf>,
    slice: Option<SlicePlane>,
    ghost: bool,
    select: Vec<String>,
    snapshot: Option<PathBuf>,
    fit_seconds: Option<f64>,
    video: Option<PathBuf>,
    /// A snapshot's is one shot of one aim.
    shots: Vec<Shot>,
    dissolve: Option<f64>,
    samples: Option<u32>,
    /// What a picture does not show, or only guesses, is said along its foot.
    note: bool,
}

impl Opts {
    fn window_size(&self) -> (u32, u32) {
        self.size.unwrap_or((1600, 1000))
    }
}

fn opts(args: impl IntoIterator<Item = String>) -> Result<Opts, String> {
    let mut o = Opts {
        file: PathBuf::new(),
        size: None,
        scale: 1.0,
        vsync: true,
        fps: 60.0,
        look: LookMode::Real,
        studio: StudioPreset::Lightbox,
        overlays: Vec::new(),
        solve: None,
        field: FlowOverlayField::Velocity,
        colormap: None,
        save_overlay: None,
        slice: None,
        ghost: false,
        select: Vec::new(),
        snapshot: None,
        fit_seconds: None,
        video: None,
        shots: vec![Shot { aims: vec![Aim::default()], ..Shot::default() }],
        dissolve: None,
        samples: None,
        note: true,
    };
    let mut begun = false;
    let mut args = args.into_iter().peekable();
    while let Some(a) = args.next() {
        let over_zero = |v: String| v.parse().ok().filter(|s: &f64| s.is_finite() && *s > 0.0);
        let shot = o.shots.last_mut().unwrap();
        let aim = shot.aims.last_mut().unwrap();
        let mut value = || args.next().ok_or(format!("{a} needs a value; {USAGE}"));
        match a.as_str() {
            "--size" => {
                let v = value()?;
                let size = v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).filter(|s: &(u32, u32)| s.0 > 0 && s.1 > 0);
                o.size = Some(size.ok_or("--size WxH")?);
            }
            "--scale" => o.scale = value()?.parse().ok().filter(|s| *s > 0.0 && *s <= 1.0).ok_or("--scale S, over 0 and at most 1")?,
            "--no-vsync" => o.vsync = false,
            "--plain" => o.look = LookMode::Plain,
            "--draft" => o.look = LookMode::DraftWhileMoving,
            "--draft-always" => o.look = LookMode::Draft,
            "--studio" => o.studio = studio_preset(&value()?)?,
            "--overlay" => o.overlays.push(value()?.into()),
            "--solve" => {
                let next_name = args.peek().filter(|v| !v.starts_with('-') && !v.ends_with(".ink")).cloned();
                if next_name.is_some() {
                    args.next();
                }
                o.solve = Some(next_name);
            }
            "--field" => {
                let v = value()?;
                o.field = FlowOverlayField::from_name(&v).ok_or_else(|| format!("--field velocity or pressure, not {v:?}"))?;
            }
            "--colormap" => {
                let v = value()?;
                o.colormap = Some(Colormap::from_name(&v).ok_or_else(|| format!("--colormap viridis, inferno, coolwarm or turbo, not {v:?}"))?);
            }
            "--save-overlay" => o.save_overlay = Some(value()?.into()),
            "--ghost" => o.ghost = true,
            "--no-note" => o.note = false,
            "--slice" => {
                let v = value()?;
                let (orig, norm) = v.split_once(':').ok_or_else(|| format!("--slice OX,OY,OZ:NX,NY,NZ, not {v:?}"))?;
                o.slice = Some(SlicePlane { origin: point("--slice origin", orig)?, normal: point("--slice normal", norm)? });
            }
            "--hide" => {
                let v = value()?;
                if v.is_empty() || v.starts_with('-') {
                    return Err(format!("--hide PART needs a part path, not {v:?}; {USAGE}"));
                }
                shot.hide.push(v);
            }
            "--select" => {
                let v = value()?;
                if v.is_empty() || v.starts_with('-') {
                    return Err(format!("--select PART needs a part path, not {v:?}; {USAGE}"));
                }
                o.select.push(v);
            }
            "--fps" => o.fps = over_zero(value()?).ok_or("--fps N, pictures a second: a window's while moving, a video's")?,
            "--snapshot" => o.snapshot = Some(value()?.into()),
            "--video" => o.video = Some(value()?.into()),
            "--shot" => {
                // The first says only that one begins.
                if std::mem::replace(&mut begun, true) || *shot != (Shot { aims: vec![Aim::default()], ..Shot::default() }) {
                    o.shots.push(Shot { aims: vec![Aim::default()], ..Shot::default() });
                }
            }
            "--to" => shot.aims.push(Aim::default()),
            "--seconds" => shot.seconds = Some(over_zero(value()?).ok_or("--seconds S, a shot's length, over 0")?),
            "--orbit" => shot.orbit = Some(value()?.parse().ok().filter(|d: &f64| d.is_finite()).ok_or("--orbit DEG, anticlockwise from above; 0 holds the camera still")?),
            "--sweep" => shot.sweep = Some(video::Values::parse(&value()?)?),
            "--dissolve" => {
                o.dissolve = Some(value()?.parse().ok().filter(|s: &f64| (0.0..=video::MOST_S).contains(s)).ok_or("--dissolve S, seconds between two shots; 0 cuts")?);
            }
            "--samples" => o.samples = Some(value()?.parse().ok().filter(|n| (1..=16).contains(n)).ok_or("--samples N, pictures summed for each of a video's, 1 to 16")?),
            "--fit-seconds" => o.fit_seconds = Some(over_zero(value()?).ok_or("--fit-seconds S, over 0")?),
            "--time" => aim.time = Some(value()?.parse().ok().filter(|t: &f64| t.is_finite()).ok_or("--time S, seconds")?),
            "--focus" => {
                let v = value()?;
                if v.is_empty() || v.starts_with('-') {
                    return Err(format!("--focus PART needs a part path, not {v:?}; {USAGE}"));
                }
                aim.focus = Some(v);
            }
            "--view" => aim.view = Some(view(&value()?)?),
            "--eye" => aim.eye = Some(point(&a, &value()?)?),
            "--target" | "--look-at" => aim.target = Some(point(&a, &value()?)?),
            "--fov" => {
                aim.fov = Some(value()?.parse().ok().filter(|f: &f64| (CameraPose::FOV_MIN..=CameraPose::FOV_MAX).contains(f)).ok_or(format!(
                    "--fov DEG, vertical, {} to {}",
                    CameraPose::FOV_MIN,
                    CameraPose::FOV_MAX
                ))?)
            }
            f if f.starts_with('-') => return Err(format!("unknown option {f:?}; {USAGE}")),
            _ if o.file.as_os_str().is_empty() => o.file = a.into(),
            _ => return Err(format!("{a:?}: one model at a time; {USAGE}")),
        }
    }
    if o.file.as_os_str().is_empty() {
        return Err(USAGE.into());
    }
    let one = |a: &Shot| a == &Shot { aims: vec![Aim::default()], ..Shot::default() };
    let filmed = o.shots.len() > 1
        || o.dissolve.is_some()
        || o.samples.is_some()
        || o.shots.iter().any(|s| s.aims.len() > 1 || s.seconds.is_some() || s.orbit.is_some() || s.sweep.is_some());
    match (&o.snapshot, &o.video) {
        (Some(_), Some(_)) => return Err(format!("--snapshot or --video, not both; {USAGE}")),
        (None, None) if !one(&o.shots[0]) || filmed || o.fit_seconds.is_some() => {
            return Err(format!("--time, --focus, --hide, --view, --eye, --target, --fov and --fit-seconds are a --snapshot's or a --video's; {USAGE}"));
        }
        (_, None) if filmed => return Err(format!("--shot, --to, --orbit, --seconds, --sweep, --dissolve and --samples are a --video's; {USAGE}")),
        _ => {}
    }
    Ok(o)
}

fn point(flag: &str, v: &str) -> Result<[f64; 3], String> {
    let n: Vec<f64> = v.split(',').map(|n| n.trim().parse().ok().filter(|n: &f64| n.is_finite())).collect::<Option<_>>().ok_or(format!("{flag} X,Y,Z in mm, not {v:?}"))?;
    n.try_into().map_err(|_| format!("{flag} X,Y,Z in mm, not {v:?}"))
}

fn view(v: &str) -> Result<ViewPreset, String> {
    ViewPreset::ALL.into_iter().find(|p| format!("{p:?}").eq_ignore_ascii_case(v)).ok_or(format!("--view iso, front, back, left, right, top or bottom, not {v:?}"))
}

fn studio_preset(v: &str) -> Result<StudioPreset, String> {
    StudioPreset::ALL.into_iter().find(|p| format!("{p:?}").eq_ignore_ascii_case(v)).ok_or(format!("--studio lightbox, dark or workshop, not {v:?}"))
}

fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Reject poses that overflow single-precision GPU coordinates or lose precision on replay.
fn validate_camera(cam: CameraPose) -> Result<CameraPose, String> {
    let eye = cam.eye();
    let eye32 = eye.map(|v| v as f32);
    let target32 = cam.target.map(|v| v as f32);
    if !eye32.into_iter().chain(target32).all(f32::is_finite) {
        return Err(format!("camera coordinates exceed single-precision range: eye {eye:?}, target {:?}", cam.target));
    }
    let fwd = cam.forward();
    let err = [eye32[0] as f64 - eye[0], eye32[1] as f64 - eye[1], eye32[2] as f64 - eye[2]];
    let axial = err[0] * fwd[0] + err[1] * fwd[1] + err[2] * fwd[2];
    let transverse = dist3(err, [fwd[0] * axial, fwd[1] * axial, fwd[2] * axial]);
    let fov_rad = cam.fov.to_radians();
    let frame_h = 2.0 * cam.distance * (0.5 * fov_rad).tan();
    if axial.abs() > 1e-2 * cam.distance || transverse > 1e-2 * frame_h {
        return Err(format!("camera eye {eye:?} loses too much precision in single precision at distance {} and fov {}", cam.distance, cam.fov));
    }
    let Some(rt) = CameraPose::look_at(eye, cam.target, cam.fov) else {
        return Err(format!("camera eye {eye:?} and target {:?} cannot be distinguished", cam.target));
    };
    if (rt.distance - cam.distance).abs() > 1e-4 * cam.distance || dist3(fwd, rt.forward()) > 1e-3 * fov_rad {
        return Err(format!("camera eye {eye:?} and target {:?} lose too much precision to replay at fov {}", cam.target, cam.fov));
    }
    Ok(cam)
}

/// Unset, the eye and target stay where `now` has them: a target alone slides the view, an eye alone turns it.
fn aim(now: CameraPose, to: &Aim) -> Result<CameraPose, String> {
    let fov = to.fov.unwrap_or(now.fov);
    let cam = match (to.eye, to.target) {
        (None, None) => CameraPose { fov, ..now },
        (None, Some(target)) => CameraPose { target, fov, ..now },
        (eye, target) => {
            let (eye, target) = (eye.unwrap_or(now.eye()), target.unwrap_or(now.target));
            CameraPose::look_at(eye, target, fov).ok_or(format!("the eye {eye:?} is on the target {target:?}"))?
        }
    };
    validate_camera(cam)
}

fn replay_flags(cam: CameraPose, time: Option<f64>) -> String {
    let time_flag = time.map_or(String::new(), |t| format!(" --time {t}"));
    if validate_camera(cam).is_ok() {
        let e = cam.eye();
        format!("; --eye {},{},{} --target {},{},{} --fov {}{time_flag}", e[0], e[1], e[2], cam.target[0], cam.target[1], cam.target[2], cam.fov)
    } else if !time_flag.is_empty() {
        format!(";{time_flag}")
    } else {
        String::new()
    }
}

fn instance() -> wgpu::Instance {
    wgpu::Instance::new(ink_viewport::instance_descriptor())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("ink-viewport: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let o = opts(std::env::args().skip(1))?;
    std::fs::metadata(&o.file).map_err(|e| format!("{}: {e}", o.file.display()))?;
    if let Some(out) = &o.video {
        return video::video(&o, out);
    }
    if let Some(out) = &o.snapshot {
        return snapshot(&o, out);
    }
    let model = Opening::begin(&o.file, OpenOptions::default());
    let event_loop = EventLoop::<Wake>::with_user_event().build().map_err(|e| format!("no window system: {e}"))?;
    let proxy = event_loop.create_proxy();
    let wake = proxy.clone();
    let cap = SpaceMouse::spawn(move || {
        let _ = proxy.send_event(Wake);
    });
    let real = if o.look == LookMode::Plain { LookMode::Real } else { o.look };
    let mut app = App { o, wake, model: Some(model), w: None, failed: None, shift: false, focused: true, hidden: false, cap, real };
    let ran = event_loop.run_app(&mut app).map_err(|e| e.to_string());
    let ended = ran.and(app.failed.take().map_or(Ok(()), Err));
    if let Err(e) = &ended {
        eprintln!("ink-viewport: {e}");
    }
    if let Some(w) = &app.w {
        w.window.set_visible(false);
        w.vp.gpu().finish_saves(Duration::from_millis(200));
    }
    leave(ended.is_err());
    drop(app);
    std::process::exit(i32::from(ended.is_err()))
}

/// Ends the program where it stands, its window with it. Letting go of the viewer first waits for a shader the driver is
/// at, 16 s of one it is new to, for a device nobody will draw with again. Fits are kept as they are made, and a file
/// half written is as none: each is put in its place whole.
fn leave(failed: bool) {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn _exit(code: std::ffi::c_int) -> !;
        }
        // SAFETY: it only ends the process. (Not `exit`, whose handlers take the driver apart around its running threads.)
        unsafe { _exit(i32::from(failed)) }
    }
    #[cfg(not(unix))]
    let _ = failed;
}

/// The model opened to be drawn at rest, every body fitted, as the flags dress it.
struct Still<'a> {
    o: &'a Opts,
    vp: Viewport,
    overlays: Vec<SimOverlay>,
    /// What is open.
    sweep: Option<Sweep>,
    info: ModelInfo,
    /// The camera it opens with.
    home: Option<CameraPose>,
}

impl<'a> Still<'a> {
    fn new(o: &'a Opts, size: (u32, u32)) -> Result<Self, String> {
        let mut vp = Self::viewport(o, Arc::new(Gpu::new(&instance(), None)?), size);
        let info = Self::load(o, &mut vp, None)?;
        for body in &info.unfit {
            eprintln!("ink-viewport: drawn roughly: {body}");
        }
        for warning in vp.take_warnings() {
            eprintln!("ink-viewport: {warning}");
        }
        let mut overlays = Vec::new();
        if let Some(study) = &o.solve {
            let solved = ink_viewport::sim_bridge::solve_overlays_for_file(&o.file, study.as_deref(), o.field, o.colormap)?;
            if let Some(save_path) = &o.save_overlay
                && let Some(active) = solved.iter().find(|ov| ov.visible).or_else(|| solved.first())
            {
                let bytes = ink_viewport::overlay::encode_inkv(active)?;
                std::fs::write(save_path, bytes).map_err(|e| format!("{}: {e}", save_path.display()))?;
            }
            overlays.extend(solved);
        }
        for path in &o.overlays {
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            overlays.push(ink_viewport::overlay::decode_overlay(&bytes)?);
        }
        let home = vp.camera();
        let mut still = Still { o, vp, overlays, sweep: None, info, home };
        still.dress()?;
        Ok(still)
    }

    fn viewport(o: &Opts, gpu: Arc<Gpu>, size: (u32, u32)) -> Viewport {
        let mut vp = Viewport::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, size, o.scale);
        vp.set_studio(o.studio);
        vp.input(Input::Look(o.look));
        vp
    }

    /// The model opened once more beside this one, swept otherwise.
    fn beside(&self, sweep: Option<Sweep>) -> Result<Self, String> {
        let mut vp = Self::viewport(self.o, self.vp.gpu().clone(), self.vp.size());
        let info = Self::load(self.o, &mut vp, sweep.clone())?;
        let home = vp.camera();
        let mut still = Still { o: self.o, vp, overlays: self.overlays.clone(), sweep, info, home };
        still.dress()?;
        Ok(still)
    }

    fn load(o: &Opts, vp: &mut Viewport, sweep: Option<Sweep>) -> Result<ModelInfo, String> {
        let mut options = OpenOptions { fit_in_background: false, sweep, ..Default::default() };
        options.fit_seconds = o.fit_seconds.unwrap_or(options.fit_seconds);
        vp.load_ink_with(&o.file, options).map_err(|e| e.to_string())
    }

    /// The model with `sweep` as its timeline (none: its motion), as it opens: nothing in focus, its camera home.
    fn open(&mut self, sweep: Option<Sweep>) -> Result<(), String> {
        // (Strands are followed from the rest they had last: opened again, a film has them as they are from its start.)
        if self.sweep != sweep || self.vp.has_strands() {
            self.info = Self::load(self.o, &mut self.vp, sweep.clone())?;
            (self.sweep, self.home) = (sweep, self.vp.camera());
        }
        if let Some(home) = self.home {
            self.vp.set_camera(home);
        }
        self.dress()
    }

    fn dress(&mut self) -> Result<(), String> {
        let (o, vp) = (self.o, &mut self.vp);
        vp.reset_visibility();
        vp.set_slice_plane(o.slice);
        if !self.overlays.is_empty() {
            vp.set_sim_overlays(self.overlays.clone());
        }
        if !o.select.is_empty() {
            let selected = self.parts_of("--select", &o.select)?;
            self.vp.set_selected_instances(&selected);
        }
        Ok(())
    }

    /// Every part but those `hide` names, or are under one it does.
    fn show_all_but(&mut self, hide: &[String]) -> Result<(), String> {
        let mut modes = vec![if self.o.ghost { InstanceMode::Ghost } else { InstanceMode::Solid }; self.info.parts.len()];
        for i in self.parts_of("--hide", hide)? {
            modes[i as usize] = InstanceMode::Hidden;
        }
        self.vp.set_instance_modes(&modes);
        Ok(())
    }

    fn parts_of(&self, flag: &str, paths: &[String]) -> Result<Vec<u32>, String> {
        let parts = &self.info.parts;
        let of = |q: &String| parts.iter().filter(|p| ink_viewport::path_matches(&p.path, q)).map(|p| p.instance).collect::<Vec<_>>();
        if let Some(none) = paths.iter().find(|q| of(q).is_empty()) {
            return Err(format!("{flag} {none:?}: no matching parts (e.g. {:?})", parts.iter().take(6).map(|p| p.path.as_str()).collect::<Vec<_>>()));
        }
        Ok(paths.iter().flat_map(of).collect())
    }
}

/// Drive the quarter-second glide to completion even when a preset matches the current pose.
fn land(vp: &mut Viewport) {
    for _ in 0..8 {
        vp.tick(0.1);
    }
}

/// The camera put where `aim` says, at the moment shown.
fn aim_at(vp: &mut Viewport, a: &Aim) -> Result<CameraPose, String> {
    if let Some(part) = &a.focus
        && !vp.focus_part(part)
    {
        return Err(format!("--focus {part:?}: no drawn part is or is under it"));
    }
    if let Some(p) = a.view {
        vp.set_view_preset(p);
    }
    if a.focus.is_some() || a.view.is_some() {
        land(vp);
    }
    let mut cam = vp.camera().ok_or("nothing shown to aim at")?;
    if a.eye.is_some() || a.target.is_some() || a.fov.is_some() {
        cam = aim(cam, a)?;
        vp.set_camera(cam);
    }
    Ok(cam)
}

/// `lines` along the foot of the picture: what it does not show, or only guesses.
fn say(img: &mut Image, lines: &[String]) {
    let (strip, rows) = ink::render::said_below(img.width as usize, lines);
    let row = 3 * img.width as usize;
    let rows = rows.min(img.height as usize);
    let foot = img.rgba.len() - rows * 4 * img.width as usize;
    for (to, from) in img.rgba[foot..].chunks_exact_mut(4).zip(strip[..rows * row].chunks_exact(3)) {
        to[..3].copy_from_slice(from);
        to[3] = 255;
    }
}

fn write_png(out: &Path, img: &Image) -> Result<(), String> {
    let file = std::fs::File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width, img.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&img.rgba)).map_err(|e| format!("{}: {e}", out.display()))
}

fn snapshot(o: &Opts, out: &Path) -> Result<(), String> {
    let mut still = Still::new(o, o.window_size())?;
    still.show_all_but(&o.shots[0].hide)?;
    let Still { mut vp, info, .. } = still;
    let a = &o.shots[0].aims[0];
    if let Some(t) = a.time {
        vp.set_time(t);
    }
    let cam = aim_at(&mut vp, a)?;
    let (mut img, f) = vp.snapshot(64)?;
    if o.note {
        say(&mut img, &info.said);
    }
    write_png(out, &img)?;
    let m = vp.memory();
    let flags = replay_flags(cam, (a.time.is_some() || vp.time_span().is_some()).then(|| vp.time()));
    println!(
        "{}: {} bodies ({} fitted, {} boxes of {} mm), {} boxes of {:.3} mm, opened in {:.2} s, on the GPU in {:.2} s; {}; GPU memory held {:.1} MB of {}{}",
        info.name,
        info.bodies,
        info.fitted_bodies,
        info.fitted_boxes,
        info.fit_mm,
        info.boxes - info.fitted_boxes,
        info.box_mm,
        info.open_s,
        info.gpu_s,
        f.map_or("no picture".into(), |f| format!("{}x{} {:?} sample {} in {:.1} ms{}", f.width, f.height, f.look, f.sample, f.ms, if f.complete { "" } else { " incomplete" })),
        m.held as f64 / 1e6,
        m.budget.map_or("an unknown budget".into(), |b| format!("{:.0} MB allowed", b as f64 / 1e6)),
        flags,
    );
    Ok(())
}

struct Wake;

struct Win {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    vp: Viewport,
    /// The surface is not yet as `config` has it, and is set up again from then on, before a picture is asked of it.
    unset: Option<Instant>,
    /// It had no picture to draw into, as one of a window that is covered, or on a display asleep, has not: not asked again before.
    unseen: Option<Instant>,
    ticked: Instant,
    titled: Instant,
    /// Read, or read again, and not drawn since.
    fresh: bool,
}

impl Win {
    fn configure(&mut self) {
        let was = self.unset.take();
        if let Err(why) = self.vp.gpu().configure(&self.surface, &self.config) {
            if was.is_none() {
                eprintln!("ink-viewport: the window was not set up, and is tried again: {}", why.trim());
            }
            self.unset = Some(Instant::now() + Duration::from_millis(250));
        }
    }
}

struct App {
    o: Opts,
    wake: EventLoopProxy<Wake>,
    /// Being read since the program began, till a viewport takes it.
    model: Option<Opening>,
    w: Option<Win>,
    failed: Option<String>,
    shift: bool,
    focused: bool,
    /// The window is covered or minimized (`WindowEvent::Occluded`): nothing it draws is seen, so it
    /// asks for no frame (an animated streamline's among them) until it is shown again.
    hidden: bool,
    cap: SpaceMouse,
    real: LookMode,
}

impl App {
    fn open(&mut self, el: &ActiveEventLoop) -> Result<Win, String> {
        let attrs = Window::default_attributes().with_title("ink: loading").with_inner_size(winit::dpi::PhysicalSize::<u32>::from(self.o.window_size()));
        let window = Arc::new(el.create_window(attrs).map_err(|e| format!("no window: {e}"))?);
        let instance = instance();
        let surface = instance.create_surface(window.clone()).map_err(|e| format!("no surface to draw on: {e}"))?;
        let gpu = Arc::new(Gpu::new(&instance, Some(&surface))?);
        let adapter = gpu.adapter.as_ref().ok_or("no adapter")?;
        let size = window.inner_size();
        let caps = surface.get_capabilities(adapter);
        let format = *caps.formats.iter().find(|f| f.is_srgb()).or(caps.formats.first()).ok_or("the surface offers no format")?;
        let mut config = surface.get_default_config(adapter, size.width.max(1), size.height.max(1)).ok_or("this GPU cannot draw to the window")?;
        config.format = format;
        config.present_mode = if self.o.vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
        gpu.configure(&surface, &config)?;
        let model = self.model.take().ok_or("a second window")?;
        let mut vp = Viewport::opening(gpu, format, (config.width, config.height), self.o.scale, model);
        let wake = self.wake.clone();
        vp.set_wake(move || {
            let _ = wake.send_event(Wake);
        });
        vp.set_studio(self.o.studio);
        vp.set_target_fps(self.o.fps);
        vp.set_overlay(true);
        vp.input(Input::Dpi(window.scale_factor()));
        vp.input(Input::Look(self.o.look));
        Ok(Win { window, surface, config, vp, unset: None, unseen: None, ticked: Instant::now(), titled: Instant::now(), fresh: false })
    }

    fn redraw(&mut self, el: &ActiveEventLoop) {
        let Some(w) = &mut self.w else { return };
        for i in self.cap.inputs(self.focused) {
            w.vp.input(i);
        }
        let now = Instant::now();
        w.vp.tick((now - w.ticked).as_secs_f64());
        w.ticked = now;
        if w.unset.is_some_and(|at| at <= now) {
            w.configure();
        }
        if w.unset.is_some() || w.unseen.is_some_and(|at| at > now) || w.vp.frame_pending() || !w.vp.wants_frame() {
            return;
        }
        let texture = match w.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                w.unseen = Some(Instant::now() + Duration::from_millis(100));
                return;
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                w.configure();
                return if w.unset.is_none() {
                    w.window.request_redraw()
                };
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                self.failed = Some("the window's surface would not give a picture to draw into".into());
                return el.exit();
            }
        };
        let view = texture.texture.create_view(&Default::default());
        match w.vp.submit_frame(&view) {
            Ok(FrameSubmission::Submitted | FrameSubmission::Ready(_)) => (),
            Ok(FrameSubmission::Pending) => return,
            Err(e) => {
                self.failed = Some(e);
                return el.exit();
            }
        }
        w.window.pre_present_notify();
        w.vp.gpu().queue.present(texture);
        if std::mem::take(&mut w.fresh) && std::env::var_os("INK_OPEN_TIMING").is_some() {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            eprintln!("ink-viewport: its first picture given to the window at {:.3}", now.as_secs_f64());
        }
        if w.titled.elapsed().as_secs_f64() > 0.25 {
            w.window.set_title(&w.vp.status());
            w.titled = Instant::now();
        }
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.w.is_none() {
            match self.open(el) {
                Ok(w) => self.w = Some(w),
                Err(e) => {
                    self.failed = Some(e);
                    el.exit();
                }
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: Wake) {
        if let Some(w) = &self.w {
            w.window.request_redraw();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(w) = &mut self.w else { return };
        let dpi = w.window.scale_factor();
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Focused(f) => {
                self.focused = f;
                self.cap.set_focused(f);
            }
            WindowEvent::RedrawRequested => self.redraw(el),
            WindowEvent::Occluded(hidden) => {
                self.hidden = hidden;
                if !hidden {
                    w.unseen = None;
                    w.window.request_redraw();
                }
            }
            WindowEvent::Resized(s) => {
                (w.config.width, w.config.height) = (s.width.max(1), s.height.max(1));
                w.configure();
                w.vp.input(Input::Resize { width: w.config.width, height: w.config.height });
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => w.vp.input(Input::Dpi(scale_factor)),
            WindowEvent::ModifiersChanged(m) => self.shift = m.state().shift_key(),
            WindowEvent::CursorMoved { position, .. } => w.vp.input(Input::Cursor { x: position.x, y: position.y }),
            WindowEvent::MouseInput { state: ElementState::Pressed, button, .. } => match button {
                MouseButton::Left => w.vp.input(Input::Press(if self.shift { Drag::Pan } else { Drag::Orbit })),
                MouseButton::Middle | MouseButton::Right => w.vp.input(Input::Press(Drag::Pan)),
                _ => {}
            },
            WindowEvent::MouseInput { state: ElementState::Released, button, .. } => {
                if button != MouseButton::Left {
                    w.vp.input(Input::CancelClick);
                }
                w.vp.input(Input::Release);
                w.window.set_title(&w.vp.status());
            }
            WindowEvent::MouseWheel { delta, .. } => w.vp.input(Input::Wheel(match delta {
                MouseScrollDelta::LineDelta(_, y) => y as f64,
                MouseScrollDelta::PixelDelta(p) => p.y / (TRACKPAD_PX_A_NOTCH * dpi),
            })),
            WindowEvent::PinchGesture { delta, .. } => w.vp.input(Input::Pinch(delta)),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => match event.logical_key.as_ref() {
                Key::Named(NamedKey::Escape) if w.vp.selected().is_some() => w.vp.input(Input::Unselect),
                Key::Named(NamedKey::Escape) | Key::Character("q" | "Q") => el.exit(),
                Key::Character("f" | "F") => w.vp.input(Input::Fit),
                Key::Character("h" | "H") => w.vp.input(Input::Home),
                Key::Character("l" | "L") => w.vp.input(Input::Look(if w.vp.look() == LookMode::Plain { self.real } else { LookMode::Plain })),
                Key::Character("m" | "M") => {
                    self.real = match self.real {
                        LookMode::Real => LookMode::DraftWhileMoving,
                        LookMode::DraftWhileMoving => LookMode::Draft,
                        _ => LookMode::Real,
                    };
                    w.vp.input(Input::Look(self.real));
                }
                Key::Named(NamedKey::Space) => w.vp.input(Input::Play(None)),
                Key::Character("g" | "G") => w.vp.input(Input::March(None)),
                _ => {}
            },
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let Some(w) = &mut self.w else { return };
        if let Err(e) = w.vp.poll_frame() {
            self.failed = Some(e);
            return el.exit();
        }
        let event = w.vp.poll_watch();
        w.fresh |= matches!(event, Some(Event::Loaded(_) | Event::Reloaded(_)));
        match event {
            // (The window says why, and the model is shown once it opens: its files are watched.)
            Some(Event::LoadFailed(e)) => {
                eprintln!("ink-viewport: {e}");
                // (With no GPU there is no window to say it in.)
                if w.vp.gpu().loss().is_some() {
                    self.failed = Some(e.to_string());
                    return el.exit();
                }
                w.window.set_title(&w.vp.status());
            }
            Some(Event::Reloading) if w.vp.model().is_none() => w.window.set_title(&w.vp.status()),
            Some(Event::ReloadFailed(e)) => eprintln!("ink-viewport: saved, and will not open (the last model that did is shown): {e}"),
            Some(Event::Reloaded(i) | Event::Refined(i) | Event::Loaded(i)) => eprintln!(
                "ink-viewport: {}: {} bodies ({} fitted, {} taken as they were), {} boxes, opened in {:.2} s, {} shaders made",
                i.name, i.bodies, i.fitted_bodies, i.reused_bodies, i.boxes, i.open_s, i.shaders_made
            ),
            _ => {}
        }
        for warning in w.vp.take_warnings() {
            eprintln!("ink-viewport: {warning}");
        }
        let pending = w.vp.frame_pending();
        let now = Instant::now();
        let at = [w.unset, w.unseen].into_iter().flatten().filter(|at| *at > now).max();
        if !pending && !self.hidden && at.is_none() && (w.unset.is_some() || w.vp.wants_frame()) {
            w.window.request_redraw();
        } else if !pending {
            w.ticked = now;
        }
        let wake = [w.vp.next_wake(), at.filter(|_| !self.hidden), pending.then(|| now + Duration::from_millis(1))].into_iter().flatten().min();
        el.set_control_flow(match wake {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Opts, String> {
        opts(line.split_whitespace().map(String::from))
    }

    fn aim_of(o: &Opts) -> &Aim {
        &o.shots[0].aims[0]
    }

    fn near(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|k| (a[k] - b[k]).abs() < 1e-9)
    }

    #[test]
    fn snapshot_aim_flags_parse() {
        let o = parse("m.ink --snapshot out.png --size 640x480 --time 1.5 --focus root/arm --view TOP --eye -10,0,25.5 --look-at 0,0,1 --fov 20").unwrap();
        assert_eq!((o.file.to_str(), o.snapshot.as_deref().and_then(|p| p.to_str()), o.size), (Some("m.ink"), Some("out.png"), Some((640, 480))));
        let want =
            Aim { time: Some(1.5), focus: Some("root/arm".into()), view: Some(ViewPreset::Top), eye: Some([-10.0, 0.0, 25.5]), target: Some([0.0, 0.0, 1.0]), fov: Some(20.0) };
        assert_eq!(aim_of(&o), &want);
        assert_eq!(aim_of(&parse("m.ink --snapshot o.png --target 1,2,3").unwrap()).target, Some([1.0, 2.0, 3.0]));
        assert!(opts(["m.ink", "--snapshot", "o.png", "--focus", ""].into_iter().map(String::from)).is_err());
        assert_eq!(aim_of(&parse("m.ink").unwrap()), &Aim::default());
        for p in ViewPreset::ALL {
            assert_eq!(view(&format!("{p:?}").to_lowercase()), Ok(p));
        }
        assert_eq!(parse("m.ink").unwrap().studio, StudioPreset::Lightbox);
        assert_eq!(parse("m.ink --studio dark").unwrap().studio, StudioPreset::Dark);
        assert_eq!(parse("m.ink --studio workshop").unwrap().studio, StudioPreset::Workshop);
        assert!(parse("m.ink --studio neon").is_err());
    }

    #[test]
    fn a_picture_says_along_its_foot_what_it_does_not_show() {
        let mut img = Image { width: 200, height: 100, rgba: vec![128; 200 * 100 * 4] };
        say(&mut img, &["Not shown: b5".into()]);
        let foot = &img.rgba[200 * 85 * 4..];
        assert!(img.rgba.len() == 200 * 100 * 4 && img.rgba[..200 * 85 * 4].iter().all(|&c| c == 128) && foot.chunks(4).any(|p| p[0] > 200) && foot.iter().all(|&c| c != 128));
        assert!(!parse("m.ink --snapshot o.png --no-note").unwrap().note && parse("m.ink --snapshot o.png").unwrap().note);
    }

    #[test]
    fn a_video_is_shots_of_aims() {
        let o = parse("m.ink --video o.mp4 --hide root/door --view front --to --focus root/arm --time 2 --shot --orbit 90 --sweep a=0..5..0 --seconds 3").unwrap();
        assert_eq!(o.shots.len(), 2);
        assert_eq!((o.shots[0].aims[0].view, o.shots[0].aims[1].time, o.shots[0].aims.len()), (Some(ViewPreset::Front), Some(2.0), 2));
        assert_eq!((o.shots[1].aims.len(), o.shots[1].orbit, o.shots[1].seconds), (1, Some(90.0), Some(3.0)));
        assert_eq!((&o.shots[0].hide[..], o.shots[1].hide.len()), (&["root/door".to_string()][..], 0), "of its own shot");
        assert_eq!(parse("m.ink --video o.mp4 --shot --view top --shot").unwrap().shots.len(), 2, "the first --shot only says that one begins");
        for bad in [
            "--orbit 90",
            "--snapshot o.png --to",
            "--snapshot o.png --video o.mp4",
            "--video o.mp4 --samples 17",
            "--video o.mp4 --sweep a=1",
            "--video o.mp4 --sweep a=2..2",
            "--video o.mp4 --seconds 0",
        ] {
            assert!(parse(&format!("m.ink {bad}")).is_err(), "{bad}");
        }
    }

    #[test]
    fn bad_snapshot_aim_flags_are_refused() {
        for bad in [
            "m.ink --eye 1,2,3",
            "m.ink --time 2",
            "m.ink --snapshot o.png --eye 1,2",
            "m.ink --snapshot o.png --eye 1,2,3,4",
            "m.ink --snapshot o.png --eye 1,x,3",
            "m.ink --snapshot o.png --target 1,inf,3",
            "m.ink --snapshot o.png --target NaN,0,0",
            "m.ink --snapshot o.png --fov 0",
            "m.ink --snapshot o.png --fov 0.0005",
            "m.ink --snapshot o.png --fov 179.5",
            "m.ink --snapshot o.png --fov 180",
            "m.ink --snapshot o.png --focus --plain",
            "m.ink --snapshot o.png --view sideways",
            "m.ink --snapshot o.png --time nan",
            "m.ink --snapshot o.png --eye",
            "--snapshot o.png --eye 1,2,3",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn aim_keeps_what_is_not_asked_for() {
        let now = CameraPose { target: [1.0, 2.0, 3.0], yaw: -55.0, pitch: 30.0, distance: 80.0, fov: 30.0 };
        assert_eq!(aim(now, &Aim::default()), Ok(now));
        assert_eq!(aim(now, &Aim { fov: Some(10.0), ..Aim::default() }), Ok(CameraPose { fov: 10.0, ..now }));
        let slid = aim(now, &Aim { target: Some([0.0; 3]), ..Aim::default() }).unwrap();
        assert_eq!(slid, CameraPose { target: [0.0; 3], ..now }, "a target alone slides: same angles and distance");
        let turned = aim(now, &Aim { eye: Some([1.0, -38.0, 3.0]), ..Aim::default() }).unwrap();
        assert!(near(turned.target, now.target) && near(turned.eye(), [1.0, -38.0, 3.0]), "an eye alone looks at the same target: {turned:?}");
        assert_eq!((turned.yaw, turned.pitch, turned.distance), (-90.0, 0.0, 40.0));
        let both = aim(now, &Aim { eye: Some([0.0, 0.0, 50.0]), target: Some([0.0; 3]), fov: Some(15.0), ..Aim::default() }).unwrap();
        assert_eq!((both.yaw, both.pitch, both.distance, both.fov), (-90.0, 89.5, 50.0, 15.0), "top-down: the front's yaw, the steepest pitch");
        let under = aim(now, &Aim { eye: Some([0.0, 0.0, -50.0]), target: Some([0.0; 3]), ..Aim::default() }).unwrap();
        assert_eq!((under.yaw, under.pitch), (-90.0, -89.5), "bottom-up");
        assert!(aim(now, &Aim { eye: Some(now.target), ..Aim::default() }).is_err(), "an eye on the target looks nowhere");
        assert!(aim(now, &Aim { target: Some([1e40, 0.0, 0.0]), ..Aim::default() }).is_err(), "coordinates past f32::MAX are refused");
        assert!(aim(now, &Aim { target: Some([1e20, 0.0, 0.0]), ..Aim::default() }).is_err(), "targets where distance rounds away are refused");
        assert!(
            aim(now, &Aim { eye: Some([10_000_000_080.0, 0.0, 0.0]), target: Some([10_000_000_000.0, 0.0, 0.0]), ..Aim::default() }).is_err(),
            "eye and target that collapse in f32 are refused"
        );
        assert!(
            aim(now, &Aim { eye: Some([100_000_002.0, -1000.0, 0.0]), target: Some([100_000_000.0, 0.0, 0.0]), fov: Some(CameraPose::FOV_MIN), ..Aim::default() }).is_err(),
            "transverse f32 eye rounding beyond narrow FOV frame is refused"
        );
        let far = CameraPose { target: [10_000_000_000.0, 0.0, 0.0], yaw: 0.0, pitch: 0.0, distance: 80.0, fov: 30.0 };
        assert_eq!(replay_flags(far, None), "", "unreplayable default poses omit camera flags");
        assert_eq!(replay_flags(far, Some(1.5)), "; --time 1.5");
        // Choose target.y and distance so eye.y rounds to exact f32 2^53 (zero transverse f32 error), isolating the angular replay check.
        let narrow_replay = CameraPose { target: [0.0, 2_f64.powi(53) + 20.0, 0.0], yaw: -90.0, pitch: 88.8, distance: 965.0, fov: CameraPose::FOV_MIN };
        let err = validate_camera(narrow_replay).unwrap_err();
        assert!(err.contains("replay"), "expected replay precision error, got: {err}");
        assert_eq!(replay_flags(narrow_replay, None), "", "image-space angle drift beyond FOV omits camera flags");
        assert!(replay_flags(now, Some(0.5)).contains("--eye ") && replay_flags(now, Some(0.5)).ends_with("--time 0.5"));
    }
}
