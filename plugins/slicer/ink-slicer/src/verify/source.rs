//! Require positive evidence in emitted model paths, independent of contour counts.
mod edge;
use crate::program::reader::{MoveRole, Program};
use crate::{PrintPlan, SdfField};
use edge::Edges;
use ink_core::eval::eval_point;
use ink_kernel::query::{Verdict, prove_empty_within};

pub(crate) fn diagnosis(label: &str) -> String {
    format!("{label}: {}", super::gate::reason::SOURCE)
}

#[derive(Default)]
pub(crate) struct Coverage {
    pub missing: Vec<String>,
    pub undecided: usize,
    pub attached_edge_mm: Option<[f64; 3]>,
}

/// A shallow side detail can be narrower than the inset of its wall.
/// Probe the nominal cross-section reconstructed from emitted E, never
/// extending vertically or accepting a neighbouring operand's centerline.
pub(crate) fn witnesses(
    region: &crate::sdf::SourceRegion,
    field: &SdfField,
    p: ink_core::V3,
    [dx, dy]: [f64; 2],
    radius: f64,
) -> bool {
    if !(0..3).all(|k| p[k] >= region.lo[k] && p[k] <= region.hi[k]) {
        return false;
    }
    let inside = |t: &ink_core::tape::Tape, q| {
        let d = eval_point(t, field.ctx(), q);
        d.is_finite() && d < 0.
    };
    if inside(&region.tape, p) {
        return true;
    }
    let Some(raw) = &region.unmasked else {
        return false;
    };
    let len = dx.hypot(dy);
    if len == 0. || !radius.is_finite() || !inside(raw, p) {
        return false;
    }
    // Stay inside the nominal edge by more than the XYZ word rounding.
    let reach = (radius - 0.001).max(0.) / len;
    [reach, -reach, 0.5 * reach, -0.5 * reach]
        .into_iter()
        .any(|t| inside(&region.tape, [p[0] - t * dy, p[1] + t * dx, p[2]]))
}

pub(crate) fn check(trace: &Program, sdf: &SdfField, plan: &PrintPlan) -> Coverage {
    // The polyline sampler caps its output. Never silently skip verification of an
    // oversize move (including malformed arcs).
    if trace.moves.iter().any(|m| {
        model_move(m)
            && (!m.length().is_finite() || m.length() > 20_000. * plan.machine.nozzle_diameter_mm)
    }) {
        return Coverage {
            missing: vec!["invalid move exceeds source sampling limit".into()],
            ..Default::default()
        };
    }
    let mut undecided = 0;
    let mut pending: Vec<_> = sdf.regions.iter().collect();
    for m in &trace.moves {
        if pending.is_empty() {
            break;
        }
        if !model_move(m) {
            continue;
        }
        // Map the emitted nozzle height back to the same model section, even
        // for adaptive layers. XYZ words are rounded at serialization.
        let i = plan
            .layers
            .partition_point(|l| l.z_gcode_mm < m.to[2] - 0.00051);
        let Some(layer) = plan.layers.get(i) else {
            continue;
        };
        if (layer.z_gcode_mm - m.to[2]).abs() > 0.00051 {
            continue;
        }
        let z = layer.z_sample_mm - plan.bed_offset_mm[2];
        let area = m.e * plan.material.filament_area_mm2()
            / (m.length() * plan.motion_quality.filament_flow_ratio);
        let radius = 0.5 * crate::profile::bead_width_from_area(layer.layer_height_mm, area);
        let mut samples = None;
        pending.retain(|r| {
            if z < r.lo[2]
                || z > r.hi[2]
                || (m.arc.is_none()
                    && (0..2).any(|k| {
                        m.from[k].max(m.to[k]) - plan.bed_offset_mm[k] < r.lo[k]
                            || m.from[k].min(m.to[k]) - plan.bed_offset_mm[k] > r.hi[k]
                    }))
            {
                return true;
            }
            let points =
                samples.get_or_insert_with(|| m.polyline(plan.machine.nozzle_diameter_mm / 2.));
            !points.iter().any(|&[x, y, _]| {
                let p = [x - plan.bed_offset_mm[0], y - plan.bed_offset_mm[1], z];
                let tangent = if m.arc.is_some() {
                    [m.center[1] - y, x - m.center[0]]
                } else {
                    [m.to[0] - m.from[0], m.to[1] - m.from[1]]
                };
                witnesses(r, sdf, p, tangent, radius)
            })
        });
    }
    // An unprinted clipped branch is only an obligation if Ink can
    // demonstrate surviving interior. A bounding box alone is insufficient.
    let mut failures: Vec<_> = pending
        .into_iter()
        .filter(|r| {
            // Zero-thickness sheets can constrain support clearance, but
            // have no material to deposit, even when explicitly authored.
            let bounds = std::array::from_fn(|i| ink_core::interval::I::new(r.lo[i], r.hi[i]));
            if ink_core::eval::eval_interval(&r.tape, sdf.ctx(), bounds, None).lo >= 0. {
                return false;
            }
            !r.clipped || solid_witness(&r.tape, sdf.ctx(), r.lo, r.hi, &mut undecided).is_some()
        })
        .map(|r| r.label.clone())
        .collect();
    let mut edges = Edges {
        trace,
        sdf,
        plan,
        example: None,
        undecided,
    };
    if failures.is_empty()
        && let Some(p) = uncovered_projection(&mut edges)
    {
        failures.push(format!(
            "{} near model XYZ ({:.3}, {:.3}, {:.3}) mm",
            sdf.name, p[0], p[1], p[2]
        ));
    }
    Coverage {
        missing: failures,
        undecided: edges.undecided,
        attached_edge_mm: edges.example,
    }
}

