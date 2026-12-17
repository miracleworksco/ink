//! The field's walls: which bodies take the wall law, and how the walls
//! that move do.

use super::*;

/// A flat plate's boundary layer's Reynolds number on its length past which
/// it is turbulent, in a quiet stream: 5e5 (Schlichting and Gersten,
/// Boundary-Layer Theory, 2017, ch. 15: 3.5e5 to 1e6 with the stream's
/// turbulence).
pub const BOUNDARY_TRANSITION: f64 = 5e5;

/// Estimated cell wall-unit size h+ above which a turbulent internal passage's
/// viscous sublayer is no longer resolved (first node y1+ ~ 12.5) and the wall
/// law is activated automatically (`turbulent`). Below this (e.g., 40 cells
/// across a pipe at Re 5300, h+ ~ 8.5) the plain no-slip wall resolves the
/// sublayer.
pub const INTERNAL_WALL_H_PLUS: f64 = 25.0;

/// Per body of fluid, why its walls take the wall law (`shader::wall_law`),
/// or None:
/// - A body open to a free stream (`Face::Free`) whose Reynolds number on the
///   length of its still walls along the stream exceeds `BOUNDARY_TRANSITION`
///   (5e5).
/// - An internal body fed through a port past pipe transition
///   (`inflow::TRANSITION`, Re 2300) whose estimated cell wall-unit size
///   `h+ = 2 h Re_tau / D` (with `Re_tau = 0.09 Re^0.88`) exceeds
///   `INTERNAL_WALL_H_PLUS` (25), where the viscous sublayer is not resolved.
///
/// `stream`: the free stream, and whether every body meets it (a refined
/// lattice's finest level, which meets it through the coarser ones); else
/// a body meets it where it meets a free face.
pub(crate) fn turbulent(s: &Setup, vox: &geometry::Voxels, sections: &[Section], port_bodies: &[Vec<usize>], nu: f64, stream: Option<(V3, bool)>) -> Vec<Treatment> {
    let h = s.h;
    let nb = vox.bodies.cells.len();
    let mut why: Vec<Treatment> = vec![
        Treatment {
            law: false,
            why: "it is not open to a turbulent free stream nor fed past internal wall-law resolution (laminar or pressure-driven internal flow): its walls take the no-slip wall"
                .into(),
            free: false,
            layer_cells: None
        };
        nb
    ];
    // a free stream: per body, the extent along it of where its still
    // walls' links meet the wall, and whether it meets a free face
    if let Some((u, open)) = stream.filter(|(u, _)| ink_core::v3::norm(*u) > 0.0) {
        let speed = ink_core::v3::norm(u);
        let e = u.map(|v| v / speed);
        let rec = &vox.rec;
        let mut span = vec![(f64::INFINITY, f64::NEG_INFINITY, false); nb];
        for r in 0..rec.len() {
            let id = rec.cell[r] as usize;
            let b = vox.bodies.label[id] as usize;
            if open || (1..d3q27::Q).any(|j| matches!(geometry::Link::from_code(rec.q[j][r]), geometry::Link::Free(_))) {
                span[b].2 = true;
            }
            // (a wall riding the stream grows no boundary layer: `rides`)
            if rec.wall_reach[r] != 0.0 {
                for j in (1..d3q27::Q).filter(|&j| rec.q[j][r] > 0.0 && !rec.rides(r, j)) {
                    let t = ink_core::v3::dot(vox.crossing(r, j, s.lo, h), e);
                    span[b].0 = span[b].0.min(t);
                    span[b].1 = span[b].1.max(t);
                }
            }
        }
        for (b, (lo, hi, free)) in span.into_iter().enumerate() {
            if free && hi >= lo {
                let len = hi - lo;
                let re = speed * len / nu;
                let law = re > BOUNDARY_TRANSITION;
                // (L / sqrt(Re))
                let delta = (len * nu / speed).sqrt();
                why[b] = Treatment {
                    free: true,
                    law,
                    why: format!(
                        "it is open to a free stream at Reynolds number {re:.3e} on its walls' length along the stream ({len:.4} mm), {} a boundary layer's transition ({BOUNDARY_TRANSITION:.0e}): its boundary layer is taken {}{}",
                        if law { "past" } else { "under" },
                        if law { "turbulent" } else { "laminar" },
                        if law { String::new() } else { format!(", its scale L / sqrt(Re) {delta:.3} mm, {:.2} cells", delta / h) }
                    ),
                    layer_cells: (!law).then_some(delta / h),
                };
            }
        }
    }
    // internal bodies fed by duct ports (Speed/Flow, not open to a slip or moving
    // box face as a wind tunnel is, matching `inflow.rs`): activate the wall law if
    // ANY qualifying turbulent port (Re > TRANSITION) has h+ > INTERNAL_WALL_H_PLUS.
    let moving: [bool; 6] = std::array::from_fn(|f| matches!(s.faces[f / 2][f % 2], Face::Moving(v) if ink_core::v3::norm(v) > 0.0));
    let mut best_turb: Vec<Option<(f64, f64, f64)>> = vec![None; nb];
    for (k, p) in s.ports.iter().enumerate() {
        let Some((area, diam)) = port_section(sections, h, k) else { continue };
        let u_bulk = match p.drive {
            Drive::Speed(v) => Some(v.abs()),
            Drive::Flow(q) => Some(q.abs() / area),
            Drive::Velocity(_) | Drive::Pressure(_) | Drive::Profile(_) => None,
        };
        let Some(u_bulk) = u_bulk.filter(|v| *v > 0.0 && v.is_finite()) else { continue };
        let open_face = (0..vox.rec.len()).filter(|&r| vox.rec.port[r] == k as u32 + 1).any(|r| {
            (1..d3q27::Q).any(|j| match geometry::Link::from_code(vox.rec.q[j][r]) {
                geometry::Link::Slip(_) => true,
                geometry::Link::Face(f) => moving[f],
                _ => false,
            })
        });
        if open_face {
            continue;
        }
        let re = u_bulk * diam / nu;
        if re <= inflow::TRANSITION {
            continue;
        }
        let re_tau = 0.09 * re.powf(0.88);
        let h_plus = 2.0 * h * re_tau / diam;
        for &b in port_bodies.get(k).into_iter().flatten() {
            if !why[b].free && best_turb[b].is_none_or(|(_, hp, _)| h_plus > hp) {
                best_turb[b] = Some((re, h_plus, diam));
            }
        }
    }
    for (b, info) in best_turb.into_iter().enumerate() {
        let Some((re, h_plus, diam)) = info else { continue };
        if h_plus > INTERNAL_WALL_H_PLUS {
            why[b] = Treatment {
                free: false,
                law: true,
                why: format!(
                    "it is an under-resolved turbulent internal passage (port Reynolds number {re:.3e} on diameter {diam:.4} mm, past {}, estimated cell h+ {h_plus:.1} > {INTERNAL_WALL_H_PLUS:.0}): its walls take the wall law",
                    inflow::TRANSITION
                ),
                layer_cells: None,
            };
        } else {
            why[b].why = format!(
                "it is a turbulent internal passage (port Reynolds number {re:.3e} on diameter {diam:.4} mm, estimated cell h+ {h_plus:.1} <= {INTERNAL_WALL_H_PLUS:.0}): its walls are resolved enough for the no-slip wall"
            );
        }
    }
    why
}

