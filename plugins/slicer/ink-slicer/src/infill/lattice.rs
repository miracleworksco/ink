use super::FillSeg;
use super::segments::{
    clip_segment_to_predicate, marching_square_cell, project_box_uv, scan_row_intervals,
};
use crate::contour::hypot2;
use crate::profile::{DerivedSettings, bead_solid_spacing_mm, bead_width_from_area};
use std::f64::consts::TAU;
use std::sync::LazyLock;

// In a P x P cell, a horizontal section of dimensionless length L deposits
// L * P * bead_area. Divide by P² * layer_height to get the volume fraction.
// Integrate the actual polygonal sections over one Z period by midpoint quadrature.
// Keep the XY discretization in phase with the generator, including on small cells.
const CELL_STEPS: usize = 16;
const ISO: [f64; 5] = [0.0, 0.72, -0.72, 0.36, -0.36];
static SECTION_LENGTHS: LazyLock<[f64; 5]> = LazyLock::new(|| {
    const SLICES: usize = 128;
    let step = 1.0 / CELL_STEPS as f64;
    let mut lengths = [0.0; 5];
    for k in 0..SLICES {
        let (sz, cz) = (TAU * (k as f64 + 0.5) / SLICES as f64).sin_cos();
        let value = |i: usize, j: usize| {
            let (sx, cx) = (TAU * i as f64 * step).sin_cos();
            let (sy, cy) = (TAU * j as f64 * step).sin_cos();
            sx * cy + sy * cz + sz * cx
        };
        for i in 0..CELL_STEPS {
            for j in 0..CELL_STEPS {
                let v = [
                    value(i, j),
                    value(i + 1, j),
                    value(i + 1, j + 1),
                    value(i, j + 1),
                ];
                for (len, iso) in lengths.iter_mut().zip(ISO) {
                    let (segs, cnt) =
                        marching_square_cell(0., 0., step, step, v[0], v[1], v[2], v[3], iso);
                    for &(a, b) in &segs[..cnt] {
                        *len += hypot2(a, b) / SLICES as f64;
                    }
                }
            }
        }
    }
    lengths
});

// Share the target volume among the active sheets, accounting for their unequal lengths.
// Adding a sheet changes the width, never the requested local volume.
fn graded_width(settings: &DerivedSettings, volume_ratio: f64) -> f64 {
    let h = settings.layer_height_mm;
    let pitch = bead_solid_spacing_mm(settings.infill_width_mm, h);
    bead_width_from_area(h, h * pitch * volume_ratio)
}

/// Pure-math 3D Gyroid infill: `sin(kx)cos(ky) + sin(ky)cos(kz) + sin(kz)cos(kx) = iso`,
/// clipped directly to the SDF sparse interior, with secondary phase sheets & width boost
/// inside spatially graded density zones.
pub(super) fn generate_gyroid_segments<
    F: Fn([f64; 2]) -> bool,
    B: Fn([f64; 2], [f64; 2]) -> bool,
    M: Fn([f64; 2]) -> f64,
>(
    blo: [f64; 3],
    bhi: [f64; 3],
    z_bed: f64,
    settings: &DerivedSettings,
    is_sparse: &F,
    box_may_be_sparse: &B,
    local_mult: &M,
) -> Vec<FillSeg> {
    let pitch = bead_solid_spacing_mm(settings.infill_width_mm, settings.layer_height_mm);
    let period = SECTION_LENGTHS[0] * pitch / settings.infill_density;
    let k = TAU / period;
    let step = (period / CELL_STEPS as f64).min(0.90);

    let nx = (((bhi[0] - blo[0]) / step).ceil() as usize).max(1);
    let ny = (((bhi[1] - blo[1]) / step).ceil() as usize).max(1);

    let sin_kz = (k * z_bed).sin();
    let cos_kz = (k * z_bed).cos();

    // Precompute gyroid field on grid nodes (very cheap pure trig!).
    let gx_len = nx + 1;
    let gy_len = ny + 1;
    let mut g_vals = vec![0.0f64; gx_len * gy_len];
    let mut sin_x = vec![0.0f64; gx_len];
    let mut cos_x = vec![0.0f64; gx_len];
    for ix in 0..gx_len {
        let kx = k * (blo[0] + ix as f64 * step);
        sin_x[ix] = kx.sin();
        cos_x[ix] = kx.cos();
    }
    for iy in 0..gy_len {
        let ky = k * (blo[1] + iy as f64 * step);
        let sy = ky.sin();
        let cy = ky.cos();
        let row = iy * gx_len;
        for ix in 0..gx_len {
            g_vals[row + ix] = sin_x[ix] * cy + sy * cos_kz + sin_kz * cos_x[ix];
        }
    }

    let mut segs = Vec::new();
    for iy in 0..ny {
        let y0 = blo[1] + iy as f64 * step;
        let y1 = y0 + step;
        let row0 = iy * gx_len;
        let row1 = (iy + 1) * gx_len;
        for ix in 0..nx {
            let x0 = blo[0] + ix as f64 * step;
            let x1 = x0 + step;
            if !box_may_be_sparse([x0, y0], [x1, y1]) {
                continue;
            }
            let v00 = g_vals[row0 + ix];
            let v10 = g_vals[row0 + ix + 1];
            let v11 = g_vals[row1 + ix + 1];
            let v01 = g_vals[row1 + ix];
            let vmin = v00.min(v10).min(v11).min(v01);
            let vmax = v00.max(v10).max(v11).max(v01);

            let mid = [0.5 * (x0 + x1), 0.5 * (y0 + y1)];
            let mult = local_mult(mid);
            let count = mult.round() as usize;
            // Most cells contain no strand. Only ask the solid where a
            // sheet can actually cross this cell.
            if ISO[..count].iter().all(|&iso| iso < vmin || iso > vmax) {
                continue;
            }
            // Coarse reject: check center first; if outside, check if any corner is sparse.
            if !is_sparse(mid)
                && !is_sparse([x0, y0])
                && !is_sparse([x1, y0])
                && !is_sparse([x1, y1])
                && !is_sparse([x0, y1])
            {
                continue;
            }
            let length: f64 = SECTION_LENGTHS[..count].iter().sum();
            let width = graded_width(settings, mult * SECTION_LENGTHS[0] / length);

            for &iso in &ISO[..count] {
                if iso < vmin || iso > vmax {
                    continue;
                }
                let (cell_segs, cnt) =
                    marching_square_cell(x0, y0, x1, y1, v00, v10, v11, v01, iso);
                for &(a, b) in &cell_segs[..cnt] {
                    if let Some((ca, cb)) = clip_segment_to_predicate(a, b, is_sparse)
                        && hypot2(ca, cb) > 0.05
                    {
                        segs.push(FillSeg {
                            a: ca,
                            b: cb,
                            width,
                            graded: mult > 1.0,
                        });
                    }
                }
            }
        }
    }

    segs
}

