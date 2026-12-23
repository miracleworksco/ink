//! A slice of the field: |B| as colour on a log scale, its direction in the plane as arrows, and the
//! magnets, conductors and region it cuts.

use crate::V3;
use crate::command::turbo;
use ink_core::v3;
use ink_fem::magnetostatics::{Frame, Region, Rig};
use ink_io::render;

pub(super) struct Slice {
    /// The axes across and up the picture, and through it.
    pub axes: [usize; 3],
    pub centre: V3,
    /// Its width and height, mm.
    pub span: f64,
    /// Pixels a side.
    pub size: usize,
}

pub(super) struct Picture {
    pub rgb: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// |B| at the colours' ends, T: values past them take the end's colour.
    pub range: (f64, f64),
}

/// Of the largest colour's |B|, the least one's.
const DECADES: i32 = 4;
const WHITE: [f64; 3] = [255.0; 3];
const BLACK: [f64; 3] = [20.0; 3];
const LETTERS: &str = "XYZ";

struct Canvas {
    px: Vec<[f64; 3]>,
    size: usize,
    /// Pixels to a line's width.
    k: f64,
}

impl Canvas {
    fn blend(&mut self, x: usize, y: usize, color: [f64; 3], by: f64) {
        if let Some(p) = (x < self.size).then(|| self.px.get_mut(y * self.size + x)).flatten() {
            *p = std::array::from_fn(|c| p[c] + (color[c] - p[c]) * by.clamp(0.0, 1.0));
        }
    }

    fn line(&mut self, a: [f64; 2], b: [f64; 2], width: f64, color: [f64; 3]) {
        let reach = 0.5 * width + 1.0;
        let ends = |i: usize| ((a[i].min(b[i]) - reach).max(0.0) as usize, (a[i].max(b[i]) + reach).max(0.0) as usize);
        let (l, (x0, x1), (y0, y1)) = ([b[0] - a[0], b[1] - a[1]], ends(0), ends(1));
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = [x as f64 - a[0], y as f64 - a[1]];
                let t = ((d[0] * l[0] + d[1] * l[1]) / (l[0] * l[0] + l[1] * l[1]).max(1e-12)).clamp(0.0, 1.0);
                let off = (d[0] - t * l[0]).hypot(d[1] - t * l[1]);
                self.blend(x, y, color, 0.5 * width + 0.5 - off);
            }
        }
    }

    /// An arrow about its middle, light with a dark edge, to read on every colour.
    fn arrow(&mut self, mid: [f64; 2], way: [f64; 2]) {
        let end = |s: f64, side: f64| [mid[0] + s * way[0] - side * way[1], mid[1] + s * way[1] + side * way[0]];
        for (width, color) in [(3.4 * self.k, BLACK), (1.5 * self.k, WHITE)] {
            for (a, b) in [(end(-1.0, 0.0), end(1.0, 0.0)), (end(1.0, 0.0), end(0.35, 0.42)), (end(1.0, 0.0), end(0.35, -0.42))] {
                self.line(a, b, width, color);
            }
        }
    }

    fn label(&mut self, l: &Label) {
        if let Some((a, b)) = l.tick {
            self.line(a, b, 1.5 * self.k, BLACK);
        }
        let k = letter_size(self.k);
        let ([x, y], [x1, y1]) = l.plate(self.k);
        for yy in y..y1 {
            for xx in x..x1 {
                self.blend(xx, yy, WHITE, 1.0);
            }
        }
        for (i, c) in l.text.chars().enumerate() {
            for (row, bits) in render::glyph(c.to_ascii_uppercase()).iter().enumerate() {
                for (col, _) in bits.bytes().enumerate().filter(|(_, b)| *b == b'#') {
                    for q in 0..k * k {
                        self.blend(x + (6 * i + col + 2) * k + q % k, y + (row + 2) * k + q / k, BLACK, 1.0);
                    }
                }
            }
        }
    }
}

/// Words on an opaque plate, and the tick they are of.
struct Label {
    at: [f64; 2],
    text: String,
    tick: Option<([f64; 2], [f64; 2])>,
}

fn letter_size(k: f64) -> usize {
    k.round().max(1.0) as usize
}

impl Label {
    /// Its plate's first pixel, and the one past its last.
    fn plate(&self, k: f64) -> ([usize; 2], [usize; 2]) {
        let k = letter_size(k);
        let [x, y] = self.at.map(|p| p.max(0.0) as usize);
        ([x, y], [x + (6 * self.text.chars().count() + 3) * k, y + 11 * k])
    }