/// Whether a body's walls take the wall law, and why (`turbulent`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Treatment {
    pub(crate) law: bool,
    pub(crate) why: String,
    /// It is open to a free stream: its speed scale is the stream's, and
    /// its pressure differences follow from it (`solve` does not retime it
    /// by its density spread).
    pub(crate) free: bool,
    /// Its laminar boundary layer's scale, its walls' length over the root
    /// of its Reynolds number (L / sqrt(Re)), in cells; None where it takes
    /// the law (its first nodes' y+ says how the wall is resolved) or is not
    /// in a free stream.
    pub(crate) layer_cells: Option<f64>,
}

/// The wall law's warning per body that takes it (`turbulent`): which law,
/// where, why, and its known error.
pub(crate) fn law_warnings(vox: &geometry::Voxels, law: &[Treatment], port_bodies: &[Vec<usize>], s: &Setup) -> Vec<String> {
    law.iter()
        .enumerate()
        .filter_map(|(b, w)| {
            let why = w.law.then_some(&w.why)?;
            let (nodes, walls) = law_nodes(vox, b);
            let ports: Vec<String> = (0..port_bodies.len()).filter(|&k| port_bodies[k].contains(&b)).map(|k| format!("'{}'", s.ports[k].name)).collect();
            let body = if ports.is_empty() { "the body of fluid".to_string() } else { format!("the body of fluid meeting {}", ports.join(", ")) };
            Some(format!(
                "a wall model was applied: {body} took {WALL_LAW} at {nodes} of its {walls} wall nodes (the rest, a gap one node \
                 across or a port's edge, the plain wall), since {why}. Its friction is the law's turbulent friction where its \
                 first nodes are past the viscous sublayer (y+ over about 5): a boundary layer that is laminar there (on a body in a \
                 free stream, up to a flat plate's transition near Re_x 5e5) is given too much friction"
            ))
        })
        .chain(law.iter().filter_map(|w| {
            let c = w.layer_cells.filter(|c| *c < 1.0)?;
            Some(format!(
                "the drag of a body in the free stream depends on where it sits among the cells: its laminar boundary layer's \
                 scale, its length over the root of its Reynolds number, is {c:.2} of a cell, so where the layer separates \
                 follows the staircase of its wall. Measured: a sphere at Reynolds 1e4, 32 cells across (0.32 of a cell), read \
                 Cd 0.360 to 0.468 as it was moved half a cell among them; with a level of half those cells round its walls \
                 (0.64 of a cell; a refined flow under 8 levels adds one where a solid's layer is under a cell) 0.371 to 0.409; at \
                 Reynolds 1e3, 24 across (0.76), +-1.9%, with the level +-1.3%. Finer cells at its walls (`res`, `levels`) bring the scale past a cell; until then take \
                 its drag with that spread"
            ))
        }))
        .collect()
}

