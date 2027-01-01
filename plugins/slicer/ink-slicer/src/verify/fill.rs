//! Hold skin and infill to its local material budget in the plan. A whole-job
//! extrusion total cannot distinguish a skipped line from a retraced neighbour.
use crate::contour::hypot2;
use crate::plan::{LayerPlan, PathRole, PathSegment, PrintPlan};
use crate::profile::{bead_cross_section_area_mm2, bead_solid_spacing_mm};
use crate::program::reader::{Move, Program};
use std::collections::HashMap;

/// Local difference in nominal volume, measured along fill centre lines
/// within a disc on the given layer. A negative value indicates a deficit.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FillMismatch {
    pub layer: usize,
    pub bed_mm: [f64; 3],
    pub radius_mm: f64,
    pub delta_mm3: f64,
}

impl FillMismatch {
    pub(super) fn diagnosis(&self) -> String {
        let kind = if self.delta_mm3 < 0. {
            "gap"
        } else {
            "excess (possible double deposit)"
        };
        let [x, y, z] = self.bed_mm;
        format!(
            "{} {kind} on layer {} at X{x:.4} Y{y:.4} Z{z:.4} mm",
            super::reason::FILL,
            self.layer
        )
    }
}

type Witnesses = [Option<([f64; 2], f64)>; 2];

fn skin(role: PathRole) -> bool {
    matches!(
        role,
        PathRole::BottomSkin | PathRole::InternalSolid | PathRole::TopSkin
    )
}

struct Stroke {
    a: [f64; 2],
    b: [f64; 2],
    // Signed volume per unit length: emitted positive, planned negative.
    area: f64,
}

impl Stroke {
    // Integrate only the portion of the stroke inside a disc about p.
    fn volume(&self, p: [f64; 2], radius: f64) -> f64 {
        let len = hypot2(self.a, self.b);
        let (dx, dy) = ((self.b[0] - self.a[0]) / len, (self.b[1] - self.a[1]) / len);
        let (x, y) = (p[0] - self.a[0], p[1] - self.a[1]);
        let along = x * dx + y * dy;
        let across = x * dy - y * dx;
        let half = (radius * radius - across * across).max(0.).sqrt();
        ((along + half).min(len) - (along - half).max(0.)).max(0.) * self.area
    }

    fn probes(&self, pitch: f64) -> impl Iterator<Item = [f64; 2]> {
        let n = (hypot2(self.a, self.b) / pitch).ceil().clamp(1., 20000.) as usize | 1;
        (0..n).map(move |i| {
            // Start at the midpoint so a missing run gets an interior witness.
            let t = (((i + n / 2) % n) as f64 + 0.5) / n as f64;
            std::array::from_fn(|k| self.a[k] + (self.b[k] - self.a[k]) * t)
        })
    }
}

fn compare(strokes: &[Stroke], pitch: f64, h: f64) -> Witnesses {
    // Each point of the stroke lies within half a pitch of an indexed probe.
    // A disc of that radius can only meet strokes in the surrounding cells.
    let cell = |[x, y]: [f64; 2]| ((x / pitch).floor() as i64, (y / pitch).floor() as i64);
    let mut grid = HashMap::<_, Vec<usize>>::new();
    for (i, s) in strokes.iter().enumerate() {
        for p in s.probes(pitch) {
            let ids = grid.entry(cell(p)).or_default();
            if ids.last() != Some(&i) {
                ids.push(i);
            }
        }
    }
    let mut found = [None, None];
    let mut ids = vec![];
    for s in strokes {
        for p in s.probes(pitch) {
            let (x, y) = cell(p);
            ids.clear();
            for i in x - 1..=x + 1 {
                for j in y - 1..=y + 1 {
                    if let Some(v) = grid.get(&(i, j)) {
                        ids.extend_from_slice(v);
                    }
                }
            }
            ids.sort_unstable();
            ids.dedup();
            let delta: f64 = ids.iter().map(|&i| strokes[i].volume(p, pitch / 2.)).sum();
            // A line through the centre contributes pitch * (pitch * h).
            // Require at least half a line missing or extra within the disc.
            if delta.abs() >= 0.5 * pitch * pitch * h {
                found[usize::from(delta > 0.)].get_or_insert((p, delta));
                if found.iter().all(Option::is_some) {
                    return found;
                }
            }
        }
    }
    found
}

