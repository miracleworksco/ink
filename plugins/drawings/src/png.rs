//! A sheet as a PNG at a chosen resolution: the strokes the PDF and SVG draw, put on pixels here, so a picture
//! needs no converter and its lettering no font. The file says its resolution, so it opens and prints at the
//! sheet's own size.

use crate::geom::*;
use crate::sheet::{Item, Sheet};
use crate::text;
use rayon::prelude::*;
use std::f64::consts::TAU;
use std::io::Write;

/// The resolutions a sheet is drawn at, dots per inch, and the one it is drawn at where none is named.
pub const DPI: std::ops::RangeInclusive<f64> = 72.0..=1200.0;
pub const DEFAULT_DPI: f64 = 300.0;

/// Rows drawn by one worker, and how many such bands are held at once.
const BAND: usize = 64;
const HELD: usize = 32;

/// Something inked, in pixels.
enum Mark {
    /// A straight stroke `half` wide each side of `a` to `b`, with round ends.
    Stroke { a: P, b: P, half: f64 },
    /// A convex polygon, its edges running so that its inside is on the positive side of each.
    Fill(Vec<P>),
}

/// How much of a pixel whose middle is `d` from the middle of a line `2 half` wide the line covers.
fn covered(d: f64, half: f64) -> f64 {
    ((d + 0.5).min(half) - (d - 0.5).max(-half)).clamp(0.0, 1.0)
}

impl Mark {
    fn fill(mut pts: Vec<P>) -> Mark {
        let area: f64 = (0..pts.len()).map(|i| cross(pts[i], pts[(i + 1) % pts.len()])).sum();
        if area < 0.0 {
            pts.reverse();
        }
        Mark::Fill(pts)
    }

    /// The box of the pixels it touches.
    fn bounds(&self) -> (P, P) {
        let round = |pts: &[P], pad: f64| {
            pts.iter()
                .fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(lo, hi), p| ([lo[0].min(p[0] - pad), lo[1].min(p[1] - pad)], [hi[0].max(p[0] + pad), hi[1].max(p[1] + pad)]))
        };
        match self {
            Mark::Stroke { a, b, half } => round(&[*a, *b], half + 1.0),
            Mark::Fill(pts) => round(pts, 1.0),
        }
    }

    /// Ink row `y` (`row`), each pixel as dark as the darkest thing on it.
    fn ink(&self, y: usize, row: &mut [u8], shade: f64) {
        let y = y as f64 + 0.5;
        let (lo, hi) = self.bounds();
        let (mut x0, mut x1) = (lo[0], hi[0]);
        // A long slanted stroke crosses a row over a short stretch of its box.
        if let Mark::Stroke { a, b, half } = self {
            let u = unit(sub(*b, *a));
            if u[1].abs() > 1e-9 {
                let (mid, reach) = (a[0] + (y - a[1]) * u[0] / u[1], (half + 1.0) / u[1].abs());
                (x0, x1) = (x0.max(mid - reach), x1.min(mid + reach));
            }
        }
        for x in x0.floor().max(0.0) as usize..(x1.ceil().max(0.0) as usize).min(row.len()) {
            let p = [x as f64 + 0.5, y];
            let part = match self {
                Mark::Stroke { a, b, half } => covered(Prim::Line { a: *a, b: *b }.distance(p), *half),
                Mark::Fill(pts) => {
                    let inside = (0..pts.len()).map(|i| (pts[i], pts[(i + 1) % pts.len()])).map(|(a, b)| cross(unit(sub(b, a)), sub(p, a))).fold(f64::INFINITY, f64::min);
                    (inside + 0.5).clamp(0.0, 1.0)
                }
            };
            row[x] = row[x].min((255.0 - 255.0 * shade * part).round() as u8);
        }
    }
}

/// A curve as straight runs, within a twentieth of a pixel of it at `k` pixels a millimetre.
fn runs(prim: &Prim, k: f64) -> Vec<P> {
    let arc = |c: P, r: f64, a0: f64, a1: f64| {
        let step = 2.0 * (1.0 - 0.05 / (r * k).max(0.1)).clamp(0.0, 1.0).acos();
        let n = ((a1 - a0) / step.max(1e-4)).ceil().max(1.0) as usize;
        (0..=n).map(|i| polar(c, r, a0 + (a1 - a0) * i as f64 / n as f64)).collect()
    };
    match prim {
        Prim::Line { a, b } => vec![*a, *b],
        Prim::Arc { c, r, a0, a1 } => arc(*c, *r, *a0, *a1),
        Prim::Circle { c, r } => arc(*c, *r, 0.0, TAU),
        Prim::Poly { pts, closed } => pts.iter().chain(pts.first().filter(|_| *closed)).copied().collect(),
    }
}

