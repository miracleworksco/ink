//! `--video`: a model's motion filmed, shot by shot, each frame a snapshot. All of it is worked out, and what
//! will write it tried, before the first frame is drawn.
use crate::{Aim, Opts, Still, aim_at, say, validate_camera, write_png};
use ink_viewport::ink_open::Sweep;
use ink_viewport::{CameraPose, Image, LookMode};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Instant;

pub const SIZE: (u32, u32) = (1920, 1080);
/// The seconds of a shot among others, and the least of a film of one: its motion is played over until then.
const SHOT_S: f64 = 6.0;
const FILM_S: f64 = 12.0;
/// A film of one shot goes once round the model; one of several, this far, in degrees.
const ORBIT: f64 = 40.0;
const DISSOLVE_S: f64 = 0.5;
/// The most of the picture's width or height that what is framed takes.
const FILL: f64 = 0.86;
/// The longest shot, in seconds, and the most frames a second: past them is a slip.
pub const MOST_S: f64 = 3600.0;
const MOST_FPS: f64 = 240.0;

/// Seconds, degrees; what is not said is worked out from the model and the rest of the film.
#[derive(Debug, Default, PartialEq)]
pub struct Shot {
    /// The camera goes through each, taking as long between any two.
    pub aims: Vec<Aim>,
    pub seconds: Option<f64>,
    pub orbit: Option<f64>,
    pub sweep: Option<Values>,
    /// Parts left out of it.
    pub hide: Vec<String>,
}

/// A param, and the values it goes through.
#[derive(Clone, Debug, PartialEq)]
pub struct Values(String, Vec<f64>);

impl Values {
    pub fn parse(v: &str) -> Result<Values, String> {
        let said = v.split_once('=').and_then(|(name, values)| {
            let values: Vec<f64> = values.split("..").map(|x| x.trim().parse().ok().filter(|x: &f64| x.is_finite())).collect::<Option<_>>()?;
            (!name.is_empty() && values.windows(2).any(|w| w[0] != w[1])).then(|| Values(name.into(), values))
        });
        said.ok_or(format!("--sweep PARAM=FROM..TO, or through more values (PARAM=0..35..0), not {v:?}"))
    }

    fn sweep(&self, t: f64) -> Sweep {
        let (lo, hi) = self.1.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        Sweep { name: self.0.clone(), lo, hi, t }
    }

    /// The swept timeline's moment where the shot is `x` of its way.
    fn moment(&self, x: f64) -> f64 {
        let s = self.sweep(0.0);
        let [v] = through(&self.1.iter().map(|&v| [v]).collect::<Vec<_>>(), x);
        ((v - s.lo) / (s.hi - s.lo)).clamp(0.0, 1.0)
    }
}

/// How far along its way a shot is at `u` of its time: slow at its ends but never stopped, so a cut or a dissolve lands on a camera that moves.
fn ease(u: f64) -> f64 {
    0.3 * u + 0.7 * u * u * (3.0 - 2.0 * u)
}

/// `ease`'s inverse.
fn when(x: f64) -> f64 {
    if x <= 0.0 || x >= 1.0 {
        return x.clamp(0.0, 1.0);
    }
    let (mut a, mut b) = (0.0, 1.0);
    for _ in 0..60 {
        let m = 0.5 * (a + b);
        if ease(m) < x { a = m } else { b = m }
    }
    0.5 * (a + b)
}

/// The smooth path through `keys`, evenly spaced over `x` in 0 to 1, that goes past none of them.
fn through<const N: usize>(keys: &[[f64; N]], x: f64) -> [f64; N] {
    let last = keys.len() - 1;
    if last == 0 {
        return keys[0];
    }
    let i = ((x * last as f64) as usize).min(last - 1);
    let f = x * last as f64 - i as f64;
    std::array::from_fn(|n| {
        let step = |k: usize| keys[k + 1][n] - keys[k][n];
        let slope = |k: usize| match k {
            0 => step(0),
            k if k == last => step(last - 1),
            k if step(k - 1) * step(k) <= 0.0 => 0.0,
            k => 2.0 * step(k - 1) * step(k) / (step(k - 1) + step(k)),
        };
        let (a, b, ma, mb) = (keys[i][n], keys[i + 1][n], slope(i), slope(i + 1));
        a + f * (ma + f * (3.0 * (b - a) - 2.0 * ma - mb + f * (2.0 * (a - b) + ma + mb)))
    })
}