    /// Whether an arrow about `mid`, `reach` long either way, may come to its plate or its tick.
    fn meets(&self, k: f64, mid: [f64; 2], reach: [f64; 2]) -> bool {
        let (lo, hi) = self.plate(k);
        (0..2).all(|i| {
            let ticks = self.tick.iter().flat_map(|(a, b)| [a[i], b[i]]);
            let (a, b) = ticks.fold((lo[i] as f64, hi[i] as f64), |(a, b), t| (a.min(t), b.max(t)));
            mid[i] + reach[i] > a && mid[i] - reach[i] < b
        })
    }
}

/// The axes' ticks along the bottom and the left, and what the picture is of.
fn labels(slice: &Slice, k: f64) -> Vec<Label> {
    let Slice { axes: [across, up, through], centre, span, size } = *slice;
    let mm = span / size as f64;
    let tick = round_step(0.22 * span);
    let (bottom, long) = (size as f64 - 1.0, 5.0 * k);
    let mut out = Vec::new();
    for i in -20..=20 {
        for (axis, along) in [(across, true), (up, false)] {
            let value = ((centre[axis] / tick).round() + f64::from(i)) * tick;
            let from = (value - centre[axis]) / mm;
            let p = 0.5 * (size - 1) as f64 + if along { from } else { -from };
            if p < 16.0 * k || p > bottom - 30.0 * k {
                continue;
            }
            let text = short(value);
            let (at, tick) =
                if along { ([p - (3 * text.len()) as f64 * k, bottom - long - 11.0 * k], ([p, bottom], [p, bottom - long])) } else { ([long, p - 5.0 * k], ([0.0, p], [long, p])) };
            out.push(Label { at, text, tick: Some(tick) });
        }
    }
    let name = |a: usize| &LETTERS[a..=a];
    let text = format!("{} right, {} up, mm. {} {}", name(across), name(up), name(through), short(centre[through]));
    out.push(Label { at: [4.0 * k; 2], text, tick: None });
    out
}

/// To a tenth of a micron, with no spare zeros.
fn short(mm: f64) -> String {
    format!("{}", (mm * 1e4).round() / 1e4 + 0.0)
}

/// 1, 2 or 5 times a power of ten, the largest at most `most`.
fn round_step(most: f64) -> f64 {
    let ten = 10f64.powf(most.log10().floor());
    [5.0, 2.0, 1.0].into_iter().map(|m| m * ten).find(|s| *s <= most).unwrap_or(ten)
}

