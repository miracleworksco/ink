use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ink_agent::solve::{Reactions, Solved, Stage, force_text, run_ink_solve_importing, setup_refused};
use ink_agent::viewer_mcp::{ForceArrowInfo, ForceKind, ForceOverlay, ForceStatus};
use ink_viewport::viewer::arrows::NEAR;
use ink_viewport::viewer::nav::{Lens, Pose};
use ink_viewport::{Arrow, CameraPose};

use crate::backend::Rgba;
use crate::markup::blend_over;
use crate::runs::{self, Runs};

// 19 min observed on first solve of rc-car-v1/rear-structure-fea.ink; later runs hit cache.
pub const TIMEOUT: Duration = Duration::from_secs(30 * 60);

const LONGEST: f64 = 0.25;
const SHORTEST: f64 = 1.0 / 3.0;

pub const APPLIED_RGBA: [u8; 4] = [255, 172, 28, 255];
pub const REACTION_RGBA: [u8; 4] = [64, 206, 118, 255];

pub fn rgba_of(kind: ForceKind) -> [u8; 4] {
    match kind {
        ForceKind::Applied => APPLIED_RGBA,
        ForceKind::Reaction => REACTION_RGBA,
    }
}

pub fn label(a: &ForceArrowInfo) -> String {
    format!("{} · {}", a.name, force_text(a.magnitude_n))
}

fn drawable(a: &ForceArrowInfo) -> bool {
    a.magnitude_n > 0.0 && a.magnitude_n.is_finite() && a.at_mm.iter().chain(&a.force_n).all(|v| v.is_finite())
}