/// Body `b`'s wall nodes that take the wall law, and its wall nodes.
pub(crate) fn law_nodes(vox: &geometry::Voxels, b: usize) -> (usize, usize) {
    let rec = &vox.rec;
    let mine = |r: &usize| vox.bodies.label[rec.cell[*r] as usize] as usize == b && rec.wall_reach[*r] != 0.0;
    let walls = (0..rec.len()).filter(mine).count();
    let nodes = (0..rec.len()).filter(mine).filter(|&r| rec.law.get(r).is_some_and(|l| l.is_some())).count();
    (nodes, walls)
}

/// Per record, per link the motion its wall takes (`geometry::Records::
/// wall_motion`): the first motion (`WallMotion`, 1-based; 0 still) whose
/// region holds the link's own crossing, so a node between two moving walls
/// (a rail riding the stream and a spinning wheel) moves each link with
/// its own wall (one motion a node, its nearest held crossing's, closed
/// the other's links as a still wall's, and counted their force as a
/// body's), and a node between a spinning wheel and a still plank, a cell
/// apart, moves the wheel's links alone (moving the plank's too, a derby
/// car's rolling wheels on 2 mm cells diverged); and the motions as the
/// kernels take them (`geometry::Records::motions`, riding the stream
/// where `stream` is given and they do: `rides`). Empty when no wall
/// moves.
///
/// Refused: a moving wall with a single fluid node across to a still one (a
/// node with a link to a moving wall and one to a still wall, in a gap one
/// node across along an axis, `Voxels::gap_runs`): its links to both walls
/// have no node beyond them, its velocity gradient across none. A disc
/// spinning in a gap 1.1 or 1.3 cells wide (one node) diverged at tau
/// 0.5002, in one 1.5 wide (two nodes) it ran; a derby car's wheel-plank
/// slot, one node at 2 mm, diverged, two at 1 mm (its narrowest 1.46 cells)
/// ran. Walls moving, together or not, may meet: the disc 1.3 cells from a
/// second disc spinning with it, or 1%, 3%, 10% or 30% slower, diverged
/// twice each and ran at the third time step (a still wall's, once), and 1.5
/// cells apart ran at once either way; how fast the walls slide past each
/// other did not decide it, and a rolling wheel's contact slides a little.
pub(crate) fn wall_motions(
    motions: &[WallMotion],
    stream: Option<V3>,
    lo: V3,
    h: f64,
    vox: &geometry::Voxels,
    ctx: &Ctx,
) -> Result<(Vec<[u32; geometry::MOTION_WORDS]>, Vec<[f32; 12]>, f64), Error> {
    if motions.is_empty() {
        return Ok((vec![], vec![], 0.0));
    }
    let (which, mixed, fastest) = motion_of(motions, lo, h, vox, ctx);
    let rec = &vox.rec;
    if !mixed.is_empty() {
        let (w, across) = vox.gap_runs([false; 6]);
        if let Some((gap, r)) =
            // (a refined level's covered cells, solid to it, are a finer level's)
            mixed
                .iter()
                .filter(|&&r| across[rec.cell[r] as usize] < 2 && vox.kind[rec.cell[r] as usize] & 3 != geometry::SOLID)
                .map(|&r| (w[rec.cell[r] as usize], r))
                .min_by(|a, b| a.0.total_cmp(&b.0))
        {
            let id = rec.cell[r] as usize;
            let at = geometry::node(lo, h, ijk(id, vox.dims));
            return Err(Error::Setup(format!(
                "a moving wall has a single fluid node across a gap of {:.3} mm ({:.2} cells) to a still wall at the node at {at:?}; \
                 it needs two (a disc spinning in a gap one node across diverged near tau 1/2): give `res` {:.3} mm or less (two \
                 cells across), or widen the gap",
                gap as f64 * h,
                gap,
                gap as f64 * h / 2.0
            )));
        }
    }
    Ok((which, motion_table(motions, stream, lo, h), fastest))
}