pub(super) fn draw(rig: &Rig, region: Option<&(Region, Frame)>, slice: &Slice) -> Picture {
    let Slice { axes: [across, up, _], centre, span, size } = *slice;
    let mm = span / size as f64;
    let at = |x: f64, y: f64| -> V3 {
        let mut p = centre;
        p[across] += (x - 0.5 * (size - 1) as f64) * mm;
        p[up] -= (y - 0.5 * (size - 1) as f64) * mm;
        p
    };
    let pixel = |i: usize| at((i % size) as f64, (i / size) as f64);
    let fields = rig.each((0..size * size).map(pixel).collect());
    let sizes: Vec<Option<f64>> = fields.iter().map(|b| b.map(v3::norm)).collect();
    // The brightest few pixels are at edges and wires, where the ideal field has no bound.
    let mut sorted: Vec<f64> = sizes.iter().flatten().copied().collect();
    sorted.sort_unstable_by(f64::total_cmp);
    let hi = sorted.get(sorted.len() * 995 / 1000).copied().unwrap_or(0.0).max(1e-300);
    let lo = sorted.get(sorted.len() / 200).copied().unwrap_or(0.0).max(hi * 10f64.powi(-DECADES)).min(0.999 * hi);
    let share = |b: f64| (b / lo).ln() / (hi / lo).ln();
    let k = (size as f64 / 512.0).max(1.0);
    let px = sizes.iter().map(|b| b.map_or([150.0; 3], |b| turbo(share(b.max(lo))).map(|c| 255.0 * f64::from(c)))).collect();
    let mut c = Canvas { px, size, k };

    let labels = labels(slice, k);
    let step = (size / 20).max(16);
    for y in (step / 2..size).step_by(step) {
        for x in (step / 2..size).step_by(step) {
            if let Some(b) = fields[y * size + x] {
                // As long as the part of B in the plane.
                let s = 0.42 * step as f64 / v3::norm(b).max(1e-300);
                let way = [s * b[across], -s * b[up]];
                // Its head is 0.42 of its half length to each side, its dark edge 1.7 k.
                let reach = [0, 1].map(|i: usize| way[i].abs() + 0.42 * way[1 - i].abs() + 1.7 * k + 1.0);
                if way[0].hypot(way[1]) > 0.06 * step as f64 && !labels.iter().any(|l| l.meets(k, [x as f64, y as f64], reach)) {
                    c.arrow([x as f64, y as f64], way);
                }
            }
        }
    }

    let cut: Vec<(Option<usize>, f64)> = (0..size * size).map(|i| rig.drawn(pixel(i))).collect();
    let held: Vec<Option<usize>> = (0..size * size).map(|i| region.filter(|(r, f)| r.holds(f.local(pixel(i)))).map(|_| 0)).collect();
    // Within `w` pixels of where what a pixel is `inside` changes.
    let edge = |inside: &dyn Fn(usize) -> Option<usize>, i: usize, w: f64| {
        let (x, y, w) = (i % size, i / size, (w * k).round() as usize);
        (x + w < size && inside(i) != inside(i + w)) || (y + w < size && inside(i) != inside(i + w * size))
    };
    for i in 0..size * size {
        let (x, y) = (i % size, i / size);
        for (w, color) in [(3.0, BLACK), (1.0, WHITE)] {
            if edge(&|j| cut[j].0, i, w) {
                c.blend(x, y, color, 1.0);
            }
        }
        let off = cut[i].1 / mm;
        c.blend(x, y, WHITE, 5.0 * k - off);
        c.blend(x, y, BLACK, 3.5 * k - off);
        if edge(&|j| held[j], i, 1.0) {
            c.blend(x, y, WHITE, 1.0);
        }
    }

    // Last, over all else.
    labels.iter().for_each(|l| c.label(l));

    let rgb: Vec<u8> = c.px.iter().flat_map(|p| p.map(|v| v.round().clamp(0.0, 255.0) as u8)).collect();
    // In full: the letters have one case, and MT is a megatesla.
    let (unit, scale) = [("tesla", 1.0), ("millitesla", 1e3), ("microtesla", 1e6)].into_iter().find(|u| hi * u.1 >= 1.0).unwrap_or(("nanotesla", 1e9));
    let (rgb, height) = render::with_scale(rgb, size, &format!("B, {unit}"), (lo * scale, hi * scale), &|t| turbo(t), "log scale");
    Picture { rgb, width: size, height, range: (lo, hi) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_fem::magnetostatics::{Kind, Source};

    /// The labels once let four fifths of an arrow's dark edge through their plates.
    #[test]
    fn labels_are_read_on_plates_no_arrow_reaches() {
        let world = Frame { origin: [0.0; 3], axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };
        let mut rig = Rig::default();
        rig.sources.push(Source::new("coil", Kind::Loop { r: 3.0, turns: 1.0, amps: 1.0 }, world).unwrap());
        for size in [256, 1024] {
            let slice = Slice { axes: [1, 2, 0], centre: [0.0, 0.0, 80.0], span: 104.0, size };
            let k = (size as f64 / 512.0).max(1.0);
            let p = draw(&rig, None, &slice);
            let at = |x: usize, y: usize| p.rgb[3 * (y * size + x)..][..3].to_vec();
            let labels = labels(&slice, k);
            assert!(labels.len() > 6, "{}", labels.len());
            for l in &labels {
                let ([x0, y0], [x1, y1]) = l.plate(k);
                let mut dark = 0;
                for (x, y) in (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))) {
                    let c = at(x, y);
                    assert!(c == [255; 3] || c == [20; 3], "'{}' at {size} px: {c:?} at {x}, {y}", l.text);
                    dark += usize::from(c == [20; 3]);
                }
                assert!(dark > 0 && dark * 2 < (x1 - x0) * (y1 - y0), "'{}': {dark} dark", l.text);
                // Round its plate, but for its tick's side, only the field's colours: no arrow is cut off by it.
                let round = (y0..y1).map(|y| (x1, y)).chain((x0..x1).map(|x| (x, y0 - 1)));
                for (x, y) in round {
                    let c = at(x, y);
                    assert!(c != [255; 3] && c != [20; 3], "'{}' at {size} px: an arrow at {x}, {y}", l.text);
                }
            }
        }
    }
}