/// The camera at `x` of its way through `poses`, turned `orbit` degrees about its target by the end.
fn camera(poses: &[CameraPose], orbit: f64, x: f64) -> CameraPose {
    let mut yaw = poses[0].yaw;
    let keys: Vec<[f64; 7]> = poses
        .iter()
        .map(|p| {
            yaw += (p.yaw - yaw + 180.0).rem_euclid(360.0) - 180.0;
            [p.target[0], p.target[1], p.target[2], yaw, p.pitch, p.distance, p.fov]
        })
        .collect();
    let [tx, ty, tz, yaw, pitch, distance, fov] = through(&keys, x);
    CameraPose { target: [tx, ty, tz], yaw: yaw + orbit * x, pitch, distance, fov }
}

/// The motion's moment `s` seconds into a shot, at its own speed but between the moments `given` (seconds, moment). It starts over past an end.
fn moment(given: &[(f64, f64)], s: f64, (t0, t1): (f64, f64)) -> f64 {
    let k = given.partition_point(|g| g.0 <= s);
    let t = match (k.checked_sub(1).map(|k| given[k]), given.get(k)) {
        (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (s - a.0) / (b.0 - a.0),
        (Some(a), None) => a.1 + s - a.0,
        (None, Some(b)) => b.1 + s - b.0,
        (None, None) => t0,
    };
    if (t0..=t1).contains(&t) || t1 <= t0 { t } else { t0 + (t - t0).rem_euclid(t1 - t0) }
}

/// What a camera must be back from its target by to have all of some points inside one side of its picture: `reach - out . target`.
struct Side {
    out: [f64; 3],
    reach: f64,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The right, left, top and bottom of `seen`'s picture, `aspect` wide, that hold `points`.
fn sides(seen: CameraPose, aspect: f64, points: &[[f64; 3]]) -> [Side; 4] {
    let ahead = seen.forward();
    let flat = ahead[0].hypot(ahead[1]);
    let (right, half) = ([ahead[1] / flat, -ahead[0] / flat, 0.0], (0.5 * seen.fov).to_radians().tan() * FILL);
    let up = [-ahead[0] * ahead[2] / flat, -ahead[1] * ahead[2] / flat, flat];
    [(right, half * aspect), (right, -half * aspect), (up, half), (up, -half)].map(|(across, half)| {
        let out: [f64; 3] = std::array::from_fn(|k| across[k] / half - ahead[k]);
        Side { out, reach: points.iter().map(|&p| dot(out, p)).fold(f64::NEG_INFINITY, f64::max) }
    })
}

/// `pose` as near as has what is between `lo` and `hi` inside all the `sides`: looking at the middle of it, at the height that has it midway up the picture.
fn framed(pose: CameraPose, sides: &[[Side; 4]], (lo, hi): ([f64; 3], [f64; 3])) -> CameraPose {
    let at = |h: f64| [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), h];
    let from = |h: f64, which: std::ops::Range<usize>| sides.iter().flat_map(|s| &s[which.clone()]).map(|s| s.reach - dot(s.out, at(h))).fold(0.0, f64::max);
    // (By the top and bottom alone, `from` only falls, then rises; by all four it is flat where the width decides.)
    let (mut low, mut high) = (lo[2], hi[2]);
    for _ in 0..40 {
        let (a, b) = (low + (high - low) / 3.0, high - (high - low) / 3.0);
        if from(a, 2..4) <= from(b, 2..4) { high = b } else { low = a }
    }
    let h = 0.5 * (low + high);
    match from(h, 0..4) {
        distance if distance > 0.0 && distance.is_finite() => CameraPose { target: at(h), distance, ..pose },
        _ => pose,
    }
}

/// What is drawn of a shot: the model as swept, and each frame's camera and moment.
struct Planned {
    sweep: Option<Sweep>,
    hide: Vec<String>,
    frames: Vec<(CameraPose, f64)>,
    /// How large the model comes to be over them.
    reach: Option<([f32; 3], [f32; 3])>,
}

/// The whole of a film of one shot: its motion, over and over until it is long enough.
fn whole(span: Option<(f64, f64)>) -> f64 {
    match span.map(|(a, b)| b - a).filter(|s| *s > 0.0) {
        Some(s) => s * (FILM_S / s).ceil().max(1.0),
        None => FILM_S,
    }
}

fn plan(still: &mut Still, shots: &[Shot], fps: f64, dissolve: usize) -> Result<Vec<Planned>, String> {
    let span = still.vp.time_span();
    let mut out: Vec<Planned> = Vec::new();
    let mut began = 0;
    for (i, shot) in shots.iter().enumerate() {
        let here = |e: String| if shots.len() > 1 { format!("shot {}: {e}", i + 1) } else { e };
        let times: Vec<Option<f64>> = shot.aims.iter().map(|a| a.time).collect();
        for t in times.iter().flatten() {
            match span {
                Some((a, b)) if (a..=b).contains(t) => {}
                Some((a, b)) => return Err(here(format!("--time {t}: the motion runs from {a} to {b} s"))),
                None => return Err(here(format!("--time {t}: the model has no motion"))),
            }
        }
        let taken = times[0].zip(times[times.len() - 1]).map(|(a, b)| (b - a).abs()).filter(|s| *s > 0.0 && shot.sweep.is_none());
        let seconds = shot.seconds.or(taken).unwrap_or_else(|| if shots.len() > 1 { SHOT_S } else { whole(span) });
        if seconds > MOST_S {
            return Err(here(format!("{seconds} s: a shot is {MOST_S} s at most (--seconds)")));
        }
        let n = (seconds * fps).round() as usize;
        let dissolved = dissolve * (usize::from(i > 0) + usize::from(i + 1 < shots.len()));
        if n < 2 || n <= dissolved {
            return Err(here(format!("{seconds} s at {fps} fps is {n} frames, {}", if n < 2 { "too few to move".into() } else { format!("and its dissolves take {dissolved}") })));
        }
        let orbit = shot.orbit.unwrap_or(match (shot.aims.len(), shots.len()) {
            (1, 1) => 360.0,
            (1, _) => ORBIT,
            _ => 0.0,
        });
        // Whole turns go evenly and end a frame short of where they began, so the film can play in a loop.
        let round = shot.aims.len() == 1 && orbit != 0.0 && orbit % 360.0 == 0.0;
        let length = if round { n } else { n - 1 } as f64 / fps;
        let at = |s: f64| if round { s / length } else { ease(s / length) };
        let last = (times.len() - 1).max(1) as f64;
        let keyed: Vec<f64> = (0..times.len()).map(|k| when(k as f64 / last) * length).collect();
        // What says no moment plays on where the film's own clock is, so a dissolve is between two views of one moment.
        let mut given: Vec<(f64, f64)> = keyed.iter().zip(&times).filter_map(|(s, t)| Some((*s, (*t)?))).collect();
        if let (true, Some(span)) = (given.is_empty(), span) {
            given.push((0.0, span.0 + began as f64 / fps));
        }
        let sweep = match &shot.sweep {
            Some(v) => {
                let mut held = times.iter().flatten();
                let t = held.next().copied().unwrap_or(span.map_or(0.0, |s| s.0));
                if held.any(|u| *u != t) {
                    return Err(here("the motion stands still while a param is swept: one --time".into()));
                }
                Some(v.sweep(t))
            }
            None => None,
        };
        let time = |s: f64| match &shot.sweep {
            Some(v) => v.moment(at(s)),
            None => moment(&given, s, span.unwrap_or_default()),
        };
        still.open(sweep.clone()).map_err(here)?;
        still.show_all_but(&shot.hide).map_err(here)?;
        let (w, h) = still.vp.size();
        let (mut poses, mut whole, mut placed) = (Vec::new(), Vec::new(), false);
        for (aim, s) in shot.aims.iter().zip(&keyed) {
            still.vp.set_time(time(*s));
            poses.push(aim_at(&mut still.vp, aim).map_err(here)?);
            placed = aim.eye.is_some() || aim.target.is_some() || (placed && aim.view.is_none() && aim.focus.is_none());
            whole.push(!placed && still.vp.focus().is_none());
        }
        // An aim at the whole model is as near as has all of it in each frame drawn on the way to it and from it.
        if whole.contains(&true) || still.vp.has_strands() {
            let mut held: Vec<_> = poses.iter().map(|_| (Vec::new(), ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]))).collect();
            let mut was = (f64::NAN, Vec::new());
            for s in (0..n).map(|k| k as f64 / fps) {
                if was.0 != time(s) {
                    was = (time(s), still.vp.corners_at(time(s)));
                }
                let (x, seen) = (at(s), camera(&poses, orbit, at(s)));
                for (_, (sides_of, (lo, hi))) in held.iter_mut().enumerate().filter(|(k, _)| whole[*k] && (x * last - *k as f64).abs() <= 1.0) {
                    sides_of.push(sides(seen, f64::from(w) / f64::from(h), &was.1));
                    for p in &was.1 {
                        (*lo, *hi) = (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k])));
                    }
                }
            }
            for (pose, (sides, ends)) in poses.iter_mut().zip(held) {
                *pose = framed(*pose, &sides, ends);
            }
        }
        let frames = (0..n).map(|k| k as f64 / fps).map(|s| Ok((validate_camera(camera(&poses, orbit, at(s)))?, time(s)))).collect::<Result<Vec<_>, String>>().map_err(here)?;
        eprintln!("ink-viewport: shot {}: {:.1} s from {:.1} s, {} frames", i + 1, n as f64 / fps, began as f64 / fps, n);
        began += n - dissolve;
        out.push(Planned { sweep, hide: shot.hide.clone(), frames, reach: still.vp.reach().filter(|_| still.vp.has_strands()) });
    }
    Ok(out)
}