/// The motions as the kernels take them (`geometry::Records::motions`), on
/// a lattice from `lo` of cells `h`: riding the stream where `stream` is
/// given and they do (`rides`).
pub(crate) fn motion_table(motions: &[WallMotion], stream: Option<V3>, lo: V3, h: f64) -> Vec<[f32; 12]> {
    motions
        .iter()
        .map(|m| {
            let c: V3 = std::array::from_fn(|a| (m.about[a] - lo[a]) / h);
            [
                m.velocity[0] as f32,
                m.velocity[1] as f32,
                m.velocity[2] as f32,
                rides(m, stream, h) as u32 as f32,
                (m.spin[0] * h) as f32,
                (m.spin[1] * h) as f32,
                (m.spin[2] * h) as f32,
                0.0,
                c[0] as f32,
                c[1] as f32,
                c[2] as f32,
                0.0,
            ]
        })
        .collect()
}

/// Per record of `vox`, its links' motions (`wall_motions`' codes), the
/// records whose links meet a moving wall and a still one, and the fastest
/// any moving wall goes at its links'
/// crossings (mm/s).
pub(crate) fn motion_of(motions: &[WallMotion], lo: V3, h: f64, vox: &geometry::Voxels, ctx: &Ctx) -> (Vec<[u32; geometry::MOTION_WORDS]>, Vec<usize>, f64) {
    assert!(motions.len() < 32, "at most 31 moving walls");
    let rec = &vox.rec;
    // per record its wall links and their crossings
    let links: Vec<Vec<(usize, V3)>> = (0..rec.len())
        .map(|r| {
            (1..d3q27::Q)
                .filter_map(|j| match geometry::Link::from_code(rec.q[j][r]) {
                    // the link bringing c_j left along c_i = -c_j to the wall,
                    // where it meets it (`Voxels::at`)
                    geometry::Link::Wall(_) => Some((j, vox.crossing(r, j, lo, h))),
                    _ => None,
                })
                .collect()
        })
        .collect();
    let pts: Vec<V3> = links.iter().flatten().map(|l| l.1).collect();
    let held: Vec<Vec<bool>> = motions
        .iter()
        .map(|m| {
            let mut out = vec![];
            geometry::sample(&m.region, ctx, &pts, &mut out);
            out.iter().map(|v| ink_core::sign::inside(*v)).collect()
        })
        .collect();
    // each crossing's owner: the first region holding it. A link from a node
    // closed at a contact (`geometry::close_contacts`) moves with its owner
    // only where that carries no wall across the patch's faces it crosses,
    // nor through the face the patch lies on (its shape is steady); else it
    // is a wall at rest, still its owner's
    let mut owner: Vec<usize> = (0..pts.len()).map(|i| (0..motions.len()).find(|&k| held[k][i]).map_or(0, |k| k + 1)).collect();
    let mut i = 0;
    for (r, ls) in links.iter().enumerate() {
        for &(j, _) in ls {
            if let Some((_, across, axis)) = vox.contact_wall(r, j)
                && owner[i] != 0
            {
                let id = rec.cell[r] as usize;
                let x = geometry::node(lo, h, ijk(id, vox.dims));
                let xc: V3 = std::array::from_fn(|a| x[a] - 0.5 * d3q27::C[j][a] as f64 * h);
                let u = rigid_velocity(&motions[owner[i] - 1], xc);
                let tol = 1e-6 * ink_core::v3::norm(u);
                if !(0..3).all(|a| !(across[a] || a == axis) || u[a].abs() <= tol) {
                    owner[i] = 0;
                }
            }
            i += 1;
        }
    }
    let speed = |k: usize, p: V3| if k == 0 { [0.0; 3] } else { rigid_velocity(&motions[k - 1], p) };
    let (mut which, mut mixed, mut fastest, mut at) = (vec![[0u32; geometry::MOTION_WORDS]; rec.len()], vec![], 0.0f64, 0);
    for (r, ls) in links.iter().enumerate() {
        let own = &owner[at..at + ls.len()];
        for (i, &(j, p)) in ls.iter().enumerate() {
            geometry::set_motion(&mut which[r], j, own[i]);
            fastest = fastest.max(ink_core::v3::norm(speed(own[i], p)));
        }
        // a wall moving and one still at one node (each at its own
        // crossing: a motion's axis is still)
        let moves: Vec<bool> = ls.iter().zip(own).map(|(&(_, p), &k)| ink_core::v3::norm(speed(k, p)) > 0.0).collect();
        if moves.iter().any(|&m| m) && moves.iter().any(|&m| !m) {
            mixed.push(r);
        }
        at += ls.len();
    }
    (which, mixed, fastest)
}