fn check_layer(
    layer: &LayerPlan,
    moves: &[&Move],
    pitch: f64,
    fil: f64,
    include: fn(PathRole) -> bool,
) -> Witnesses {
    let h = layer.layer_height_mm;
    let segments = layer
        .paths
        .iter()
        .filter(|p| include(p.role))
        .flat_map(|p| &p.segments)
        .filter_map(|s| match *s {
            PathSegment::Travel { .. } => None,
            PathSegment::Line { width_mm, .. } | PathSegment::Arc { width_mm, .. } => {
                Some((s, bead_cross_section_area_mm2(width_mm, h)))
            }
        });
    let xy = |p: [f64; 3]| [p[0], p[1]];
    // Normally every straight segment survives, up to XY and E rounding.
    // Only build a spatial index for a layer where that cannot prove agreement.
    let mut actual = moves.iter();
    if segments.clone().all(|(s, area)| {
        actual.next().is_some_and(|m| {
            matches!(s, PathSegment::Line { .. })
                && m.arc.is_none()
                && hypot2(s.start(), xy(m.from)) < 0.0001
                && hypot2(s.end(), xy(m.to)) < 0.0001
                && (m.e - m.length() * area / fil).abs() <= 0.0000051
        })
    }) && actual.next().is_none()
    {
        return [None, None];
    }
    let mut strokes = vec![];
    let mut push = |a, b, area| {
        if hypot2(a, b) > 1e-9 {
            strokes.push(Stroke { a, b, area });
        }
    };
    for (s, area) in segments {
        if matches!(s, PathSegment::Arc { .. }) {
            let len = s.length_mm();
            let n = (len / (pitch / 4.)).ceil().clamp(1., 20000.) as usize;
            let mut a = s.start();
            for i in 1..=n {
                let b = s.point_along(len * i as f64 / n as f64);
                push(a, b, -area);
                a = b;
            }
        } else {
            push(s.start(), s.end(), -area);
        }
    }
    for m in moves {
        let area = m.e * fil / m.length();
        if m.arc.is_some() {
            for pair in m.polyline(pitch / 4.).windows(2) {
                push(xy(pair[0]), xy(pair[1]), area);
            }
        } else {
            push(xy(m.from), xy(m.to), area);
        }
    }
    compare(&strokes, pitch, h)
}

pub(super) fn check(trace: &Program, plan: &PrintPlan) -> Vec<FillMismatch> {
    let fil = plan.material.filament_area_mm2() / plan.motion_quality.filament_flow_ratio;
    // A recipe may splice a dense region into sparse infill on the same
    // layer. Use the actual planned paths, never a global density threshold.
    let mut moves = trace
        .planar_moves()
        .iter()
        .filter(|m| {
            m.feature
                .is_some_and(|role| skin(role) || role == PathRole::Infill)
                && m.extrudes()
        })
        .peekable();
    let mut failures = vec![];
    let mut skins = vec![];
    let mut infill = vec![];
    for layer in &plan.layers {
        let z = layer.z_gcode_mm;
        skins.clear();
        infill.clear();
        while let Some(m) = moves.next_if(|m| m.to[2] <= z + 0.0001) {
            if (m.to[2] - z).abs() <= 0.0001 {
                if m.feature == Some(PathRole::Infill) {
                    infill.push(m);
                } else {
                    skins.push(m);
                }
            }
        }
        let settings = plan.settings.for_layer(layer.index);
        let mut inspect = |moves: &[&Move], width, include: fn(PathRole) -> bool| {
            let pitch = bead_solid_spacing_mm(width, layer.layer_height_mm);
            for ([x, y], delta_mm3) in check_layer(layer, moves, pitch, fil, include)
                .into_iter()
                .flatten()
            {
                if !failures
                    .iter()
                    .any(|hit: &FillMismatch| hit.delta_mm3.signum() == delta_mm3.signum())
                {
                    failures.push(FillMismatch {
                        layer: layer.index,
                        bed_mm: [x, y, z],
                        radius_mm: pitch / 2.,
                        delta_mm3,
                    });
                }
            }
        };
        inspect(&skins, settings.skin_width_mm, skin);
        inspect(&infill, settings.infill_width_mm, |r| r == PathRole::Infill);
        if !failures.is_empty() {
            break;
        }
    }
    failures
}