/// `b` over `a`, `k` of `of` parts of the way.
fn dissolved(a: &Image, b: Image, k: usize, of: usize) -> Image {
    let (k, of) = (k as u32, of as u32);
    let rgba = a.rgba.iter().zip(&b.rgba).map(|(&a, &b)| ((u32::from(a) * (of - k) + u32::from(b) * k + of / 2) / of) as u8).collect();
    Image { rgba, ..b }
}

pub fn video(o: &Opts, out: &Path) -> Result<(), String> {
    let (size, fps) = (o.size.unwrap_or(SIZE), o.fps);
    let film = Film::at(out, size, fps)?;
    let mut still = Still::new(o, size)?;
    let dissolve = if o.shots.len() > 1 { (o.dissolve.unwrap_or(DISSOLVE_S) * fps).round() as usize } else { 0 };
    let plan = plan(&mut still, &o.shots, fps, dissolve)?;
    let total = plan.iter().map(|p| p.frames.len()).sum::<usize>() - dissolve * (plan.len() - 1);
    eprintln!("ink-viewport: {}: {}x{}, {total} frames, {:.1} s", film.path().display(), size.0, size.1, total as f64 / fps);
    let samples = o.samples.unwrap_or(16);
    let writer = Writer::start(film, size, fps)?;
    let began = Instant::now();
    let drawn = draw(still, &plan, (samples, fps), dissolve, total, &writer.to);
    let path = writer.close(drawn.is_ok())?;
    let Drawing { pictures, rough, .. } = drawn?;
    if rough > 0 {
        eprintln!("ink-viewport: {rough} of {pictures} pictures were too slow to draw for {samples} samples, or left pixels unfinished");
    }
    let s = began.elapsed().as_secs_f64();
    println!(
        "{}: {total} frames, {:.1} s at {fps} fps, {}x{}; {pictures} pictures of {samples} samples in {s:.1} s, {:.3} s each",
        path.display(),
        total as f64 / fps,
        size.0,
        size.1,
        s / pictures as f64
    );
    Ok(())
}

