//! Planar photo mosaics. Each occupied cell is one complete Palette recipe,
//! with the same 0.8 mm white backing and 0.8 mm face as the reference chart.

use super::{Palette, SpectrumPart, distance_squared, srgb_lab};
use crate::{Result, SlicerError};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};
use std::{collections::BTreeMap, fmt::Write, path::Path};

#[derive(Clone, Debug)]
pub struct PhotoOptions {
    pub width_mm: f64,
    /// Minimum size on both axes. The image keeps its original aspect ratio.
    pub cell_mm: f64,
    /// Maximum number of different recipes on the face, excluding the backing.
    pub max_colors: usize,
    pub dither: bool,
}

impl Default for PhotoOptions {
    fn default() -> Self {
        Self {
            width_mm: 48.,
            cell_mm: 1.5,
            max_colors: 12,
            dither: true,
        }
    }
}

/// Recipe RGB targets in row-major order. The first row is the top of the photo.
pub struct PhotoGrid {
    pub cols: usize,
    pub rows: usize,
    pub width_mm: f64,
    pub height_mm: f64,
    pub rgb: Vec<[u8; 3]>,
}

impl Palette {
    pub fn photo_file(&self, path: &Path, options: &PhotoOptions) -> Result<SpectrumPart> {
        let src = self.photo_ink(path, options)?;
        self.quantize_str(&src, "photo", Path::new("."), None, 1)
    }

    /// Self-contained Ink geometry. Color attributes retain the measured targets
    /// so that a subsequent Full Spectrum export can recover the same recipes.
    pub fn photo_ink(&self, path: &Path, options: &PhotoOptions) -> Result<String> {
        Ok(self.photo_grid(path, options)?.ink())
    }

    pub fn photo_grid(&self, path: &Path, options: &PhotoOptions) -> Result<PhotoGrid> {
        let invalid = |e: image::ImageError| SlicerError::InvalidConfig(format!("photo: {e}"));
        let mut decoder = ImageReader::open(path)
            .and_then(ImageReader::with_guessed_format)
            .map_err(|e| SlicerError::Io(format!("{}: {e}", path.display())))?
            .into_decoder()
            .map_err(invalid)?;
        let (w, h) = decoder.dimensions();
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 64_000_000 {
            return Err(SlicerError::InvalidConfig(
                "photo must have 1 to 64,000,000 pixels".into(),
            ));
        }
        let orientation = decoder.orientation().map_err(invalid)?;
        let mut image = DynamicImage::from_decoder(decoder).map_err(invalid)?;
        image.apply_orientation(orientation);
        self.mosaic(&image.into_rgba8(), options)
    }

    fn mosaic(&self, image: &RgbaImage, options: &PhotoOptions) -> Result<PhotoGrid> {
        let PhotoOptions {
            width_mm,
            cell_mm,
            max_colors,
            dither,
        } = *options;
        // At least three H3C nozzle diameters per isolated pixel.
        if !width_mm.is_finite()
            || !cell_mm.is_finite()
            || cell_mm < 1.2
            || !(2..=32).contains(&max_colors)
        {
            return Err(SlicerError::InvalidConfig(
                "expected finite photo width, cell >= 1.2 mm and 2..=32 colors".into(),
            ));
        }
        let height_mm = width_mm * f64::from(image.height()) / f64::from(image.width());
        let cols = (width_mm / cell_mm).floor() as usize;
        let rows = (height_mm / cell_mm).floor() as usize;
        if !(1..=4096).contains(&cols.saturating_mul(rows)) || !height_mm.is_finite() {
            return Err(SlicerError::InvalidConfig(format!(
                "photo grid {cols} x {rows} must contain 1..=4096 cells; adjust width or pitch"
            )));
        }
        let mut pixels = sample(image, cols, rows);
        let colors = self.representatives(&pixels, max_colors);
        let mut rgb = vec![[0; 3]; pixels.len()];
        for y in 0..rows {
            // Serpentine Floyd-Steinberg in the same D65 Lab space as matching.
            let forward = y % 2 == 0;
            let dx = if forward { 1 } else { -1 };
            for step in 0..cols {
                let x = if forward { step } else { cols - step - 1 };
                let i = y * cols + x;
                let p = pixels[i];
                let swatch = colors
                    .iter()
                    .map(|&id| &self.swatches[id])
                    .min_by(|a, b| {
                        distance_squared(a.lab, p).total_cmp(&distance_squared(b.lab, p))
                    })
                    .unwrap();
                rgb[i] = swatch.rgb;
                if dither {
                    for (offset, row, weight) in [
                        (dx, y, 7.),
                        (-dx, y + 1, 3.),
                        (0, y + 1, 5.),
                        (dx, y + 1, 1.),
                    ] {
                        let Some(col) = x.checked_add_signed(offset) else {
                            continue;
                        };
                        if row < rows && col < cols {
                            for k in 0..3 {
                                pixels[row * cols + col][k] +=
                                    (p[k] - swatch.lab[k]) * weight / 16.;
                            }
                        }
                    }
                }
            }
        }
        Ok(PhotoGrid {
            cols,
            rows,
            width_mm,
            height_mm,
            rgb,
        })
    }

