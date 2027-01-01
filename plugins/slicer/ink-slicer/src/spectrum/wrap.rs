//! Convert a quantized photograph into an editable Ink wall with a flush inlay.
use super::{Palette, photo::PhotoOptions};
use crate::{Result, SlicerError};
use std::path::Path;

#[derive(Clone, Copy, Debug, Default)]
pub enum Wall {
    #[default]
    Flat,
    Cylinder {
        radius_mm: f64,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct ArtOptions {
    pub wall: Wall,
    pub thickness_mm: f64,
    pub depth_mm: f64,
    pub margin_mm: f64,
}

impl Default for ArtOptions {
    fn default() -> Self {
        Self {
            wall: Wall::Flat,
            thickness_mm: 3.,
            depth_mm: 1.4,
            margin_mm: 1.,
        }
    }
}

impl Palette {
    pub fn wrap_ink(
        &self,
        path: &Path,
        photo: &PhotoOptions,
        options: &ArtOptions,
    ) -> Result<String> {
        self.photo_grid(path, photo)?.wrap_ink(options)
    }
}

impl super::photo::PhotoGrid {
    pub fn wrap_ink(&self, options: &ArtOptions) -> Result<String> {
        use std::fmt::Write;
        let ArtOptions {
            wall,
            thickness_mm: t,
            depth_mm: d,
            margin_mm: m,
        } = *options;
        let width = self.width_mm;
        let height = ((self.height_mm + 2. * m) * 5.).ceil() / 5.;
        if ![t, d, m, width, height].into_iter().all(f64::is_finite)
            || d < 1.2
            || t - d < 1.2
            || m < 0.8
        {
            return Err(SlicerError::InvalidConfig(
                "wall needs a 1.2 mm inlay, 1.2 mm backing and 0.8 mm margins or larger".into(),
            ));
        }
        let px = width / self.cols as f64;
        let py = self.height_mm / self.rows as f64;
        if !(1..=4096).contains(&self.rgb.len())
            || self.cols.checked_mul(self.rows) != Some(self.rgb.len())
            || px < 1.2
            || py < 1.2
        {
            return Err(SlicerError::InvalidConfig(
                "expected 1..=4096 image cells with at least 1.2 mm pitch".into(),
            ));
        }
        let mut src = format!(
            r#"; Ink flush surface art. Face toward -Y, upright +Z.
(import "std")
(def px {px:.10})
(def py {py:.10})
(def h {height:.10})
(fn span (a b c d)
  (max (- (* a px) x) (- x (* b px)) (- (* c py) y) (- y (* d py))))
(fn inlay (f) (move (extrude-z f -{d} 0.2) {} {} 0))
"#,
            -width / 2.,
            (height - self.height_mm) / 2.
        );
        match wall {
            Wall::Flat => {
                writeln!(
                    src,
                    "(def blank (move (box {} {t} h) 0 0 (* 0.5 h)))",
                    width + 2. * m
                )
                .unwrap();
                writeln!(
                    src,
                    "(fn map-art (f) (move (rotate-x (inlay f) 90) 0 {} 0))",
                    -t / 2.
                )
                .unwrap();
            }
            Wall::Cylinder { radius_mm: r } => {
                if !r.is_finite()
                    || r <= t
                    || width + 2. * m > std::f64::consts::TAU * r
                    || px * (r - d) / r < 1.2
                {
                    return Err(SlicerError::InvalidConfig("image must leave a cylinder seam margin and at least 1.2 mm pitch at inlay depth; increase radius or cell size".into()));
                }
                writeln!(src, "(def blank (extrude-z (ring-2d {} {r}) 0 h))", r - t).unwrap();
                writeln!(
                    src,
                    "(fn map-art (f) (rotate-z (wrap-cylinder-z (inlay f) {r}) -90))"
                )
                .unwrap();
            }
        }
        let mut paint = "(vec 1 1 1)".to_string();
        let regions = self.spans();
        if regions.len() > 32 {
            return Err(SlicerError::InvalidConfig(
                "expected at most 32 photo colors".into(),
            ));
        }
        for ([r, g, b], spans) in regions {
            if [r, g, b] == [255; 3] {
                continue;
            }
            let name = format!("paint_{r:02x}{g:02x}{b:02x}");
            let mut masks = spans
                .iter()
                .map(|[a, b, c, d]| format!("(span {a} {b} {c} {d})"))
                .collect::<Vec<_>>();
            let mask = if masks.len() == 1 {
                masks.pop().unwrap()
            } else {
                format!("(min\n    {})", masks.join("\n    "))
            };
            writeln!(src, "(def {name} (map-art {mask}))").unwrap();
            paint =
                format!("(select {name} (vec (/ {r} 255) (/ {g} 255) (/ {b} 255))\n    {paint})");
        }
        writeln!(src, "(body artwork (shape blank) (attr color {paint}))").unwrap();
        Ok(src)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{multimaterial::MultiMaterialPart, spectrum::photo::PhotoGrid};

    fn grid() -> PhotoGrid {
        PhotoGrid {
            cols: 2,
            rows: 2,
            width_mm: 4.,
            height_mm: 4.,
            rgb: vec![[0, 144, 218], [226, 69, 133], [252, 227, 0], [255; 3]],
        }
    }

    #[test]
    fn upright_wall_and_cylinder_preserve_image_handedness_and_backing() {
        let grid = grid();
        for wall in [Wall::Flat, Wall::Cylinder { radius_mm: 10. }] {
            let src = grid
                .wrap_ink(&ArtOptions {
                    wall,
                    ..Default::default()
                })
                .unwrap();
            let part = MultiMaterialPart::from_ink_str(&src, "art", Path::new("."), None).unwrap();
            let read = |u: f64, z: f64, depth: f64| {
                let pos = match wall {
                    Wall::Flat => [u, depth - 1.5, z],
                    Wall::Cylinder { radius_mm: r } => {
                        [(r - depth) * (u / r).sin(), -(r - depth) * (u / r).cos(), z]
                    }
                };
                let off = part.zones[0].field.bed_offset();
                let p = std::array::from_fn(|i| pos[i] + off[i]);
                let mut hits = part.zones.iter().filter(|zone| zone.field.eval(p) < 0.);
                let rgb = hits.next().unwrap().color_rgb.unwrap();
                assert!(hits.next().is_none());
                rgb.map(|v| (v * 255.).round() as u8)
            };
            for (i, &rgb) in grid.rgb.iter().enumerate() {
                let u = (i % 2) as f64 * 2. - 1.;
                let z = 4. - (i / 2) as f64 * 2.;
                assert_eq!(read(u, z, 0.25), rgb);
                assert_eq!(read(u, z, 1.6), [255; 3]);
            }
            assert_eq!(read(-1., 0.5, 0.25), [255; 3]);
            if matches!(wall, Wall::Cylinder { .. }) {
                assert_eq!(read(31.4, 4., 0.25), [255; 3]);
            }
        }
    }

    #[test]
    fn reject_clipped_or_too_thin_inlays() {
        let mut grid = grid();
        let cylinder = ArtOptions {
            wall: Wall::Cylinder { radius_mm: 4. },
            ..Default::default()
        };
        grid.width_mm = 24.;
        assert!(grid.wrap_ink(&cylinder).is_err());
        grid.width_mm = 3.;
        assert!(grid.wrap_ink(&cylinder).is_err());
        assert!(
            grid.wrap_ink(&ArtOptions {
                depth_mm: 2.,
                ..Default::default()
            })
            .is_err()
        );
        grid.rgb.pop();
        assert!(grid.wrap_ink(&ArtOptions::default()).is_err());
    }
}
