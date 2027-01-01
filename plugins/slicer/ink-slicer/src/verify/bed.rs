use crate::arc_fit::arc_sweep_angle;

#[inline]
pub(super) fn in_bed(p: [f64; 3], bed_origin: [f64; 2], bed: [f64; 3]) -> bool {
    const EPS: f64 = 1e-3;
    p[0] >= bed_origin[0] - EPS
        && p[0] <= bed_origin[0] + bed[0] + EPS
        && p[1] >= bed_origin[1] - EPS
        && p[1] <= bed_origin[1] + bed[1] + EPS
        && p[2] >= -EPS
        && p[2] <= bed[2] + EPS
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn commanded_axes_in_bed(
    nx: f64,
    ny: f64,
    nz: f64,
    has_x: bool,
    has_y: bool,
    has_z: bool,
    bed_origin: [f64; 2],
    bed: [f64; 3],
) -> bool {
    const EPS: f64 = 1e-3;
    let x_ok = !has_x || (nx >= bed_origin[0] - EPS && nx <= bed_origin[0] + bed[0] + EPS);
    let y_ok = !has_y || (ny >= bed_origin[1] - EPS && ny <= bed_origin[1] + bed[1] + EPS);
    let z_ok = !has_z || (nz >= -EPS && nz <= bed[2] + EPS);
    x_ok && y_ok && z_ok
}

/// Cardinal extrema on a directed circular sweep, shared by bed and deposition checks.
pub(super) fn arc_extrema(
    [x, y]: [f64; 2],
    [nx, ny]: [f64; 2],
    [cx, cy]: [f64; 2],
    r: f64,
    ccw: bool,
) -> impl Iterator<Item = [f64; 2]> {
    let a0 = (y - cy).atan2(x - cx);
    let a1 = (ny - cy).atan2(nx - cx);
    let sweep = arc_sweep_angle(a0, a1, ccw);
    (0..4).filter_map(move |k| {
        let th = k as f64 * std::f64::consts::FRAC_PI_2;
        let delta = if ccw {
            (th - a0).rem_euclid(std::f64::consts::TAU)
        } else {
            (a0 - th).rem_euclid(std::f64::consts::TAU)
        };
        (delta <= sweep + 1e-9).then(|| [cx + r * th.cos(), cy + r * th.sin()])
    })
}
