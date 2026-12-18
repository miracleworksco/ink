use ink_viewport::{CameraPose, Image};

#[derive(Clone, Debug)]
pub struct Png {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Captured {
    pub rgba: Rgba,
    pub camera: Option<CameraPose>,
}

impl From<Png> for ink_agent::viewer_mcp::Snapshot {
    fn from(p: Png) -> Self {
        Self { png: p.bytes, width: p.width, height: p.height }
    }
}

impl From<Image> for Rgba {
    fn from(img: Image) -> Rgba {
        Rgba { width: img.width, height: img.height, pixels: img.rgba }
    }
}

impl Rgba {
    pub fn fit_within(self, width: Option<u32>, height: Option<u32>) -> Result<Rgba, String> {
        let (w, h) = (self.width.max(1) as f64, self.height.max(1) as f64);
        let k = [width.map(|m| m.max(1) as f64 / w), height.map(|m| m.max(1) as f64 / h)].into_iter().flatten().fold(1.0, f64::min);
        if k >= 1.0 {
            return Ok(self);
        }
        let (nw, nh) = (((w * k).round() as u32).max(1), ((h * k).round() as u32).max(1));
        let img = image::RgbaImage::from_raw(self.width, self.height, self.pixels).ok_or("the picture's pixels are not width × height")?;
        let small = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle);
        Ok(Rgba { width: nw, height: nh, pixels: small.into_raw() })
    }

    pub fn png(&self) -> Result<Png, String> {
        let (width, height) = (self.width, self.height);
        let mut bytes = Vec::new();
        image::write_buffer_with_format(&mut std::io::Cursor::new(&mut bytes), &self.pixels, width, height, image::ExtendedColorType::Rgba8, image::ImageFormat::Png)
            .map_err(|e| format!("encoding the PNG: {e}"))?;
        Ok(Png { bytes, width, height })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32) -> Rgba {
        Rgba { width: w, height: h, pixels: vec![128; (4 * w * h) as usize] }
    }

    #[test]
    fn a_snapshot_is_made_smaller_to_fit_its_shape_kept_never_larger() {
        let size = |r: Rgba| (r.width, r.height, r.pixels.len());
        assert_eq!(size(picture(800, 400).fit_within(Some(200), None).unwrap()), (200, 100, 200 * 100 * 4), "the width asked, the height follows");
        assert_eq!(size(picture(800, 400).fit_within(None, Some(100)).unwrap()), (200, 100, 200 * 100 * 4));
        assert_eq!(size(picture(800, 400).fit_within(Some(400), Some(100)).unwrap()), (200, 100, 200 * 100 * 4), "within both");
        assert_eq!(size(picture(800, 400).fit_within(Some(4000), Some(4000)).unwrap()), (800, 400, 800 * 400 * 4), "never larger");
        assert_eq!(size(picture(800, 400).fit_within(None, None).unwrap()), (800, 400, 800 * 400 * 4));
        assert_eq!(size(picture(800, 2).fit_within(Some(10), None).unwrap()), (10, 1, 10 * 4), "a side is never 0");
        let png = picture(800, 400).fit_within(Some(64), None).unwrap().png().unwrap();
        assert_eq!((png.width, png.height, &png.bytes[1..4]), (64, 32, &b"PNG"[..]));
    }
}
