//! Orthographic renderer: normal-shaded views outlined at silhouettes, depth steps, creases and
//! object boundaries, so a view straight down an open tray still shows its pockets.

use ink_core::V3;
use ink_core::v3::{add, box_corners, cross, dot, norm, normal, scale as times, unit};
use ink_kernel::mesh::Mesh;
use rayon::prelude::*;

mod draw;
mod marks;
#[cfg(test)]
mod tests;

use draw::draw_with_ssaa;
pub use marks::glyph;
use marks::text;

#[derive(Clone, Debug)]
pub struct Camera {
    pub name: String,
    /// Direction from the model toward the camera.
    pub eye: V3,
    pub up: V3,
}

pub const NAMED: [(&str, V3, V3); 7] = [
    ("iso", [1.0, -1.0, 0.8], [0.0, 0.0, 1.0]),
    ("top", [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
    ("front", [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
    ("right", [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
    ("back", [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    ("left", [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
    ("bottom", [0.0, 0.0, -1.0], [0.0, -1.0, 0.0]),
];

impl Camera {
    pub fn named(name: &str) -> Option<Camera> {
        NAMED.iter().find(|v| v.0 == name).map(|&(n, eye, up)| Camera { name: n.into(), eye: unit(eye), up })
    }

    pub fn looking_from(from: V3) -> Option<Camera> {
        let l = norm(from);
        if !(l > 0.0 && l.is_finite()) {
            return None;
        }
        let eye = times(from, 1.0 / l);
        let up = if eye[2].abs() > 0.999 { [0.0, eye[2].signum(), 0.0] } else { [0.0, 0.0, 1.0] };
        Some(Camera { name: format!("from {}", from_text(eye)), eye, up })
    }

    pub fn sheet() -> Vec<Camera> {
        NAMED[..4].iter().map(|v| Camera::named(v.0).unwrap()).collect()
    }
}

fn from_text(eye: V3) -> String {
    (0..3).filter(|&k| eye[k].abs() > 0.05).map(|k| format!("{}{}", if eye[k] > 0.0 { '+' } else { '-' }, ['x', 'y', 'z'][k])).collect::<Vec<_>>().join(" ")
}

/// RGB, metallic and roughness, each in 0..1.
pub type Material = [f32; 5];

#[derive(Clone, Copy)]
pub enum Surface<'a> {
    /// Mesh-only callers supply corner colours.
    Corners,
    Uniform(Material),
    /// Read just inside the surface to break ties between pieces ending on the same face.
    Field {
        inward: f64,
        sample: &'a (dyn Fn(&[V3]) -> Vec<Material> + Sync),
    },
}

/// Where two objects' surfaces coincide the earlier one shows: a later surface point, moved onto its
/// own surface, is hidden in or on an earlier `Solid` (decided by fields; meshes stand off by their error).
#[derive(Clone, Copy)]
pub struct Object<'a> {
    pub mesh: &'a Mesh,
    pub colors: &'a [[f32; 3]],
    /// Three unit normals per triangle (seen::corner_normals); empty: the mesh's own (`corner_normals`).
    pub normals: &'a [[f32; 3]],
    /// Transmission, as `colors`; empty: opaque.
    pub transmission: &'a [f32],
    /// Each triangle's corners' places in `colors` and `transmission` (seen::Viewed::paint); empty: its vertices'.
    pub paint: &'a [[u32; 3]],
    pub surface: Surface<'a>,
    pub solid: Option<Solid<'a>>,
}

/// Material box, field and gradient at world points (< 0 inside), and how far its mesh stands off the surface.
#[derive(Clone, Copy)]
pub struct Solid<'a> {
    pub lo: V3,
    pub hi: V3,
    pub field: &'a (dyn Fn(&[V3]) -> Vec<[f64; 4]> + Sync),
    /// Optional sound predicate: returns true only when every point in `[lo, hi]` satisfies
    /// `f(q) > margin * |grad f(q)|`, so no surface point in that box can be hidden by this solid.
    pub clear: Option<&'a (dyn Fn(V3, V3, f64) -> bool + Sync)>,
    pub reach: f64,
}

impl<'a> Object<'a> {
    pub fn plain(mesh: &'a Mesh, colors: &'a [[f32; 3]]) -> Object<'a> {
        Object { mesh, colors, normals: &[], transmission: &[], paint: &[], surface: Surface::Corners, solid: None }
    }
}

/// cos 30°: normals further apart meet at a crease (shading turns, an outline marks it).
const CREASE: f64 = 0.866;

/// Per-corner area-weighted mean of the adjacent face normals within CREASE of the triangle's own.
pub fn corner_normals(m: &Mesh) -> Vec<[V3; 3]> {
    let faces: Vec<V3> = m.tris.iter().map(|t| normal(t.map(|i| m.verts[i as usize]))).collect();
    let mut round = vec![Vec::new(); m.verts.len()];
    for (f, t) in m.tris.iter().enumerate() {
        t.iter().for_each(|&i| round[i as usize].push(f as u32));
    }
    m.tris
        .par_iter()
        .zip(&faces)
        .map(|(t, &face)| {
            let own = unit(face);
            t.map(|i| unit(round[i as usize].iter().map(|&g| faces[g as usize]).filter(|&n| dot(unit(n), own) >= CREASE).fold([0.0; 3], add)))
        })
        .collect()
}

/// Cosine floor for edge-on surfaces: caps their depth steps at 10x face-on.
const EDGE_ON: f64 = 0.1;

const LEFT_OUT: [u8; 3] = [230, 0, 230];

/// Distances from coordinates of magnitude m agree to m times this.
const ROUNDING: f64 = 1e-9;

pub struct View {
    pub name: String,
    pub eye: V3,
    pub right: V3,
    pub up: V3,
    pub mm_per_px: f64,
    pub origin: [usize; 2],
}

const OVERHANG: [f32; 3] = [235.0, 55.0, 35.0];

/// Total output pixels up to which panels render at 2x2 SSAA (keeps G-buffers under ~1 GiB).
const SSAA_MAX_OUTPUT_PIXELS: u64 = 2048 * 2048;

fn panel_ssaa(panel: usize, panels: usize) -> usize {
    let total = (panel as u64).saturating_mul(panel as u64).saturating_mul(panels.max(1) as u64);
    if total <= SSAA_MAX_OUTPUT_PIXELS { 2 } else { 1 }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options<'a> {
    /// `(axis, at)`: faces lying on that plane, as a cut leaves them, are hatched.
    pub section: Option<(usize, f64)>,
    /// Boxes (world) where a mesh may leave material out, outlined in magenta unless `clean`.
    pub left_out: &'a [(V3, V3)],
    /// `(cos_angle, bed_cutoff_z)`: downward faces above `bed_cutoff_z` whose
    /// outward normal satisfies `-n[2] > cos_angle` blend vivid red-orange.
    pub overhang_cos: Option<(f64, f64)>,
    /// When true, omit magenta `left_out` boxes and only count them in the caption.
    pub clean: bool,
    /// When true, the views are drawn without their names.
    pub unlabeled: bool,
}

/// Views in a row-major grid `size` px across; transmission composites in depth order (no refraction).
pub fn render(objects: &[Object], cameras: &[Camera], size: usize, section: Option<(usize, f64)>, left_out: &[(V3, V3)]) -> (Vec<u8>, usize, usize, Vec<View>) {
    render_with(objects, cameras, size, Options { section, left_out, overhang_cos: None, clean: false, unlabeled: false })
}

pub fn render_with(objects: &[Object], cameras: &[Camera], size: usize, opts: Options) -> (Vec<u8>, usize, usize, Vec<View>) {
    let (cols, rows) = grid(cameras.len());
    let panel = size / cols;
    let (w, h) = (panel * cols, panel * rows);
    let ssaa = panel_ssaa(panel, cameras.len());
    let draw_opts = if opts.clean { Options { left_out: &[], ..opts } } else { opts };
    let drawn: Vec<(Vec<u8>, View)> =
        cameras.par_iter().enumerate().map(|(i, c)| draw_with_ssaa(objects, c, panel, [i % cols * panel, i / cols * panel], draw_opts, ssaa)).collect();
    let mut img = vec![245u8; w * h * 3];
    for (p, v) in &drawn {
        for y in 0..panel {
            let dst = ((v.origin[1] + y) * w + v.origin[0]) * 3;
            img[dst..dst + panel * 3].copy_from_slice(&p[y * panel * 3..(y + 1) * panel * 3]);
        }
    }
    for c in 1..cols {
        for x in [c * panel - 1, c * panel] {
            (0..h).for_each(|y| img[(y * w + x) * 3..][..3].copy_from_slice(&[150; 3]));
        }
    }
    for r in 1..rows {
        for y in [r * panel - 1, r * panel] {
            (0..w).for_each(|x| img[(y * w + x) * 3..][..3].copy_from_slice(&[150; 3]));
        }
    }
    let k = (panel / 256).max(1);
    if !opts.left_out.is_empty() {
        let caption = caption(!opts.clean, opts.left_out.len(), panel, k);
        for (_, v) in &drawn {
            text(&mut img, w, [v.origin[0] + 4 * k, v.origin[1] + panel - 12 * k], v.origin[0] + panel - 2, &caption, k, LEFT_OUT);
        }
    }
    for (_, v) in drawn.iter().filter(|_| !opts.unlabeled) {
        let label = match NAMED.iter().any(|n| n.0 == v.name) {
            true => format!("{}: from {}", v.name, from_text(v.eye)),
            false => v.name.clone(),
        };
        text(&mut img, w, [v.origin[0] + 4 * k, v.origin[1] + 4 * k], v.origin[0] + panel - 2, &label, k, [70; 3]);
    }
    (img, w, h, drawn.into_iter().map(|d| d.1).collect())
}

/// What a picture `w` px across does not show, in words, as a strip of its own to go under it or along its foot: light on dark,
/// whatever is above it, broken into lines so that all of it is read however small the picture. Its RGB and its height.
pub fn said_below(w: usize, lines: &[String]) -> (Vec<u8>, usize) {
    let k = (w / 384).max(1);
    let most = (w.saturating_sub(8 * k) / (6 * k)).max(1);
    let mut rows: Vec<String> = Vec::new();
    for line in lines {
        let mut row = String::new();
        for word in line.split(' ') {
            if !row.is_empty() && row.chars().count() + 1 + word.chars().count() > most {
                rows.push(std::mem::take(&mut row));
            }
            for c in if row.is_empty() { "" } else { " " }.chars().chain(word.chars()) {
                if row.chars().count() == most {
                    rows.push(std::mem::take(&mut row));
                }
                row.push(c);
            }
        }
        rows.push(row);
    }
    let h = if rows.is_empty() { 0 } else { (rows.len() * 10 + 5) * k };
    let mut img = vec![32u8; w * h * 3];
    for (i, row) in rows.iter().enumerate() {
        text(&mut img, w, [4 * k, (4 + 10 * i) * k], w, row, k, [245; 3]);
    }
    (img, h)
}

/// `img` with a colour-scale strip appended (`color` maps 0..1 over lo..hi); the image and its height.
pub fn with_scale(mut img: Vec<u8>, w: usize, label: &str, (lo, hi): (f64, f64), color: &dyn Fn(f64) -> [f32; 3], note: &str) -> (Vec<u8>, usize) {
    let k = (w / 512).max(1);
    let (top, strip) = (img.len() / 3 / w, 16 * k);
    img.extend(std::iter::repeat_n(245, w * strip * 3));
    (0..w).for_each(|x| img[(top * w + x) * 3..][..3].copy_from_slice(&[150; 3]));
    let (y, ink) = (top + 5 * k, [70; 3]);
    let width = |s: &str| s.chars().count() * 6 * k;
    let (lo, hi) = (significant(lo), significant(hi));
    let mut x = 4 * k;
    text(&mut img, w, [x, y], w, label, k, ink);
    x += width(label) + 6 * k;
    text(&mut img, w, [x, y], w, &lo, k, ink);
    x += width(&lo) + k;
    let bar = w.saturating_sub(x + width(&hi) + width(note) + 24 * k).max(16 * k);
    for i in 0..bar {
        let c = color(i as f64 / (bar - 1) as f64).map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8);
        for yy in top + 4 * k..top + 12 * k {
            if x + i < w {
                img[(yy * w + x + i) * 3..][..3].copy_from_slice(&c);
            }
        }
    }
    x += bar + 2 * k;
    text(&mut img, w, [x, y], w, &hi, k, ink);
    text(&mut img, w, [x + width(&hi) + 18 * k, y], w, note, k, ink);
    (img, top + strip)
}

fn significant(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return format!("{v}");
    }
    let places = (2 - v.abs().log10().floor() as i32).max(0) as usize;
    format!("{v:.places$}")
}

/// Finest mm per pixel among `render`'s views of the box lo..hi in a `size` px image.
pub fn mm_per_px(lo: V3, hi: V3, cameras: &[Camera], size: usize) -> f64 {
    let panel = (size / grid(cameras.len()).0) as f64;
    let corners = box_corners(lo, hi);
    let per_px = |c: &Camera| {
        let (right, upv) = screen(c.eye, c.up);
        let (x0, x1, y0, y1) = extent(&corners, right, upv);
        (x1 - x0).max(y1 - y0).max(1e-9) / (FILL * panel)
    };
    cameras.iter().map(per_px).fold(f64::INFINITY, f64::min)
}

fn grid(n: usize) -> (usize, usize) {
    let cols = (n as f64).sqrt().ceil() as usize;
    (cols, n.div_ceil(cols))
}

/// Longest caption that fits whole in a `panel` px view (glyphs 6k apart from 4k in, 2 px margin); empty if none.
fn caption(boxed: bool, n: usize, panel: usize, k: usize) -> String {
    let fits = |s: &String| 4 * k + (s.chars().count() * 6).saturating_sub(1) * k + 2 <= panel;
    let s = if n == 1 { "" } else { "s" };
    let sayings = match boxed {
        true => vec!["magenta: it may leave out features".to_string(), "magenta: may miss features".into(), "magenta: may miss".into(), "magenta".into()],
        false => vec![
            format!("{n} region{s} may miss features, not boxed"),
            format!("{n} region{s} may miss features"),
            format!("{n} region{s} unboxed"),
            format!("{n} unboxed"),
            n.to_string(),
        ],
    };
    sayings.into_iter().find(fits).unwrap_or_default()
}

const FILL: f64 = 0.9;

fn screen(eye: V3, up: V3) -> (V3, V3) {
    let f = [-eye[0], -eye[1], -eye[2]];
    let right = unit(cross(f, up));
    (right, cross(right, f))
}

fn extent<'a>(pts: impl IntoIterator<Item = &'a V3>, right: V3, upv: V3) -> (f64, f64, f64, f64) {
    pts.into_iter().fold((f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY), |(x0, x1, y0, y1), v| {
        let (sx, sy) = (dot(*v, right), dot(*v, upv));
        (x0.min(sx), x1.max(sx), y0.min(sy), y1.max(sy))
    })
}

const EMPTY: u32 = u32::MAX;

#[cfg(test)]
fn draw(objects: &[Object], cam: &Camera, panel: usize, origin: [usize; 2], opts: Options) -> (Vec<u8>, View) {
    draw_with_ssaa(objects, cam, panel, origin, opts, panel_ssaa(panel, 1))
}