/// The dashes of a run of points under a line type (`Layer::dashes`), as SVG and PDF lay them: from its
/// start, round its corners.
fn dashed(pts: &[P], dashes: &[f64], mut stroke: impl FnMut(P, P)) {
    let (mut k, mut left) = (0, dashes.first().copied().unwrap_or(f64::INFINITY));
    for w in pts.windows(2) {
        let (length, mut at) = (dist(w[0], w[1]), 0.0);
        while at < length {
            let end = (at + left).min(length);
            if k % 2 == 0 {
                stroke(lerp(w[0], w[1], at / length), lerp(w[0], w[1], end / length));
            }
            left -= end - at;
            at = end;
            // A dash's rounding residue would step nowhere.
            if left <= 1e-9 {
                k = (k + 1) % dashes.len();
                left = dashes[k];
            }
        }
    }
}

/// The sheet's size in pixels at `dpi`.
pub fn pixels(sheet: &Sheet, dpi: f64) -> [u32; 2] {
    [sheet.w, sheet.h].map(|mm| (mm / 25.4 * dpi).round() as u32)
}

/// `sheet` as a greyscale PNG at `dpi`. A line is its true width, or one pixel where that is less, so no
/// line fades out of a coarse picture.
pub fn png(sheet: &Sheet, dpi: f64, out: impl Write) -> Result<(), String> {
    if !DPI.contains(&dpi) {
        return Err(format!("a PNG is drawn at {} to {} dots per inch, not {dpi}", DPI.start(), DPI.end()));
    }
    let k = dpi / 25.4;
    let [w, h] = pixels(sheet, dpi).map(|n| n as usize);
    let mut marks: Vec<(Mark, f64)> = Vec::new();
    for item in &sheet.items {
        let (Item::Stroke { layer, .. } | Item::Dashed { layer, .. } | Item::Text { layer, .. } | Item::Fill { layer, .. }) = item;
        // The greys of the SVG's strokes; what is lettered or filled is black.
        let grey = if layer.stroke_color() == "black" { 1.0 } else { 0.6 };
        let mut stroke = |pts: &[P], dashes: &[f64], width: f64, shade: f64| {
            let half = (0.5 * width * k).max(0.5);
            dashed(pts, dashes, |a, b| marks.push((Mark::Stroke { a: mul(a, k), b: mul(b, k), half }, shade)));
        };
        match item {
            Item::Stroke { prim, .. } => stroke(&runs(prim, k), layer.dashes(), layer.width(), grey),
            Item::Dashed { pieces, .. } => pieces.iter().for_each(|p| stroke(&runs(p, k), &[], layer.width(), grey)),
            Item::Text { at, h, text: t, anchor, angle, .. } => {
                for pts in text::strokes(t, Sheet::text_start(*at, *h, t, *anchor, *angle), *h, *angle) {
                    stroke(&pts, &[], 0.1 * h, 1.0);
                }
            }
            Item::Fill { pts, .. } => marks.push((Mark::fill(pts.iter().map(|p| mul(*p, k)).collect()), 1.0)),
        }
    }
    // What each band of rows is touched by.
    let mut bands: Vec<Vec<u32>> = vec![Vec::new(); h.div_ceil(BAND)];
    for (i, (mark, _)) in marks.iter().enumerate() {
        let (lo, hi) = mark.bounds();
        let row = |y: f64| (y.max(0.0) as usize / BAND).min(bands.len() - 1);
        for band in row(lo[1])..=row(hi[1]) {
            bands[band].push(i as u32);
        }
    }

    let failed = |e: png::EncodingError| e.to_string();
    let mut encoder = png::Encoder::new(out, w as u32, h as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let per_metre = (dpi / 0.0254).round() as u32;
    encoder.set_pixel_dims(Some(png::PixelDimensions { xppu: per_metre, yppu: per_metre, unit: png::Unit::Meter }));
    let mut writer = encoder.write_header().map_err(failed)?;
    let mut stream = writer.stream_writer().map_err(failed)?;
    let mut held = vec![0u8; w * BAND * HELD];
    for (n, group) in bands.chunks(HELD).enumerate() {
        let first = n * HELD * BAND;
        let part = &mut held[..w * (h - first).min(HELD * BAND)];
        part.fill(255);
        part.par_chunks_mut(w * BAND).zip(group).enumerate().for_each(|(b, (rows, band))| {
            let top = first + b * BAND;
            let count = rows.len() / w;
            for (mark, shade) in band.iter().map(|&i| &marks[i as usize]) {
                let (lo, hi) = mark.bounds();
                for y in (lo[1].floor().max(top as f64) as usize)..(hi[1].ceil().max(0.0) as usize).min(top + count) {
                    mark.ink(y, &mut rows[(y - top) * w..][..w], *shade);
                }
            }
        });
        stream.write_all(part).map_err(|e| e.to_string())?;
    }
    stream.finish().map_err(failed)?;
    writer.finish().map_err(failed)
}

/// `png` to a file, whose folder is made where there is none.
pub fn write(sheet: &Sheet, dpi: f64, path: &std::path::Path) -> Result<(), String> {
    let at = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(at)?;
    }
    let mut file = std::io::BufWriter::new(std::fs::File::create(path).map_err(at)?);
    png(sheet, dpi, &mut file).map_err(|e| format!("{}: {e}", path.display()))?;
    file.flush().map_err(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::{Anchor, Layer};

    fn read(bytes: &[u8]) -> (png::Info<'static>, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut px = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut px).unwrap();
        (reader.info().clone(), px)
    }

    #[test]
    fn a_png_is_the_sheet_at_its_resolution_with_every_line_its_width() {
        let mut sheet = Sheet::named("a4").unwrap();
        sheet.line([50.0, 20.0], [50.0, 80.0], Layer::Visible);
        sheet.line([100.0, 20.0], [100.0, 80.0], Layer::Hatch);
        sheet.line([20.0, 100.0], [60.0, 100.0], Layer::Hidden);
        sheet.stroke(Prim::Circle { c: [150.0, 100.0], r: 20.0 }, Layer::Visible);
        sheet.arrow([200.0, 50.0], [1.0, 0.0], Layer::Dimension);
        sheet.text([20.0, 150.0], 5.0, "I", Anchor::Start, Layer::Text);
        for dpi in [72.0, 254.0, 600.0] {
            let mut bytes = Vec::new();
            png(&sheet, dpi, &mut bytes).unwrap();
            let (info, px) = read(&bytes);
            let k = dpi / 25.4;
            let [w, h] = [info.width as usize, info.height as usize];
            assert_eq!([w, h], [(297.0 * k).round() as usize, (210.0 * k).round() as usize]);
            let dims = info.pixel_dims.unwrap();
            assert!((dims.xppu as f64 * 0.0254 - dpi).abs() < 0.02 && dims.xppu == dims.yppu);
            // The ink across a stretch of a row or column (sheet mm), as a width on paper.
            let ink = |a: P, b: P| -> f64 {
                let at = |p: P| [(p[0] * k) as usize, (p[1] * k) as usize];
                let (a, b) = (at(a), at(b));
                (a[1]..=b[1]).flat_map(|y| (a[0]..=b[0]).map(move |x| (x, y))).map(|(x, y)| (255 - px[y * w + x]) as f64 / 255.0).sum::<f64>() / k
            };
            let wide = |true_width: f64| true_width.max(1.0 / k);
            for (x, width) in [(50.0, 0.5), (100.0, Layer::Hatch.width())] {
                let got = ink([x - 3.0, 50.0], [x + 3.0, 50.0]);
                assert!((got - wide(width)).abs() < 0.02 / k + 1e-3, "{dpi}: {got} for {width}");
            }
            for (a, b) in [([165.0, 100.0], [175.0, 100.0]), ([125.0, 100.0], [135.0, 100.0]), ([150.0, 75.0], [150.0, 85.0])] {
                assert!((ink(a, b) - wide(0.5)).abs() < 0.1 / k + 1e-3, "{dpi}: the circle is where it is drawn");
            }
            // An arrowhead is solid behind its tip, and the page is white where nothing is drawn.
            assert!(ink([198.0, 50.0], [198.0, 50.0]) > 0.6 / k);
            assert_eq!(ink([210.0, 120.0], [230.0, 140.0]), 0.0);
        }
        assert!(png(&sheet, 10.0, Vec::new()).is_err() && png(&sheet, f64::NAN, Vec::new()).is_err());
    }

    #[test]
    fn dashes_run_on_round_a_corner() {
        let mut out = Vec::new();
        dashed(&[[0.0, 0.0], [3.0, 0.0], [3.0, 4.0]], &[2.0, 2.0], |a, b| out.push((a, b)));
        assert_eq!(out, [([0.0, 0.0], [2.0, 0.0]), ([3.0, 1.0], [3.0, 3.0])]);
    }
}