/// An unresolved interval isn't empty. Try point enclosures in the unresolved
/// cell and across the search box, then count every remaining uncertainty.
pub(crate) fn solid_witness(
    tape: &std::sync::Arc<ink_core::tape::Tape>,
    ctx: &ink_core::eval::Ctx,
    lo: ink_core::V3,
    hi: ink_core::V3,
    undecided: &mut usize,
) -> Option<ink_core::V3> {
    use ink_core::{eval::eval_interval, interval::I};
    match prove_empty_within(tape, None, ctx, lo, hi, None, 5e-4, 0., 256).verdict {
        Verdict::Proven => None,
        Verdict::Disproven { witness, .. } => Some(witness),
        Verdict::Unknown { cell, .. } => {
            for [a, b] in cell.into_iter().chain([[lo, hi]]) {
                for n in 0..9 {
                    let p = std::array::from_fn(|k| {
                        if n == 8 {
                            a[k].midpoint(b[k])
                        } else if n & (1 << k) == 0 {
                            a[k]
                        } else {
                            b[k]
                        }
                    });
                    if eval_interval(tape, ctx, p.map(I::point), None).hi < 0. {
                        return Some(p);
                    }
                }
            }
            *undecided += 1;
            None
        }
    }
}

fn model_move(m: &crate::program::reader::Move) -> bool {
    m.role == MoveRole::Other
        && m.extrudes()
        && !m.wipe
        && !m.dry_wipe
        && (m.arc.is_some() || m.from[..2] != m.to[..2])
}

/// Search the original field in columns unreachable by the emitted model
/// strokes. Each of three orthogonal views keeps the first and last depth
/// reached by the deposited paths. A hollow shell covers the
/// projection of its interior, so sparse infill does not require solid fill.
/// No graph decomposition or planned contour is used here.
fn uncovered_projection(edges: &mut Edges<'_>) -> Option<[f64; 3]> {
    let (trace, sdf, plan) = (edges.trace, edges.sdf, edges.plan);
    let settings = &plan.settings;
    let walls_only =
        settings.bottom_skin_thickness_mm <= 0. && settings.top_skin_thickness_mm <= 0.;
    let (a, b) = sdf.bed_bounds();
    let (lo, hi) = (sdf.to_model(a), sdf.to_model(b));
    // Bound memory even for large custom machines. Each visited cell and
    // its eight neighbors are excluded from the search. A point along a
    // stroke is at most half a pitch from a sample, leaving at least half
    // a pitch for the bead itself.
    let pitch = [
        plan.machine.nozzle_diameter_mm,
        settings.outer_wall_width_mm,
        settings.inner_wall_width_mm,
        settings.skin_width_mm,
        settings.infill_width_mm,
        settings.initial_layer_line_width_mm.unwrap_or_default(),
        settings.internal_solid_width_mm.unwrap_or_default(),
        (hi[0] - lo[0]) / 1024.,
        (hi[1] - lo[1]) / 1024.,
        (hi[2] - lo[2]) / 1024.,
    ]
    .into_iter()
    .fold(0., f64::max);

    let dims: [usize; 3] =
        std::array::from_fn(|k| (((hi[k] - lo[k]) / pitch).ceil() as usize).max(1));
    let empty = [u16::MAX, 0];
    let mut grids = [[0, 1, 2], [0, 2, 1], [1, 2, 0]]
        .map(|axes @ [u, v, _]| (axes, vec![empty; dims[u] * dims[v]]));
    // Preserve interior gaps hidden between the near and far surfaces.
    // Pack a column into one word, coarsening only Z on tall parts.
    let dz = pitch.max((hi[2] - lo[2]) / 128.);
    let mut columns = vec![0u128; dims[0] * dims[1]];
    for m in trace.moves.iter().filter(|m| model_move(m)) {
        for p in m.polyline(pitch) {
            let cell: [usize; 3] = std::array::from_fn(|k| {
                (((p[k] - plan.bed_offset_mm[k] - lo[k]) / pitch).floor() as usize).min(dims[k] - 1)
            });
            let z = ((p[2] - plan.bed_offset_mm[2] - lo[2]) / dz).floor() as usize;
            columns[cell[1] * dims[0] + cell[0]] |= 1u128 << z.min(127);
            for ([u, v, w], depths) in &mut grids {
                let d = cell[*w] as u16;
                let range = &mut depths[cell[*v] * dims[*u] + cell[*u]];
                range[0] = range[0].min(d);
                range[1] = range[1].max(d);
            }
        }
    }
    for ([u, v, w], depths) in grids {
        // An open shell has no obligation to fill its footprint.
        if walls_only && w == 2 {
            continue;
        }
        let (nx, ny) = (dims[u], dims[v]);
        if let Some(witness) = edges.rows(ny, |edges, y| {
            // Expand by one neighboring cell in all three dimensions,
            // including along depth. Group equal spans into long queries.
            let envelope = |x: usize| {
                let mut range = empty;
                for j in y.saturating_sub(1)..=(y + 1).min(ny - 1) {
                    for &[a, b] in
                        &depths[j * nx + x.saturating_sub(1)..=j * nx + (x + 1).min(nx - 1)]
                    {
                        range[0] = range[0].min(a);
                        range[1] = range[1].max(b);
                    }
                }
                range
            };
            let mut x = 0;
            while x < nx {
                let start = x;
                let range = envelope(x);
                x += 1;
                while x < nx && envelope(x) == range {
                    x += 1;
                }
                let [near, far] = if range == empty {
                    [dims[w], dims[w]]
                } else {
                    [range[0].saturating_sub(1) as usize, range[1] as usize + 2]
                };
                for (front, back) in [(0, near), (far, dims[w])] {
                    if front >= back {
                        continue;
                    }
                    let (mut from, mut to) = (lo, hi);
                    for (axis, first, end) in [(u, start, x), (v, y, y + 1), (w, front, back)] {
                        from[axis] += first as f64 * pitch;
                        to[axis] = hi[axis].min(lo[axis] + end as f64 * pitch);
                    }
                    if let Some(witness) = edges.missing(from, to) {
                        return Some(witness);
                    }
                }
            }
            None
        }) {
            return Some(witness);
        }
    }
    if walls_only {
        return None;
    }
    enclosed_surface(edges, &columns, dims[0], lo, hi, pitch, dz)
}

