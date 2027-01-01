mod field;
mod field_iso;
mod geom;
mod hidden;
mod iso;
mod solve;

pub(crate) use field::MedialGraph;
pub use field::SliceField2D;
pub use geom::{
    hypot2, loop_perimeter, point_in_loop, point_to_segment_distance, shoelace_area,
    signed_turn_rad, turn_angle_rad,
};
pub(crate) use geom::{union_join, union_root};
pub use iso::extract_iso_contours;

/// A closed 2D iso-contour loop extracted directly from an SDF slice at `z`.
#[derive(Clone, Debug)]
pub struct ContourLoop {
    /// Ordered 2D points in bed coordinates (mm). Closed implicitly (`last -> first`).
    pub pts: Vec<[f64; 2]>,
    /// True at indices detected as sharp mechanical corners by 2D QEF tangent intersection.
    pub corners: Vec<bool>,
    /// Signed shoelace area (mm^2): positive = outer boundary (CCW), negative = internal hole (CW).
    pub signed_area: f64,
    /// Total perimeter length (mm).
    pub perimeter: f64,
    /// Iso-level `d` such that `d_2d(x, y) == d` on this contour.
    pub iso_level: f64,
}

impl ContourLoop {
    #[inline]
    pub fn is_hole(&self) -> bool {
        self.signed_area < 0.0
    }

    pub fn bbox(&self) -> ([f64; 2], [f64; 2]) {
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for &p in &self.pts {
            lo[0] = lo[0].min(p[0]);
            lo[1] = lo[1].min(p[1]);
            hi[0] = hi[0].max(p[0]);
            hi[1] = hi[1].max(p[1]);
        }
        (lo, hi)
    }

    pub fn centroid(&self) -> [f64; 2] {
        if self.pts.is_empty() {
            return [0.0, 0.0];
        }
        let mut sx = 0.0;
        let mut sy = 0.0;
        for &p in &self.pts {
            sx += p[0];
            sy += p[1];
        }
        let inv = 1.0 / self.pts.len() as f64;
        [sx * inv, sy * inv]
    }
}