/// Pure-math 3D Cubic infill: three mutually orthogonal tilted plane families whose
/// `[1, 1, 1]` diagonal aligns with `+Z`, intersected directly with the SDF sparse interior,
/// with interleaved half/quarter-pitch planes inside spatially graded density zones.
pub(super) fn generate_cubic_segments<F: Fn([f64; 2]) -> bool, M: Fn([f64; 2]) -> f64>(
    blo: [f64; 3],
    bhi: [f64; 3],
    z_bed: f64,
    graded: bool,
    settings: &DerivedSettings,
    is_sparse: &F,
    local_mult: &M,
) -> Vec<FillSeg> {
    // Each of the three families contributes 1 / horizontal pitch in line length
    // per unit XY area. The tilt affects the Z phase, not this horizontal pitch.
    let infill_width = settings.infill_width_mm;
    let pitch = bead_solid_spacing_mm(infill_width, settings.layer_height_mm);
    let spacing_2d = 3.0 * pitch / settings.infill_density;

    // Three orthonormal tilted plane normals (rotated cube standing on its [1,1,1] corner):
    let s23 = (2.0_f64 / 3.0).sqrt();
    let s13 = (1.0_f64 / 3.0).sqrt();
    let s16 = (1.0_f64 / 6.0).sqrt();
    let s12 = (0.5_f64).sqrt();
    let normals: [[f64; 3]; 3] = [[s23, 0.0, s13], [-s16, s12, s13], [-s16, -s12, s13]];

    let sample_step = (infill_width * 0.75).clamp(0.20, 0.45);
    let min_len = 0.25 * infill_width;
    let mut segs: Vec<FillSeg> = Vec::new();

    for n in normals {
        // On fixed z_bed: n_x * x + n_y * y = c - n_z * z_bed.
        // Normalize the 2D normal (n_x, n_y) whose length is sqrt(2/3).
        let n2_len = n[0].hypot(n[1]);
        let perp = [n[0] / n2_len, n[1] / n2_len];
        let dir = [-perp[1], perp[0]];

        let z_shift_2d = (n[2] * z_bed) / n2_len;
        let (u_min, u_max, v_min, v_max) = project_box_uv(blo, bhi, dir, perp);

        // Add nested half- and quarter-pitch planes, then a fifth at the largest boost.
        for (index, phase) in [0.0, 0.5, 0.25, 0.75, 0.125].into_iter().enumerate() {
            if !graded && index > 0 {
                break;
            }
            let active = |p| local_mult(p).round() as usize > index;
            let k_start = ((v_min + z_shift_2d) / spacing_2d - phase).floor() as i64 - 1;
            let k_end = ((v_max + z_shift_2d) / spacing_2d - phase).ceil() as i64 + 1;
            for k_idx in k_start..=k_end {
                let v = (k_idx as f64 + phase) * spacing_2d - z_shift_2d;
                if v < v_min - 1e-6 || v > v_max + 1e-6 {
                    continue;
                }
                let pred = |p: [f64; 2]| -> bool { is_sparse(p) && (index == 0 || active(p)) };
                scan_row_intervals(u_min, u_max, v, sample_step, dir, perp, &pred, |a, b| {
                    let len = hypot2(a, b);
                    if len < min_len {
                        return;
                    }
                    // A primary plane can cross an entire density zone. Integrate the
                    // multiplier along it instead of assigning one width from its midpoint.
                    let n = if graded {
                        (len / sample_step).ceil() as usize
                    } else {
                        1
                    };
                    let mut start = a;
                    for i in 1..=n {
                        let t = i as f64 / n as f64;
                        let end = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                        let mult =
                            local_mult([0.5 * (start[0] + end[0]), 0.5 * (start[1] + end[1])]);
                        let width = graded_width(settings, mult / mult.round());
                        if i > 1
                            && let Some(last) = segs.last_mut()
                            && last.width == width
                            && last.graded == (mult > 1.0)
                        {
                            last.b = end;
                        } else {
                            segs.push(FillSeg {
                                a: start,
                                b: end,
                                width,
                                graded: mult > 1.0,
                            });
                        }
                        start = end;
                    }
                });
            }
        }
    }

    segs
}