pub fn lengths(arrows: &[ForceArrowInfo], bounds: Option<([f32; 3], [f32; 3])>) -> Vec<f64> {
    let largest = arrows.iter().filter(|a| drawable(a)).map(|a| a.magnitude_n).fold(0.0, f64::max);
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    let boxed = bounds.into_iter().flat_map(|(l, h)| [l.map(f64::from), h.map(f64::from)]);
    for p in boxed.chain(arrows.iter().filter(|a| drawable(a)).map(|a| a.at_mm)) {
        for k in 0..3 {
            if p[k].is_finite() {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    let diag = (0..3).map(|k| (hi[k] - lo[k]).max(0.0).powi(2)).sum::<f64>().sqrt();
    let size = if diag.is_finite() && diag > 1e-6 { diag } else { 100.0 };
    let longest = LONGEST * size;
    arrows.iter().map(|a| if largest > 0.0 && a.magnitude_n.is_finite() { longest * (a.magnitude_n / largest).max(SHORTEST) } else { longest }).collect()
}

pub fn arrows_3d(arrows: &[ForceArrowInfo], bounds: Option<([f32; 3], [f32; 3])>) -> Vec<Arrow> {
    arrows
        .iter()
        .zip(lengths(arrows, bounds))
        .filter(|(a, _)| drawable(a))
        .map(|(a, len)| {
            let vector = a.force_n.map(|v| v / a.magnitude_n * len);
            let c = rgba_of(a.kind);
            let tip = a.at_mm;
            Arrow { origin: std::array::from_fn(|k| tip[k] - vector[k]), vector, color: [c[0], c[1], c[2]].map(|v| f32::from(v) / 255.0) }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenArrow {
    pub kind: ForceKind,
    pub label: String,
    pub tip: [f32; 2],
    pub tail: [f32; 2],
    pub head_on: bool,
    pub back: [f32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct ForceView {
    pub arrows: Vec<ForceArrowInfo>,
    pub camera: CameraPose,
    pub bounds: Option<([f32; 3], [f32; 3])>,
}

pub fn eye_and_lens(c: &CameraPose, size: (f64, f64)) -> (Pose, Lens) {
    let pose = Pose { eye: c.eye(), yaw: c.yaw, pitch: c.pitch };
    let scale = (0.5 * c.fov.clamp(1e-3, 179.0)).to_radians().tan();
    (pose, Lens { w: size.0, h: size.1, scale })
}

impl ForceView {
    pub fn project(&self, size: (f32, f32)) -> Vec<ScreenArrow> {
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        let c = &self.camera;
        let finite = c.target.iter().chain([&c.yaw, &c.pitch, &c.distance, &c.fov]).all(|v| v.is_finite());
        if !(w >= 1.0 && h >= 1.0 && finite && c.distance > 0.0) {
            return Vec::new();
        }
        let (pose, lens) = eye_and_lens(c, (w, h));
        let near = f64::from(NEAR);
        let mut out = Vec::new();
        for (a, len) in self.arrows.iter().zip(lengths(&self.arrows, self.bounds)) {
            if !drawable(a) {
                continue;
            }
            let mut tip = a.at_mm;
            let mut tail: [f64; 3] = std::array::from_fn(|k| tip[k] - a.force_n[k] / a.magnitude_n * len);
            let (tz, lz) = (pose.project(&lens, tip).2, pose.project(&lens, tail).2);
            if !(tz > near || lz > near) {
                continue;
            }
            let cut = |from: [f64; 3], fz: f64, to: [f64; 3], toz: f64| -> [f64; 3] {
                let s = (fz - near) / (fz - toz);
                std::array::from_fn(|k| from[k] + (to[k] - from[k]) * s)
            };
            if lz <= near {
                tail = cut(tip, tz, tail, lz);
            } else if tz <= near {
                tip = cut(tail, lz, tip, tz);
            }
            let (tx, ty, _) = pose.project(&lens, tip);
            let (lx, ly, _) = pose.project(&lens, tail);
            let (dx, dy) = (lx - tx, ly - ty);
            let screen = dx.hypot(dy);
            let f = |x: f64, y: f64| [x as f32, y as f32];
            let (tip_px, tail_px) = (f(tx, ty), f(lx, ly));
            if !tip_px.iter().chain(&tail_px).all(|v| v.is_finite()) {
                continue;
            }
            // Keep both projected endpoints for <3 px clipped shafts so on_picture sees straddling edges.
            let head_on = !screen.is_finite() || screen < 3.0;
            let back = if head_on { [0.0, -1.0] } else { f(dx / screen, dy / screen) };
            out.push(ScreenArrow { kind: a.kind, label: label(a), tip: tip_px, tail: tail_px, head_on, back });
        }
        out
    }
}

fn label_centre(a: &ScreenArrow, w: f32, h: f32, gap: f32) -> [f32; 2] {
    let [bx, by] = a.back;
    let reach = gap + 0.5 * w * bx.abs() + 0.5 * h * by.abs();
    let from = if a.head_on { [0.5 * (a.tip[0] + a.tail[0]), 0.5 * (a.tip[1] + a.tail[1]) - 6.0] } else { a.tail };
    [from[0] + bx * reach, from[1] + by * reach]
}

pub fn on_picture(a: &ScreenArrow, size: (f32, f32)) -> bool {
    let (w, h) = size;
    let inside = |p: [f32; 2]| (0.0..=w).contains(&p[0]) && (0.0..=h).contains(&p[1]);
    if inside(a.tip) || inside(a.tail) {
        return true;
    }
    let (dx, dy) = (a.tail[0] - a.tip[0], a.tail[1] - a.tip[1]);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-dx, a.tip[0]), (dx, w - a.tip[0]), (-dy, a.tip[1]), (dy, h - a.tip[1])] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
        }
    }
    t0 <= t1
}

pub fn place_labels(arrows: &[ScreenArrow], sizes: &[(f32, f32)], gap: f32, size: (f32, f32), margin: f32) -> Vec<Option<[f32; 2]>> {
    let (pw, ph) = size;
    let mut placed: Vec<[f32; 4]> = Vec::new();
    let mut out = Vec::with_capacity(arrows.len());
    for (a, &(w, h)) in arrows.iter().zip(sizes) {
        if !on_picture(a, size) {
            out.push(None);
            continue;
        }
        let clamp = |c: [f32; 2]| -> [f32; 2] {
            let fit = |v: f32, half: f32, side: f32| if side - 2.0 * margin < 2.0 * half { 0.5 * side } else { v.clamp(margin + half, side - margin - half) };
            [fit(c[0], 0.5 * w, pw), fit(c[1], 0.5 * h, ph)]
        };
        let rect = |c: [f32; 2]| [c[0] - 0.5 * w, c[1] - 0.5 * h, c[0] + 0.5 * w, c[1] + 0.5 * h];
        let clear = |r: [f32; 4]| placed.iter().all(|p| r[2] <= p[0] || p[2] <= r[0] || r[3] <= p[1] || p[3] <= r[1]);
        let first = clamp(label_centre(a, w, h, gap));
        let step = h + 2.0;
        let tries = 2 * placed.len() + 1;
        let at = (0..=tries)
            .map(|k| {
                let n = k.div_ceil(2) as f32;
                let dy = if k % 2 == 1 { n * step } else { -n * step };
                clamp([first[0], first[1] + dy])
            })
            .find(|&c| clear(rect(c)))
            .unwrap_or(first);
        placed.push(rect(at));
        out.push(Some(at));
    }
    out
}

pub fn composite_labels(img: &mut Rgba, arrows: &[ScreenArrow], src_size: (u32, u32)) {
    let (w, h) = (img.width as usize, img.height as usize);
    if arrows.is_empty() || w == 0 || h == 0 || src_size.0 == 0 || src_size.1 == 0 || img.pixels.len() != w * h * 4 {
        return;
    }
    let (sx, sy) = (img.width as f32 / src_size.0 as f32, img.height as f32 / src_size.1 as f32);
    let scale = if img.height >= 700 { 2 } else { 1 };
    let pad = 3 * scale;
    let texts: Vec<String> = arrows.iter().map(|a| a.label.to_uppercase()).collect();
    let boxes: Vec<(f32, f32)> = texts
        .iter()
        .map(|t| {
            let (tw, th) = text_size(t, scale);
            ((tw + 2 * pad) as f32, (th + 2 * pad) as f32)
        })
        .collect();
    let scaled: Vec<ScreenArrow> = arrows.iter().map(|a| ScreenArrow { tip: [a.tip[0] * sx, a.tip[1] * sy], tail: [a.tail[0] * sx, a.tail[1] * sy], ..a.clone() }).collect();
    let at = place_labels(&scaled, &boxes, 4.0 * scale as f32, (img.width as f32, img.height as f32), 2.0);
    for (((a, text), (bw, bh)), at) in arrows.iter().zip(&texts).zip(&boxes).zip(at) {
        let Some([cx, cy]) = at else { continue };
        let (x0, y0) = ((cx - 0.5 * bw).round() as i64, (cy - 0.5 * bh).round() as i64);
        fill_rect(img, x0, y0, *bw as i64, *bh as i64, [12, 13, 15], 0.74);
        text_at(img, x0 + pad as i64, y0 + pad as i64, text, scale, rgba_of(a.kind));
    }
}

fn fill_rect(img: &mut Rgba, x: i64, y: i64, w: i64, h: i64, rgb: [u8; 3], alpha: f32) {
    let (iw, ih) = (i64::from(img.width), i64::from(img.height));
    for py in y.max(0)..(y + h).min(ih) {
        for px in x.max(0)..(x + w).min(iw) {
            let i = ((py * iw + px) * 4) as usize;
            blend_over(&mut img.pixels[i..i + 4], [rgb[0], rgb[1], rgb[2], 255], alpha);
        }
    }
}

const GLYPHS: &[(char, [u8; 7])] = &[
    ('A', [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001]),
    ('B', [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110]),
    ('C', [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110]),
    ('D', [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110]),
    ('E', [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111]),
    ('F', [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000]),
    ('G', [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111]),
    ('H', [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001]),
    ('I', [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110]),
    ('J', [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100]),
    ('K', [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001]),
    ('L', [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111]),
    ('M', [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001]),
    ('N', [0b10001, 0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001]),
    ('O', [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
    ('P', [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000]),
    ('Q', [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101]),
    ('R', [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001]),
    ('S', [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110]),
    ('T', [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100]),
    ('U', [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
    ('V', [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100]),
    ('W', [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010]),
    ('X', [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001]),
    ('Y', [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100]),
    ('Z', [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111]),
    ('0', [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110]),
    ('1', [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110]),
    ('2', [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111]),
    ('3', [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110]),
    ('4', [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010]),
    ('5', [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110]),
    ('6', [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110]),
    ('7', [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000]),
    ('8', [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110]),
    ('9', [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100]),
    (' ', [0; 7]),
    ('.', [0, 0, 0, 0, 0, 0b01100, 0b01100]),
    (',', [0, 0, 0, 0, 0b01100, 0b00100, 0b01000]),
    ('-', [0, 0, 0, 0b11111, 0, 0, 0]),
    ('·', [0, 0, 0, 0b01100, 0b01100, 0, 0]),
    ('/', [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000]),
    ('_', [0, 0, 0, 0, 0, 0, 0b11111]),
    ('(', [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010]),
    (')', [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000]),
    (':', [0, 0b01100, 0b01100, 0, 0b01100, 0b01100, 0]),
    ('+', [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0]),
    ('=', [0, 0, 0b11111, 0, 0b11111, 0, 0]),
    ('#', [0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010]),
    ('%', [0b11000, 0b11001, 0b00010, 0b00100, 0b01000, 0b10011, 0b00011]),
    ('?', [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0, 0b00100]),
];

fn glyph(c: char) -> [u8; 7] {
    GLYPHS.iter().find(|(g, _)| *g == c).or_else(|| GLYPHS.iter().find(|(g, _)| *g == '?')).map_or([0; 7], |(_, rows)| *rows)
}

fn text_size(text: &str, scale: usize) -> (usize, usize) {
    let n = text.chars().count();
    ((n * 6).saturating_sub(1) * scale, 7 * scale)
}

fn text_at(img: &mut Rgba, x: i64, y: i64, text: &str, scale: usize, color: [u8; 4]) {
    let s = scale as i64;
    for (i, c) in text.chars().enumerate() {
        let rows = glyph(c);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if bits & (0b10000 >> rx) != 0 {
                    let (px, py) = (x + (i as i64 * 6 + rx) * s, y + ry as i64 * s);
                    fill_rect(img, px, py, s, s, [color[0], color[1], color[2]], 1.0);
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub model: PathBuf,
    pub study: String,
    pub time: Option<f64>,
    pub stage: Stage,
}

pub type Running = runs::Running<Result<Solved, String>>;
pub type Job = runs::Job<Ask, Result<Solved, String>>;

pub struct Forces {
    runs: Runs<Ask, Result<Solved, String>>,
    on: bool,
    model: Option<PathBuf>,
    studies: Vec<String>,
    study: Option<String>,
    time: Option<f64>,
    playing: bool,
    got: Option<Result<Solved, String>>,
    loads: Option<Solved>,
    running: Option<Stage>,
    started: Option<Instant>,
    sources: Option<u128>,
    solved: Vec<(Ask, u128, Solved)>,
}

const KEPT: usize = 32;

impl Forces {
    pub fn new(ink: Option<PathBuf>) -> Forces {
        Forces::with_job(ink.map(|ink| -> Job {
            Arc::new(move |ask: Ask| -> Running {
                let ink = ink.clone();
                Box::pin(async move {
                    let dirs = ink_viewport::ink_open::cli_import_dirs(&ask.model);
                    run_ink_solve_importing(&ink, &ask.model, &ask.study, ask.stage, ask.time, &dirs, TIMEOUT).await
                })
            })
        }))
    }

    pub fn with_job(job: Option<Job>) -> Forces {
        Forces {
            runs: Runs::with_job("ink-solve", job),
            on: false,
            model: None,
            studies: Vec::new(),
            study: None,
            time: None,
            playing: false,
            got: None,
            loads: None,
            running: None,
            started: None,
            sources: None,
            solved: Vec::new(),
        }
    }

    pub fn on(&self) -> bool {
        self.on
    }

    pub fn studies(&self) -> &[String] {
        &self.studies
    }

    pub fn running(&self) -> Option<Stage> {
        self.running
    }

    pub fn available(&self) -> bool {
        self.runs.enabled() && !self.studies.is_empty()
    }

    /// `studies`: the model's, as `ink solve --study` names them (`ink_open::studies`).
    pub fn shown(&mut self, model: &Path, time: Option<f64>, sources: Option<u128>, studies: Vec<String>) {
        self.forget();
        self.sources = sources;
        self.studies = studies;
        if !self.study.as_ref().is_some_and(|s| self.studies.contains(s)) {
            self.study = self.studies.first().cloned();
        }
        if self.studies.is_empty() {
            self.on = false;
        }
        self.model = Some(model.to_path_buf());
        self.time = time;
        self.solve();
    }

    pub fn at(&mut self, time: Option<f64>, playing: bool) {
        let moved = self.time != time;
        if moved {
            self.forget();
            self.time = time;
        }
        if playing && !self.playing && self.running.is_some() {
            self.halt();
        }
        let stopped = self.playing && !playing;
        self.playing = playing;
        if moved || stopped {
            self.solve();
        }
    }

    fn halt(&mut self) {
        self.runs.stop();
        self.running = None;
        self.started = None;
    }

    pub fn forget(&mut self) {
        self.halt();
        self.got = None;
        self.loads = None;
    }

    pub fn close(&mut self) {
        self.forget();
        self.model = None;
        self.studies.clear();
        self.study = None;
        self.time = None;
        self.playing = false;
    }

    pub fn set_on(&mut self, on: bool) {
        self.on = on;
        if on {
            self.solve();
        } else if self.running.is_some() {
            self.halt();
        }
    }

    pub fn choose(&mut self, study: &str) -> Result<(), String> {
        self.has_study(study)?;
        if self.study.as_deref() != Some(study) {
            self.forget();
            self.study = Some(study.to_string());
            self.solve();
        }
        Ok(())
    }

    pub fn has_study(&self, study: &str) -> Result<(), String> {
        if self.studies.iter().any(|s| s == study) {
            Ok(())
        } else if self.studies.is_empty() {
            Err("the open file and its imports have no (study ...) to draw forces from".into())
        } else {
            Err(format!("no study '{study}'; the file's studies are {}", self.studies.join(", ")))
        }
    }

    pub fn next_study(&mut self) {
        let i = self.study.as_ref().and_then(|s| self.studies.iter().position(|x| x == s)).map_or(0, |i| (i + 1) % self.studies.len().max(1));
        if let Some(s) = self.studies.get(i).cloned() {
            let _ = self.choose(&s);
        }
    }

    fn ask(&self, stage: Stage) -> Option<Ask> {
        Some(Ask { model: self.model.clone()?, study: self.study.clone()?, time: self.time, stage })
    }

    fn solve(&mut self) {
        if !self.on || self.playing || self.got.is_some() || self.running.is_some() {
            return;
        }
        if let (Some(sources), Some(ask)) = (self.sources, self.ask(Stage::Solve))
            && let Some((_, _, s)) = self.solved.iter().rev().find(|(a, f, _)| *a == ask && *f == sources)
        {
            self.got = Some(Ok(s.clone()));
            self.loads = None;
            return;
        }
        let stage = if self.loads.is_some() { Stage::Solve } else { Stage::Setup };
        if self.run(stage) {
            self.started = Some(Instant::now());
        }
    }

    fn run(&mut self, stage: Stage) -> bool {
        let started = self.ask(stage).is_some_and(|ask| self.runs.start(ask));
        self.running = started.then_some(stage);
        started
    }

    pub fn poll(&mut self, shown_sources: Option<u128>) -> bool {
        let Some(done) = self.runs.poll() else { return false };
        let kept = self.take(done, shown_sources);
        if !kept {
            self.running = None;
            self.started = None;
        }
        kept
    }

    fn take(&mut self, done: runs::Finished<Ask, Result<Solved, String>>, shown_sources: Option<u128>) -> bool {
        let stage = done.asked.stage;
        let current = self.running == Some(stage) && self.ask(stage).as_ref() == Some(&done.asked) && !self.playing;
        if !current {
            return false;
        }
        self.running = None;
        let result = done.result.and_then(|r| r);
        match stage {
            Stage::Setup => self.took_setup(result, shown_sources),
            Stage::Solve => self.took_solve(result, shown_sources),
        }
        true
    }

    fn took_setup(&mut self, result: Result<Solved, String>, shown_sources: Option<u128>) {
        match result {
            Err(e) if setup_refused(&e) => {
                if !self.run(Stage::Solve) {
                    self.started = None;
                }
            }
            Ok(s) if s.reactions == Reactions::Pending && verified(s.sources, shown_sources).is_ok() && at_moment(s.solved_at_t, self.time).is_ok() => {
                self.loads = Some(s);
                if !self.run(Stage::Solve) {
                    self.started = None;
                }
            }
            other => {
                if let Ok(s) = &other {
                    self.keep(s, shown_sources);
                }
                self.got = Some(other);
                self.started = None;
            }
        }
    }

    /// A whole answer for the model shown, kept to draw again at once.
    fn keep(&mut self, s: &Solved, shown_sources: Option<u128>) {
        if let Some(ask) = self.ask(Stage::Solve)
            && let Some(sources) = s.sources
            && s.reactions == Reactions::Solved
            && verified(s.sources, shown_sources.or(self.sources)).is_ok()
            && self.sources == Some(sources)
            && at_moment(s.solved_at_t, self.time).is_ok()
        {
            self.solved.retain(|(a, f, _)| !(*a == ask && *f == sources));
            if self.solved.len() >= KEPT {
                self.solved.remove(0);
            }
            self.solved.push((ask, sources, s.clone()));
        }
    }

    fn took_solve(&mut self, result: Result<Solved, String>, shown_sources: Option<u128>) {
        self.started = None;
        // A second setup cannot be pending once the final process has exited.
        let result = match result {
            Ok(s) if s.reactions == Reactions::Pending => Err("ink solve returned only the setup".into()),
            other => other,
        };
        if let Ok(s) = &result {
            self.keep(s, shown_sources);
        }
        let Some(mut loads) = self.loads.take() else {
            self.got = Some(result);
            return;
        };
        let why = match &result {
            Ok(s) => match verified(s.sources, shown_sources).map_err(str::to_string).and_then(|()| at_moment(s.solved_at_t, self.time).map_err(|(_, why)| why)) {
                Ok(()) => None,
                Err(why) => Some(format!("the solve's answer could not be drawn ({why})")),
            },
            Err(e) => Some(format!("ink solve could not work out the support reactions ({e})")),
        };
        self.got = Some(match why {
            None => result,
            Some(why) => {
                loads.reactions = Reactions::Failed(why);
                Ok(loads)
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn wait_sent(&self, most: Duration) -> bool {
        self.runs.wait_sent(most)
    }

    fn answer(&self) -> Option<Result<&Solved, &String>> {
        match (&self.got, &self.loads) {
            (Some(got), _) => Some(got.as_ref()),
            (None, Some(loads)) => Some(Ok(loads)),
            (None, None) => None,
        }
    }

    pub fn arrows(&self, shown_sources: Option<u128>) -> &[ForceArrowInfo] {
        match (self.answer(), self.on && !self.playing) {
            (Some(Ok(s)), true) if verified(s.sources, shown_sources).is_ok() && at_moment(s.solved_at_t, self.time).is_ok() => &s.arrows,
            _ => &[],
        }
    }

    pub fn solving_for(&self) -> Option<Duration> {
        self.started.map(|t| t.elapsed())
    }

    pub fn overlay(&self, shown_sources: Option<u128>) -> Option<ForceOverlay> {
        if !self.on {
            return None;
        }
        let mut o = ForceOverlay { status: ForceStatus::Computing, study: self.study.clone(), studies: self.studies.clone(), arrows: Vec::new(), notes: Vec::new() };
        let study = self.study.as_deref().unwrap_or_default();
        let secs = self.solving_for().map_or(0, |d| d.as_secs());
        if !self.runs.enabled() {
            o.status = ForceStatus::NoInk;
            o.notes.push("no ink CLI was found to solve the study with ($INK_BIN, PATH, or the simulation packages' build)".into());
        } else if self.model.is_none() {
            o.status = ForceStatus::NoStudies;
            o.notes.push("no model is shown".into());
        } else if self.studies.is_empty() {
            o.status = ForceStatus::NoStudies;
            o.notes.push("the open file and its imports have no (study ...) to take loads and supports from".into());
        } else if self.playing {
            o.status = ForceStatus::Moving;
            o.notes.push("the motion is playing: forces are solved at one moment, so none are drawn until it stops; then the moment shown is solved".into());
        } else {
            match self.answer() {
                Some(Ok(s)) => match verified(s.sources, shown_sources).map_err(|why| (ForceStatus::Failed, why.to_string())).and_then(|()| at_moment(s.solved_at_t, self.time)) {
                    Err((status, why)) => {
                        o.status = status;
                        o.notes.push(why);
                        if status == ForceStatus::WrongMoment {
                            o.notes.extend(s.notes.iter().cloned());
                        }
                    }
                    Ok(()) => {
                        let loads = s.arrows.iter().filter(|a| a.kind == ForceKind::Applied).count();
                        let drawn = if loads == 0 { "no applied load is a force to draw" } else { "the applied loads are drawn" };
                        match &s.reactions {
                            Reactions::Solved => {
                                o.status = if !s.arrows.is_empty() { ForceStatus::Shown } else { ForceStatus::NothingToDraw };
                                if s.arrows.is_empty() && s.notes.is_empty() {
                                    o.notes.push(format!("study '{}' has no loads or supports to draw", s.study));
                                }
                            }
                            Reactions::Pending => {
                                o.status = if loads > 0 { ForceStatus::LoadsOnly } else { ForceStatus::Computing };
                                o.notes.push(format!(
                                    "{drawn} (from ink solve --setup); ink solve is still working out the support reactions of study '{study}' ({secs} s so far): none are drawn yet, which does not mean they are zero; ask viewer_state again for them"
                                ));
                            }
                            Reactions::Failed(why) => {
                                o.status = if loads > 0 { ForceStatus::ReactionsFailed } else { ForceStatus::Failed };
                                o.notes.push(format!("{why}: {drawn}, but no support reaction is, which does not mean they are zero"));
                            }
                        }
                        o.arrows = s.arrows.clone();
                        o.notes.extend(s.notes.iter().cloned());
                        if let Some(t) = self.time.and(s.solved_at_t) {
                            o.notes.push(format!("solved at t = {t} s, the moment shown"));
                        }
                    }
                },
                Some(Err(e)) => {
                    o.status = ForceStatus::Failed;
                    o.notes.push(e.clone());
                }
                None => {
                    let step = match self.running {
                        Some(Stage::Setup) => {
                            "setting it up first: its applied loads are drawn once it is set up, in about the time the setup takes, its support reactions once it is solved"
                        }
                        _ => "a study's first solve can take minutes, later ones come from ink's cache",
                    };
                    o.notes.push(format!("ink solve is working out study '{study}' ({secs} s so far; {step}): ask viewer_state again"));
                }
            }
        }
        Some(o)
    }
}

fn verified(solved: Option<u128>, shown: Option<u128>) -> Result<(), &'static str> {
    match (solved, shown) {
        (_, None) => Ok(()),
        (Some(a), Some(b)) if a == b => Ok(()),
        (None, Some(_)) => Err("the ink CLI did not report a sources fingerprint; upgrade ink so its force results can be verified against the shown model"),
        (Some(_), Some(_)) => Err("ink solve read other versions of the model's files than the view shows; open or save the model again"),
    }
}

// 8-ULP relative tolerance matches f64 decimal round-trip of --t / solved_at_t_s without a fixed time floor.
fn at_moment(solved: Option<f64>, shown: Option<f64>) -> Result<(), (ForceStatus, String)> {
    match (solved, shown) {
        (_, None) => Ok(()),
        (Some(at), Some(t)) if at.is_finite() && t.is_finite() && (at - t).abs() <= 8.0 * f64::EPSILON * at.abs().max(t.abs()) => Ok(()),
        (None, Some(_)) => Err((
            ForceStatus::Failed,
            "the ink CLI did not report the moment it solved (solved_at_t_s); upgrade ink so its force results can be drawn over the moving model at the moment they are of".into(),
        )),
        (Some(at), Some(t)) => Err((
            ForceStatus::WrongMoment,
            format!(
                "this study's loads read the model's motion, so ink solve solved it at t = {at} s, where they are largest, while the view is at t = {t} s: its arrows are not drawn over the model where it has moved; scrub to t = {at} s to see them on the model"
            ),
        )),
    }
}

#[cfg(test)]
pub(crate) mod tests;