/// Draws frames, and says how many pictures that took, and how many of them were short of what was asked.
struct Drawing {
    samples: u32,
    fps: f64,
    pictures: usize,
    rough: usize,
}

impl Drawing {
    /// `was`: the last of its shot, given again where nothing has moved.
    fn frame(&mut self, still: &mut Still, hide: &[String], frame: (CameraPose, f64), was: &mut Option<((CameraPose, f64), Image)>) -> Result<Image, String> {
        if let Some((_, img)) = was.as_ref().filter(|w| w.0 == frame) {
            return Ok(img.clone());
        }
        still.show_all_but(hide)?;
        still.vp.next_picture(was.is_none(), self.fps);
        still.vp.set_camera(frame.0);
        still.vp.set_time(frame.1);
        let (mut img, f) = still.vp.snapshot(self.samples)?;
        if still.o.note {
            say(&mut img, &still.info.said);
        }
        let f = f.ok_or("nothing was drawn")?;
        if f.moving || f.share < 1.0 {
            return Err(format!("a frame was drawn at {}x{}, as a moving view is", f.width, f.height));
        }
        self.pictures += 1;
        self.rough += usize::from(!f.complete || (still.vp.look() != LookMode::Plain && f.sample < self.samples));
        Ok(was.insert((frame, img)).1.clone())
    }
}