/// Per record of a body whose walls take the wall law (`law`, per body),
/// its node's (`geometry::Law`), where it has a wall of the field and no
/// port: the wall's normal into the fluid, -grad f / |grad f| at the
/// crossing of its nearest wall link; the node's distance from the wall
/// along it, its wall links' crossings' least (each q c_j . n, exact by a
/// plane wall however it lies); and the lattice direction c_n nearest the
/// normal, to the node it samples, x + c_n, at y1 + c_n . n from the wall
/// (Haussmann et al. 2020's discrete normal, at that node's own distance).
/// None where a link along c_n does not reach fluid (a gap one node
/// across), the field has no gradient at the crossing, or no crossing is
/// known: the plain wall.
pub(crate) fn wall_law(s: &Setup, vox: &geometry::Voxels, ctx: &Ctx, law: &[Treatment]) -> Vec<Option<geometry::Law>> {
    use d3q27::{C, Q};
    use rayon::prelude::*;
    let rec = &vox.rec;
    let cv = |j: usize| C[j].map(|v| v as f64);
    (0..rec.len())
        .into_par_iter()
        .map(|r| {
            let id = rec.cell[r] as usize;
            let d = rec.wall_reach[r];
            // (a wall riding the free stream takes none, as a moving box
            // face: `geometry::RIDES`)
            if !law[vox.bodies.label[id] as usize].law || rec.port[r] != 0 || d == 0.0 || !d.is_finite() || (1..Q).any(|j| rec.rides(r, j)) {
                return None;
            }
            let walls: Vec<usize> = (1..Q).filter(|&j| rec.q[j][r] > 0.0).collect();
            // (its wall where the links meet it: `Voxels::at`)
            let near = *walls.iter().min_by(|&&a, &&b| (vox.at(r, a) * ink_core::v3::norm(cv(a))).total_cmp(&(vox.at(r, b) * ink_core::v3::norm(cv(b)))))?;
            let x = geometry::node(s.lo, s.h, ijk(id, vox.dims));
            let p: V3 = std::array::from_fn(|a| x[a] - vox.at(r, near) * cv(near)[a] * s.h);
            let g = ink_core::eval::eval_grads(&s.fluid, ctx, &[p])[0];
            let gl = ink_core::v3::norm([g[1], g[2], g[3]]);
            if !(gl > 0.0 && gl.is_finite()) {
                return None;
            }
            let n: V3 = [-g[1] / gl, -g[2] / gl, -g[3] / gl];
            let y1 = walls.iter().map(|&j| rec.q[j][r] as f64 * ink_core::v3::dot(cv(j), n)).filter(|v| *v > 0.0).fold(f64::INFINITY, f64::min);
            if !y1.is_finite() {
                return None;
            }
            let k = (1..Q).max_by(|&a, &b| (ink_core::v3::dot(cv(a), n) / ink_core::v3::norm(cv(a))).total_cmp(&(ink_core::v3::dot(cv(b), n) / ink_core::v3::norm(cv(b)))))?;
            // the link from x + c_n brings -c_n
            let back = d3q27::dir(C[k].map(|v| -v));
            (rec.q[back][r] == geometry::Link::Pull.code()).then(|| geometry::Law { dir: k, n, y: [y1, y1 + ink_core::v3::dot(cv(k), n)], link: near })
        })
        .collect()
}