    /// Preserve exact spool colors when they fit the budget. Otherwise a
    /// greedy first choice near the mean can exclude a gradient endpoint.
    /// Each subsequent addition minimizes total squared Lab error.
    fn representatives(&self, pixels: &[[f64; 3]], limit: usize) -> Vec<usize> {
        let mut selected: Vec<_> = (0..super::CMYKW.len())
            .filter(|&i| pixels.contains(&self.swatches[i].lab))
            .collect();
        if selected.len() > limit {
            selected.clear();
        }
        let mut nearest: Vec<_> = pixels
            .iter()
            .map(|&p| {
                selected
                    .iter()
                    .map(|&id| distance_squared(p, self.swatches[id].lab))
                    .fold(f64::INFINITY, f64::min)
            })
            .collect();
        let mut error = nearest.iter().sum::<f64>();
        for _ in selected.len()..limit {
            let Some((id, cost)) = self
                .swatches
                .iter()
                .enumerate()
                .filter(|(id, _)| !selected.contains(id))
                .map(|(id, s)| {
                    (
                        id,
                        pixels
                            .iter()
                            .zip(&nearest)
                            .map(|(&p, &prev)| prev.min(distance_squared(p, s.lab)))
                            .sum::<f64>(),
                    )
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
            else {
                break;
            };
            if cost >= error {
                break;
            }
            selected.push(id);
            error = cost;
            for (&p, prev) in pixels.iter().zip(&mut nearest) {
                *prev = prev.min(distance_squared(p, self.swatches[id].lab));
            }
        }
        selected
    }
}

/// Area average in linear light. Composite translucent pixels over the actual
/// white backing before averaging, including partial edge pixels.
fn sample(image: &RgbaImage, cols: usize, rows: usize) -> Vec<[f64; 3]> {
    let linear: [f64; 256] = std::array::from_fn(|v| {
        let c = v as f64 / 255.;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let srgb = |v: f64| {
        let c = if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        (c * 255.).round() as u8
    };
    let w = f64::from(image.width()) / cols as f64;
    let h = f64::from(image.height()) / rows as f64;
    let mut pixels = Vec::with_capacity(cols * rows);
    for y in 0..rows {
        let top = y as f64 * h;
        let bottom = ((y + 1) as f64 * h).min(f64::from(image.height()));
        for x in 0..cols {
            let left = x as f64 * w;
            let right = ((x + 1) as f64 * w).min(f64::from(image.width()));
            let mut sum = [0.; 3];
            for j in top as u32..bottom.ceil() as u32 {
                let dy = bottom.min(f64::from(j + 1)) - top.max(f64::from(j));
                for i in left as u32..right.ceil() as u32 {
                    let dx = right.min(f64::from(i + 1)) - left.max(f64::from(i));
                    let pixel = image.get_pixel(i, j);
                    let alpha = f64::from(pixel[3]) / 255.;
                    for k in 0..3 {
                        sum[k] += dx * dy * (1. + alpha * (linear[pixel[k] as usize] - 1.));
                    }
                }
            }
            pixels.push(srgb_lab(sum.map(|v| srgb(v / (w * h)))));
        }
    }
    pixels
}

impl PhotoGrid {
    /// Rectangle bounds [x_lo, x_hi, y_lo, y_hi] in cells, origin at bottom left.
    /// Same-color rectangles may overlap to eliminate internal seams.
    pub fn spans(&self) -> BTreeMap<[u8; 3], Vec<[f64; 4]>> {
        let mut regions = BTreeMap::<[u8; 3], Vec<[f64; 4]>>::new();
        for i in 0..self.rows {
            let y = self.rows - 1 - i;
            let row = &self.rgb[i * self.cols..(i + 1) * self.cols];
            // Extend shared runs half a cell across row boundaries. This
            // removes internal zero surfaces without growing any color.
            for bridge in [false, true] {
                if bridge && i == 0 {
                    continue;
                }
                let mut x = 0;
                while x < self.cols {
                    let color = row[x];
                    let keep = |j| !bridge || self.rgb[(i - 1) * self.cols + j] == color;
                    if !keep(x) {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    x += 1;
                    while x < self.cols && row[x] == color && keep(x) {
                        x += 1;
                    }
                    let lo = y as f64 + if bridge { 0.5 } else { 0. };
                    regions
                        .entry(color)
                        .or_default()
                        .push([start as f64, x as f64, lo, lo + 1.]);
                }
            }
        }
        regions
    }

    pub fn ink(&self) -> String {
        let mut src = format!(
            r##"; Full Spectrum photo {} x {} cells, viewed from above.
(import "std")
(def pitch_x {:.10})
(def pitch_y {:.10})
(fn span (a b c d)
  (max (- (* a pitch_x) x) (- x (* b pitch_x))
       (- (* c pitch_y) y) (- y (* d pitch_y))))
(body backing (shape (max (span 0 {} 0 {}) (neg z) (- z 0.8))) (attr color "#FFFFFF"))
"##,
            self.cols,
            self.rows,
            self.width_mm / self.cols as f64,
            self.height_mm / self.rows as f64,
            self.cols,
            self.rows
        );
        for ([r, g, b], spans) in self.spans() {
            let spans: Vec<String> = spans
                .iter()
                .map(|[a, b, c, d]| format!("(span {a} {b} {c} {d})"))
                .collect();
            let name = format!("{r:02X}{g:02X}{b:02X}");
            let shape = if spans.len() == 1 {
                spans[0].clone()
            } else {
                format!("(min\n    {})", spans.join("\n    "))
            };
            writeln!(src,"(body rgb_{name} (shape (max (- 0.8 z) (- z 1.6) {shape})) (attr color \"#{name}\"))").unwrap();
        }
        src
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use std::collections::BTreeSet;

    fn spools() -> Palette {
        Palette::parse(br#"{"entries":[]}"#).unwrap()
    }

    #[test]
    fn linear_sampling_weights_partial_pixels_and_composites_alpha() {
        let image = RgbaImage::from_fn(3, 1, |x, _| match x {
            0 => Rgba([0, 0, 0, 255]),
            1 => Rgba([255, 0, 0, 0]),
            _ => Rgba([255, 255, 255, 255]),
        });
        // The first sample is 1/3 white in linear light.
        assert_eq!(
            sample(&image, 2, 1),
            [srgb_lab([156; 3]), srgb_lab([255; 3])]
        );
    }

    #[test]
    fn mosaic_is_top_down_with_no_internal_seam_or_double_ownership() {
        let palette = spools();
        let img = RgbaImage::from_fn(3, 2, |x, y| {
            if x == 2 || (x == 0 && y == 0) {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([0, 144, 218, 255])
            }
        });
        let options = PhotoOptions {
            width_mm: 4.5,
            ..Default::default()
        };
        let grid = palette.mosaic(&img, &options).unwrap();
        assert_eq!((grid.cols, grid.rows), (3, 2));
        let s = palette
            .quantize_str(&grid.ink(), "photo", Path::new("."), None, 1)
            .unwrap();
        let owners = |p| {
            s.part
                .zones
                .iter()
                .zip(&s.recipes)
                .filter(|(zone, _)| zone.field.eval(p) < 0.)
                .map(|(_, r)| r[0].0)
                .collect::<Vec<_>>()
        };
        assert_eq!(owners([0.75, 2.25, 1.2]), [3]);
        assert_eq!(owners([0.75, 0.75, 1.2]), [0]);
        assert_eq!(owners([2.25, 1.5, 1.2]), [0]);
        assert_eq!(owners([1.5, 0.75, 1.2]), [0]);
        assert_eq!(owners([0.75, 0.75, 0.4]), [4]);
    }

    #[test]
    fn error_diffusion_improves_mean_tone_of_two_color_gradient() {
        let img = RgbaImage::from_fn(32, 8, |x, _| {
            let v = (x * 255 / 31) as u8;
            Rgba([v, v, v, 255])
        });
        let palette = spools();
        let mut options = PhotoOptions {
            max_colors: 2,
            ..Default::default()
        };
        let dithered = palette.mosaic(&img, &options).unwrap();
        assert_eq!(dithered.rgb.iter().collect::<BTreeSet<_>>().len(), 2);
        assert_eq!(dithered.rgb, palette.mosaic(&img, &options).unwrap().rgb);
        options.dither = false;
        let plain = palette.mosaic(&img, &options).unwrap();
        let target = sample(&img, 32, 8);
        let loss = |grid: &PhotoGrid| {
            (0..32)
                .map(|col| {
                    let mean = grid
                        .rgb
                        .chunks(32)
                        .map(|row| srgb_lab(row[col])[0])
                        .sum::<f64>()
                        / 8.;
                    (mean - target[col][0]).abs()
                })
                .sum::<f64>()
        };
        assert!(
            loss(&dithered) < loss(&plain),
            "dithered {} plain {} swatches {:?}",
            loss(&dithered),
            loss(&plain),
            dithered.rgb.iter().collect::<BTreeSet<_>>()
        );
    }

    #[test]
    fn invalid_pitch_color_budget_and_grid_are_rejected() {
        let img = RgbaImage::new(1, 1);
        for (width_mm, cell_mm, max_colors) in [
            (48., f64::NAN, 2),
            (f64::INFINITY, 1.5, 2),
            (48., 0.8, 2),
            (0.1, 1.5, 2),
            (48., 1.5, 1),
            (48., 1.5, 33),
            (100., 1.5, 12),
        ] {
            let opts = PhotoOptions {
                width_mm,
                cell_mm,
                max_colors,
                dither: true,
            };
            assert!(spools().mosaic(&img, &opts).is_err());
        }
    }
}