/// Each frame in turn. Where one shot dissolves into the next both are drawn, so only the two at hand are held.
fn draw(mut still: Still, plan: &[Planned], (samples, fps): (u32, f64), dissolve: usize, total: usize, to: &mpsc::SyncSender<Image>) -> Result<Drawing, String> {
    let began = Instant::now();
    let (mut drawing, mut sent) = (Drawing { samples, fps, pictures: 0, rough: 0 }, 0);
    for (i, shot) in plan.iter().enumerate() {
        let last = &plan[i.saturating_sub(1)];
        let ends = &last.frames;
        let ends = if i > 0 { &ends[ends.len() - dissolve..] } else { &[] };
        // The model as the last shot has it, where this one sweeps it otherwise.
        let mut before = None;
        if ends.is_empty() || still.sweep == shot.sweep {
            still.open(shot.sweep.clone())?;
        } else {
            let next = still.beside(shot.sweep.clone())?;
            before = Some(std::mem::replace(&mut still, next));
        }
        if let Some(reach) = shot.reach {
            still.vp.reach_to(reach);
        }
        let (mut under, mut over) = (None, None);
        let shown = shot.frames.len() - if i + 1 < plan.len() { dissolve } else { 0 };
        for (k, &frame) in shot.frames[..shown].iter().enumerate() {
            let img = match ends.get(k) {
                Some(&end) => {
                    let a = drawing.frame(before.as_mut().unwrap_or(&mut still), &last.hide, end, &mut under)?;
                    dissolved(&a, drawing.frame(&mut still, &shot.hide, frame, &mut over)?, k + 1, dissolve + 1)
                }
                None => {
                    (before, under) = (None, None);
                    drawing.frame(&mut still, &shot.hide, frame, &mut over)?
                }
            };
            to.send(img).map_err(|_| "the video was not taken")?;
            sent += 1;
            if sent % (total / 10).max(1) == 0 && sent < total {
                let s = began.elapsed().as_secs_f64();
                eprintln!("ink-viewport: {sent} of {total} frames, {:.0} s left", s / sent as f64 * (total - sent) as f64);
            }
        }
    }
    Ok(drawing)
}

/// What the frames are made into.
enum Film {
    Mp4(PathBuf, Part),
    /// A picture a frame.
    Folder(PathBuf),
}