/// In a deposition-free interior gap, solid alone could be sparse infill
/// and air alone a cavity. Evidence of both proves a source boundary in
/// the gap. Check only between deposited depths, leaving one cell of room
/// on each side for bead widths, layer height and path sampling.
fn enclosed_surface(
    edges: &mut Edges<'_>,
    columns: &[u128],
    nx: usize,
    lo: [f64; 3],
    hi: [f64; 3],
    pitch: f64,
    dz: f64,
) -> Option<[f64; 3]> {
    use ink_core::{eval::eval_interval, interval::I};
    let sdf = edges.sdf;
    let ny = columns.len() / nx;
    edges.rows(ny, |edges, y| {
        let envelope = |x: usize| {
            let mut bits = 0u128;
            for j in y.saturating_sub(1)..=(y + 1).min(ny - 1) {
                for &b in &columns[j * nx + x.saturating_sub(1)..=j * nx + (x + 1).min(nx - 1)] {
                    bits |= b;
                }
            }
            bits | (bits << 1) | (bits >> 1)
        };
        let mut x = 0;
        while x < nx {
            let start = x;
            let bits = envelope(x);
            x += 1;
            while x < nx && envelope(x) == bits {
                x += 1;
            }
            if bits == 0 {
                continue;
            }
            let mut gaps =
                !bits & (u128::MAX << bits.trailing_zeros()) & (u128::MAX >> bits.leading_zeros());
            while gaps != 0 {
                let a = gaps.trailing_zeros();
                let b = a + (gaps >> a).trailing_ones();
                gaps &= u128::MAX << b;
                let from = [
                    lo[0] + start as f64 * pitch,
                    lo[1] + y as f64 * pitch,
                    lo[2] + a as f64 * dz,
                ];
                let to = [
                    hi[0].min(lo[0] + x as f64 * pitch),
                    hi[1].min(lo[1] + (y + 1) as f64 * pitch),
                    lo[2] + b as f64 * dz,
                ];
                let range = eval_interval(
                    sdf.tape(),
                    sdf.ctx(),
                    std::array::from_fn(|i| I::new(from[i], to[i])),
                    None,
                );
                if range.lo >= 0. || range.hi <= 0. {
                    continue;
                }
                let air = [from, to, [from[0], from[1], to[2]], [to[0], to[1], from[2]]]
                    .into_iter()
                    .any(|p| eval_interval(sdf.tape(), sdf.ctx(), p.map(I::point), None).lo > 0.);
                if air && let Some(witness) = edges.missing(from, to) {
                    return Some(witness);
                }
            }
        }
        None
    })
}
