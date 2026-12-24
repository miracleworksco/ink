mod contour;
mod footprint;
mod layers;
mod solid;

#[cfg(test)]
mod tests;

use footprint::{Grid, footprint};
use ink_core::V3;
use ink_core::v3::norm;
use layers::layers;
use serde::Serialize;
use solid::{clusters, weld};

use super::analysis::Mesh;

/// A flat underside faces down within this (`n_z < -FLAT`).
const FLAT: f64 = 0.95;
/// mm above the bed a lifted flat face is looked for.
const LIFT_BAND: f64 = 3.0;
const MAX_CELLS: usize = 50_000_000;
/// mm: a nanometre keeps half a layer and a quarter step nonzero, where a subnormal rounds to 0.
const MIN_LENGTH: f64 = 1e-6;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct PrintCheckOpts {
    /// Layer height, mm.
    pub layer_h: f64,
    /// Steepest overhang printed without support, degrees from vertical.
    pub max_angle_deg: f64,
    /// Bead width, mm.
    pub nozzle_w: f64,
    /// Longest flat ceiling strung from wall to wall, mm.
    pub max_bridge: f64,
}

impl Default for PrintCheckOpts {
    fn default() -> Self {
        PrintCheckOpts { layer_h: 0.2, max_angle_deg: 45.0, nozzle_w: 0.4, max_bridge: 15.0 }
    }
}