fn encoder(input: &[&str]) -> Command {
    let mut c = Command::new("ffmpeg");
    // Said to be sRGB, as the pictures are, in bt709's colours. A chart so tagged came back as its PNG from Chromium (which
    // takes a bt709 curve alike) and from macOS's AVFoundation (which shows greys 11 of 255 too bright where told bt709).
    let colours = "scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd+full_chroma_int,format=yuv420p,\
                   setparams=range=tv:color_primaries=bt709:color_trc=iec61966-2-1:colorspace=bt709";
    c.args(["-hide_banner", "-loglevel", "error", "-y"]).args(input).args(["-an", "-vf", colours, "-c:v", "libx264", "-preset", "slow", "-crf", "16"]);
    c.args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "iec61966-2-1", "-color_range", "tv", "-movflags", "+faststart"]);
    c
}

impl Film {
    fn at(out: &Path, (w, h): (u32, u32), fps: f64) -> Result<Film, String> {
        if fps > MOST_FPS {
            return Err(format!("--fps {fps}: a video is {MOST_FPS} at most"));
        }
        if out.extension().is_none() {
            return Film::folder(out.into());
        }
        if !out.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
            return Err(format!("{}: --video makes an .mp4, or a folder of pictures where the name ends in no extension", out.display()));
        }
        if w % 2 + h % 2 > 0 {
            return Err(format!("--size {w}x{h}: an .mp4 is even both ways"));
        }
        if out.is_dir() {
            return Err(format!("{}: there is a folder of that name", out.display()));
        }
        // Tried for a frame of this size, so that what ffmpeg cannot do is known now.
        let source = format!("color=size={w}x{h}:rate={fps}");
        let tried = encoder(&["-f", "lavfi", "-i", &source]).args(["-frames:v", "1", "-f", "null", "-"]).stdin(Stdio::null()).output();
        let why = match tried {
            Ok(o) if o.status.success() => {
                return Ok(Film::Mp4(out.into(), Part::beside(out)?));
            }
            Ok(o) => format!("ffmpeg will not make an .mp4 here ({})", String::from_utf8_lossy(&o.stderr).trim()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "ffmpeg, which makes the .mp4, is not installed".into(),
            Err(e) => format!("ffmpeg, which makes the .mp4, did not start: {e}"),
        };
        let folder = out.with_extension("");
        eprintln!("ink-viewport: {why}: the frames go to the folder {} as pictures", folder.display());
        Film::folder(folder)
    }

    fn folder(dir: PathBuf) -> Result<Film, String> {
        let said = |e| format!("{}: {e}", dir.display());
        std::fs::create_dir_all(&dir).map_err(said)?;
        if std::fs::read_dir(&dir).map_err(said)?.next().is_some() {
            return Err(format!("{}: there are files in it, which frames could be mixed up with", dir.display()));
        }
        Ok(Film::Folder(dir))
    }

    fn path(&self) -> &Path {
        let (Film::Mp4(p, _) | Film::Folder(p)) = self;
        p
    }
}

/// Where an .mp4 is written until it is whole: a file of its own, made here and gone with this.
struct Part(PathBuf);

impl Part {
    fn beside(out: &Path) -> Result<Part, String> {
        let part = out.with_extension(format!("{}.part.mp4", std::process::id()));
        std::fs::File::create_new(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        Ok(Part(part))
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        // (Not there once it is the video.)
        _ = std::fs::remove_file(&self.0);
    }
}

/// Writes frames on a thread of its own, so the next is drawn meanwhile.
struct Writer {
    to: mpsc::SyncSender<Image>,
    thread: std::thread::JoinHandle<Result<(), String>>,
    film: Film,
}

impl Writer {
    fn start(film: Film, (w, h): (u32, u32), fps: f64) -> Result<Writer, String> {
        let (to, frames) = mpsc::sync_channel::<Image>(4);
        let thread = match &film {
            Film::Mp4(_, part) => {
                let (size, rate) = (format!("{w}x{h}"), fps.to_string());
                let mut c = encoder(&["-f", "rawvideo", "-pix_fmt", "rgba", "-s", &size, "-r", &rate, "-i", "-"]);
                let mut child = c.arg(&part.0).stdin(Stdio::piped()).spawn().map_err(|e| format!("ffmpeg: {e}"))?;
                std::thread::spawn(move || encode(&mut child, frames))
            }
            Film::Folder(dir) => {
                let dir = dir.clone();
                std::thread::spawn(move || frames.iter().enumerate().try_for_each(|(k, img)| write_png(&dir.join(format!("{k:05}.png")), &img)))
            }
        };
        Ok(Writer { to, thread, film })
    }

    /// Where the film is, once all of it is written. Not `whole`, an .mp4 is thrown away.
    fn close(self, whole: bool) -> Result<PathBuf, String> {
        drop(self.to);
        let written = self.thread.join().unwrap_or(Err("writing the video panicked (see above)".into()));
        written?;
        if let Film::Mp4(out, part) = &self.film
            && whole
        {
            std::fs::rename(&part.0, out).map_err(|e| format!("{}: {e}", out.display()))?;
        }
        Ok(self.film.path().into())
    }
}

fn encode(child: &mut Child, frames: mpsc::Receiver<Image>) -> Result<(), String> {
    let mut pipe = child.stdin.take().ok_or("ffmpeg takes no input")?;
    let sent = frames.iter().try_for_each(|img| pipe.write_all(&img.rgba));
    drop(pipe);
    let status = child.wait().map_err(|e| format!("ffmpeg: {e}"))?;
    if !status.success() {
        return Err(format!("ffmpeg stopped ({status}); what it said is above"));
    }
    sent.map_err(|e| format!("ffmpeg: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shot_comes_to_each_aim_at_its_moment_and_ends_on_the_last() {
        let [a, b, c] = [-170.0, 170.0, 100.0].map(|yaw| CameraPose { target: [yaw, 0.0, 0.0], yaw, pitch: 10.0, distance: 50.0, fov: 30.0 });
        for (x, at, yaw) in [(0.0, a, -170.0), (0.5, b, -190.0), (1.0, c, -260.0)] {
            assert_eq!(camera(&[a, b, c], 0.0, x), CameraPose { yaw, ..at }, "the short way round");
        }
        let yaws: Vec<f64> = (0..=100).map(|k| camera(&[a, b, c], 0.0, k as f64 / 100.0).yaw).collect();
        assert!(yaws.windows(2).all(|w| w[1] < w[0]), "never past an aim and back: {yaws:?}");
        assert!((ease(when(0.5)) - 0.5).abs() < 1e-12 && when(1.0) == 1.0);

        let (given, span) = ([(1.0, 4.0), (3.0, 5.0)], (0.0, 6.0));
        assert_eq!(
            [0.0, 1.0, 2.0, 3.0, 4.0, 4.5].map(|s| moment(&given, s, span)),
            [3.0, 4.0, 4.5, 5.0, 6.0, 0.5],
            "its own speed but between the two, and over again past the end"
        );
        // A cube seen square on fills the picture's height by its near face.
        let front = CameraPose { target: [9.0; 3], yaw: -90.0, pitch: 0.0, distance: 1.0, fov: 90.0 };
        let cube: Vec<_> = (0..8).map(|c| std::array::from_fn(|k| f64::from(c >> k & 1) * 2.0)).collect();
        let near = framed(front, &[sides(front, 1.5, &cube)], ([0.0; 3], [2.0; 3]));
        let narrow = framed(front, &[sides(front, 0.5, &cube)], ([0.0; 3], [2.0; 3]));
        assert!((narrow.target[2] - 1.0).abs() < 1e-6 && narrow.distance > near.distance, "midway up where the width decides: {narrow:?}");
        assert!((near.target[2] - 1.0).abs() < 1e-6 && near.target[..2] == [1.0; 2] && (near.distance - (1.0 + 1.0 / FILL)).abs() < 1e-6, "{near:?}");

        assert_eq!(whole(Some((0.0, 5.0))), 15.0, "whole times through");
        assert_eq!([0.0, 0.5, 1.0].map(|x| Values::parse("lift=5..25..15").unwrap().moment(x)), [0.0, 1.0, 0.5]);
    }
}