impl PrintCheckOpts {
    pub fn invalid(&self) -> Option<String> {
        let length = |x: f64| x >= MIN_LENGTH && x.is_finite();
        if !length(self.layer_h) {
            Some(format!("layer height {} mm is not a length of at least {MIN_LENGTH} mm", self.layer_h))
        } else if !length(self.nozzle_w) {
            Some(format!("bead width {} mm is not a length of at least {MIN_LENGTH} mm", self.nozzle_w))
        } else if !(self.max_angle_deg > 0.0 && self.max_angle_deg < 90.0) {
            Some(format!("overhang limit {}° is not between 0° and 90°", self.max_angle_deg))
        } else if !(self.max_bridge >= 0.0 && self.max_bridge.is_finite()) {
            Some(format!("bridge limit {} mm is not a length", self.max_bridge))
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LiftedFace {
    pub z: f64,
    pub gap: f64,
    pub area: f64,
    pub centroid: V3,
}

#[derive(Clone, Debug, Serialize)]
pub struct OverhangCluster {
    pub area: f64,
    pub centroid: V3,
    pub steepest_deg: f64,
}

/// An overhang held at both ends: a flat ceiling strung from wall to wall.
#[derive(Clone, Debug, Serialize)]
pub struct Bridge {
    /// Its longest strand, in the direction that keeps that shortest, mm.
    pub span: f64,
    pub area: f64,
    pub centroid: V3,
}

#[derive(Clone, Debug, Serialize)]
pub struct FloatingIsland {
    pub z: f64,
    pub area: f64,
    pub centroid: [f64; 2],
}

#[derive(Clone, Debug, Serialize)]
pub struct FloatingRing {
    pub z: f64,
    pub center: [f64; 2],
    pub diameter: f64,
    pub unsupported_pct: f64,
}

/// Closed, edge-connected surfaces after exact welding. This is a screen for
/// separate pieces, not a test for intersecting or nested surfaces.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct PrintShells {
    pub outward: usize,
    pub inward: usize,
    /// A vertex on the second largest outward shell by enclosed volume.
    pub example: Option<V3>,
}

impl PrintShells {
    pub fn warning(&self) -> Option<String> {
        let [x, y, z] = self.example?;
        Some(format!("{} outward shells, possibly detached material. Check the piece at ({x:.3}, {y:.3}, {z:.3}) and join it if this should be one part.", self.outward))
    }
}

pub fn print_shells(mesh: &Mesh) -> Option<PrintShells> {
    weld(mesh).shells
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PrintReport {
    pub shells: Option<PrintShells>,
    pub z_min: f64,
    /// Flat underside area (mm²) at or below the first-layer slice plane (`z_min + 0.5 * layer_h`).
    pub bed_contact_area: f64,
    pub bed_footprint_area: f64,
    pub lifted_face: Option<LiftedFace>,
    /// Total overhanging area (mm²) by face angle alone, but for `bridges`.
    pub overhang_area: f64,
    /// Individually reported connected overhang clusters above the minimum cluster area.
    pub overhang_clusters: Vec<OverhangCluster>,
    /// Clusters that print as bridges, longest first: no issue. Telling one needs the model's field,
    /// so `check`, which reads a mesh alone, leaves them all in `overhang_clusters`.
    pub bridges: Vec<Bridge>,
    pub floating_islands: Vec<FloatingIsland>,
    pub floating_rings: Vec<FloatingRing>,
    pub unread: Option<String>,
}

impl PrintReport {
    pub fn has_issues(&self) -> bool {
        self.shells.is_none_or(|s| s.outward > 1)
            || self.lifted_face.is_some()
            || !self.overhang_clusters.is_empty()
            || !self.floating_islands.is_empty()
            || !self.floating_rings.is_empty()
            || self.unread.is_some()
    }

    pub fn summary_warnings(&self) -> Vec<String> {
        let mut w = vec![];
        if let Some(u) = &self.unread {
            w.push(format!("not checked: {u}"));
        }
        if let Some(l) = &self.lifted_face {
            w.push(format!(
                "lifted plate: a {:.1} mm² flat face {:.2} mm above the bed at ({:.1}, {:.1}) rests on {:.1} mm² of bed contact",
                l.area, l.gap, l.centroid[0], l.centroid[1], self.bed_contact_area
            ));
        }
        if let Some(c) = self.overhang_clusters.first() {
            w.push(format!(
                "overhang: {:.1} mm² leans past the limit; largest {:.1} mm² at ({:.1}, {:.1}, {:.1}), up to {:.0}° from vertical",
                self.overhang_area, c.area, c.centroid[0], c.centroid[1], c.centroid[2], c.steepest_deg
            ));
        }
        for i in &self.floating_islands {
            w.push(format!("floating island: {:.1} mm² starts in mid-air at z {:.2}, ({:.1}, {:.1})", i.area, i.z, i.centroid[0], i.centroid[1]));
        }
        for r in &self.floating_rings {
            w.push(format!(
                "floating ring: Ø{:.1} mm hole at ({:.1}, {:.1}) starts {:.0}% over air at z {:.2}; bridge it in steps",
                r.diameter, r.center[0], r.center[1], r.unsupported_pct, r.z
            ));
        }
        w.extend(self.loose());
        w
    }

    /// What only the mesh shows: that it could not be read, or is more than one piece.
    pub fn unmeasured(&self) -> Vec<String> {
        self.unread.iter().map(|u| format!("not checked: {u}")).chain(self.loose()).collect()
    }

    fn loose(&self) -> Option<String> {
        match self.shells {
            Some(shells) => shells.warning(),
            None if self.unread.is_none() => Some("Cannot count outward shells. Check for open, degenerate or nonmanifold surfaces and inconsistent winding.".into()),
            None => None,
        }
    }
}

pub fn is_overhang_face(normal: V3, tri_z_max: f64, z_min: f64, opts: &PrintCheckOpts) -> bool {
    let l = norm(normal);
    l > 0.0 && normal[2] / l < -opts.max_angle_deg.to_radians().sin() && tri_z_max > z_min + 0.5 * opts.layer_h
}

pub fn check(mesh: &Mesh, opts: &PrintCheckOpts) -> PrintReport {
    let o = *opts;
    if let Some(why) = o.invalid() {
        return PrintReport { unread: Some(why), ..Default::default() };
    }
    let s = weld(mesh);
    let (lo, hi) = s.bounds();
    if !lo[2].is_finite() {
        return PrintReport { shells: Some(PrintShells { outward: 0, inward: 0, example: None }), ..Default::default() };
    }
    let z_min = lo[2];
    let mut r = PrintReport { z_min, shells: s.shells, ..Default::default() };
    if !(0..3).all(|k| (hi[k] - lo[k]).is_finite()) {
        r.unread = Some("coordinates too far apart to measure".into());
        return r;
    }
    let bed = z_min + 0.5 * o.layer_h;
    let (mut lift, mut over) = (vec![], vec![]);
    for (i, t) in s.tris.iter().enumerate() {
        let (n, area, (zlo, zhi)) = (s.normal(t), s.area(t), s.z_range(t));
        let nz = n[2] / norm(n).max(f64::MIN_POSITIVE);
        if nz < -FLAT {
            r.bed_contact_area += s.area_below(t, bed);
            if zlo > bed && zhi <= z_min + LIFT_BAND {
                lift.push(i);
            }
        }
        if is_overhang_face(n, zhi, z_min, &o) {
            r.overhang_area += area;
            over.push(i);
        }
    }
    match footprint(&s, Grid::new(lo[1], hi[1], o.layer_h), MAX_CELLS) {
        Some(a) => r.bed_footprint_area = a.max(r.bed_contact_area),
        None => {
            r.bed_footprint_area = r.bed_contact_area;
            r.unread = Some(format!("{} triangles, past the {MAX_CELLS} the footprint is read from; lifted plates not read", s.tris.len()));
        }
    }

    let mut parent = vec![0; s.pts.len()];
    let faces = clusters(&s, &lift, &mut parent);
    if let Some(f) = faces.iter().max_by(|a, b| s.sum_area(a).total_cmp(&s.sum_area(b))) {
        let (area, c) = (s.sum_area(f), s.centroid(f));
        if area > 5.0 * r.bed_contact_area && r.bed_contact_area < 0.2 * r.bed_footprint_area {
            r.lifted_face = Some(LiftedFace { z: c[2], gap: c[2] - z_min, area, centroid: c });
        }
    }
    r.overhang_clusters = clusters(&s, &over, &mut parent)
        .iter()
        .map(|c| OverhangCluster {
            area: s.sum_area(c),
            centroid: s.centroid(c),
            steepest_deg: c.iter().map(|&i| (-s.normal(&s.tris[i])[2] / norm(s.normal(&s.tris[i]))).clamp(-1.0, 1.0).asin().to_degrees()).fold(0.0, f64::max),
        })
        .filter(|c| c.area >= o.nozzle_w * o.nozzle_w)
        .collect();
    r.overhang_clusters.sort_by(|a, b| b.area.total_cmp(&a.area));
    r.overhang_clusters.truncate(5);

    match layers(&s, z_min, hi[2], &o) {
        Ok(found) => (r.floating_islands, r.floating_rings) = found,
        Err(why) => r.unread = Some(r.unread.map_or(why.clone(), |u| format!("{u}; {why}"))),
    }
    r
}
