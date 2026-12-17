//! What the geometry decides before any lattice: a setup's cells, bodies
//! of fluid, ports and their sections, and the pieces of its wall.

use super::*;

/// A connected body of fluid.
#[derive(Clone, Copy, Debug)]
pub struct Body {
    pub cells: usize,
    /// Something drives it (a port, a moving wall, a body force).
    pub driven: bool,
}

/// A setup's cells, ports and scales, before any lattice: what the
/// geometry decides.
pub struct Domain {
    pub dims: [usize; 3],
    pub(crate) vox: geometry::Voxels,
    pub sections: Vec<Section>,
    pub(crate) port_cells: Vec<Vec<usize>>,
    pub(crate) port_bodies: Vec<Vec<usize>>,
    /// The pieces of the field's wall (`pieces`).
    pub(crate) pieces: Vec<(u32, Vec<u32>)>,
    /// Per body, why its walls take the wall law (`turbulent`; None: they
    /// keep the plain wall).
    pub(crate) law: Vec<Treatment>,
    /// mm^2/s; the speed (mm/s) and pressure (Pa) scales.
    pub nu: f64,
    pub speed: f64,
    /// The fastest the field's moving walls move where they meet its fluid
    /// (mm/s; `motion_of`).
    pub wall_speed: f64,
    pub pressure: f64,
}

impl Domain {
    pub fn new(s: &Setup, ctx: &Ctx) -> Result<Domain, Error> {
        let d = Domain::moved_by(s, &s.wall_motion, [[true; 2]; 3], ctx)?;
        driven_where_closed(s, &[(s, &d.vox, d.wall_speed)])?;
        Ok(d)
    }

    /// `new`, its contacts with moving faces closed where the walls touching
    /// them move against them by `motions` (the whole flow's: a refined
    /// level's setup has none; `geometry::close_contacts`); `walls` says
    /// which of its `Face::Wall` faces are the box's (a level's sides where
    /// levels meet are walls nothing reaches).
    pub(crate) fn moved_by(s: &Setup, motions: &[WallMotion], walls: [[bool; 2]; 3], ctx: &Ctx) -> Result<Domain, Error> {
        let h = s.h;
        if ![h, s.viscosity, s.density].iter().all(|v| *v > 0.0) {
            return Err(Error::Setup("cell size, viscosity and density must be positive".into()));
        }
        for a in 0..3 {
            if (s.faces[a][0] == Face::Periodic) != (s.faces[a][1] == Face::Periodic) {
                return Err(Error::Setup(format!("axis {a}: a periodic face needs its opposite periodic too")));
            }
            for side in 0..2 {
                if let Face::Free(u) = s.faces[a][side]
                    && s.faces.iter().flatten().any(|f| matches!(f, Face::Free(v) if *v != u))
                {
                    return Err(Error::Setup("the box's free faces give different streams: a free face is open to the one free stream far away".into()));
                }
                if let Face::Moving(u) = s.faces[a][side]
                    && u[a] != 0.0
                {
                    return Err(Error::Setup(format!(
                        "the box face {}{} moves across itself ({} mm/s along its normal): a wall moves in its own plane; \
                         flow through a face is a port",
                        ["-", "+"][side],
                        ["x", "y", "z"][a],
                        u[a]
                    )));
                }
            }
        }
        let dims = s.dims();
        let n: usize = dims.iter().product();
        if n >= u32::MAX as usize {
            return Err(Error::Setup(format!("{n} cells: over 2^32, coarsen the grid")));
        }
        let nu = s.viscosity / s.density * 1e6; // mm^2/s
        let named: Vec<(&str, &Tape)> = s.ports.iter().map(|p| (p.name.as_str(), &p.region)).collect();
        let forced = s.accel.iter().any(|g| *g != 0.0);
        let periodic: [bool; 3] = std::array::from_fn(|a| s.faces[a][0] == Face::Periodic);
        let mut vox = geometry::voxelize(&s.fluid, &named, s.lo, h, dims, s.faces, walls, motions, forced, ctx)?;
        let sections = geometry::sections(&vox, h, periodic);
        // a speed inlet's sections each give its direction
        for (k, p) in s.ports.iter().enumerate() {
            if let Drive::Speed(_) | Drive::Profile(_) = p.drive {
                let mine: Vec<&Section> = sections.iter().filter(|s| s.port == k).collect();
                if mine.is_empty() || mine.iter().any(|s| s.closed(h)) {
                    return Err(Error::Setup(format!(
                        "port '{}' is given a speed, but {}: a speed is along a section's direction, out of the port, \
                         and a section that closes on itself (a port inside the passage) has none; cut the port across \
                         the passage, or give it a flow rate",
                        p.name,
                        if mine.is_empty() { "it meets no fluid" } else { "a section of it closes on itself" }
                    )));
                }
            }
        }
        // a profiled inlet's speed at each of its nodes
        vox.profile = profile(s, &vox, &sections, ctx)?;
        // each port's edge: the fluid cells its links reach
        let mut port_cells = vec![vec![]; s.ports.len()];
        for (r, &id) in vox.rec.cell.iter().enumerate() {
            let p = vox.rec.port[r];
            if p != 0 {
                port_cells[p as usize - 1].push(id as usize);
            }
        }
        let port_bodies: Vec<Vec<usize>> = port_cells
            .iter()
            .map(|cells| {
                let mut b: Vec<usize> = cells.iter().map(|&id| vox.bodies.label[id] as usize).collect();
                b.sort_unstable();
                b.dedup();
                b
            })
            .collect();
        // A flow-rate inlet's mass must leave through a port held at a
        // pressure, or it gathers without end (a body only it reaches, a
        // dead end, comes to its pressure and takes nothing).
        for (k, p) in s.ports.iter().enumerate() {
            if matches!(p.drive, Drive::Flow(q) if q != 0.0)
                && !port_bodies[k].iter().any(|b| s.ports.iter().enumerate().any(|(j, o)| matches!(o.drive, Drive::Pressure(_)) && port_bodies[j].contains(b)))
            {
                return Err(Error::Setup(format!("inlet '{}' is given a flow rate, but no fluid connects it to a port held at a pressure (an outlet)", p.name)));
            }
        }
        let speed = match s.speed {
            Some(v) => v,
            None => {
                let mut v = ink_core::v3::norm(s.initial_velocity);
                for (k, p) in s.ports.iter().enumerate() {
                    v = v.max(match p.drive {
                        Drive::Velocity(u) => ink_core::v3::norm(u),
                        Drive::Speed(v) => v.abs(),
                        Drive::Profile(_) => (0..vox.rec.len()).filter(|&r| vox.rec.port[r] == k as u32 + 1).map(|r| ink_core::v3::norm(vox.profile[r])).fold(0.0, f64::max),
                        Drive::Pressure(_) => 0.0,
                        Drive::Flow(q) => 2.0 * q.abs() / port_area(&sections, k, h),
                    });
                }
                for f in s.faces.iter().flatten() {
                    if let Face::Moving(u) | Face::Free(u) = f {
                        v = v.max(ink_core::v3::norm(*u));
                    }
                }
                v
            }
        };
        // the field's moving walls: their speed is a speed scale too
        let fastest;
        (vox.rec.wall_motion, vox.rec.motions, fastest) = wall_motions(&s.wall_motion, free_stream(s), s.lo, s.h, &vox, ctx)?;
        let speed = if s.speed.is_some() { speed } else { speed.max(fastest) };
        let pressure = pressure_spread(&s.ports);
        let still = speed == 0.0 && pressure == 0.0;
        if speed.is_nan() || speed < 0.0 || (still && forced) {
            return Err(Error::Setup("no speed scale: give `speed` (the largest speed expected, mm/s), a velocity inlet or a moving wall".into()));
        }
        // a wall of the field in contact with a moving box face: nodes with a link to each
        let moving_face = |f: usize| matches!(s.faces[f / 2][f % 2], Face::Moving(u) if u != [0.0; 3]);
        let contact: Vec<usize> = (0..vox.rec.len())
            .filter(|&r| {
                let links: Vec<geometry::Link> = (1..d3q27::Q).map(|j| geometry::Link::from_code(vox.rec.q[j][r])).collect();
                links.iter().any(|l| matches!(l, geometry::Link::Wall(_))) && links.iter().any(|l| matches!(l, geometry::Link::Face(f) if moving_face(*f)))
            })
            .collect();
        if let Some(&r) = contact.first() {
            let id = vox.rec.cell[r] as usize;
            let at = geometry::node(s.lo, s.h, ijk(id, vox.dims));
            vox.warnings.push(format!(
                "a wall of the field touches a moving box face ({} nodes, the first at {at:?}): a body in contact with a moving \
                 floor (a wheel on a rolling road) meets it in a wedge the cells do not resolve, and its force follows the cells: \
                 a still wheel 32 mm across on 1 mm cells read 3.6 to 6.2 mN moved half a cell, and 15-36% apart on one level and \
                 two; a contact patch (the wheel flattened 1 mm into the floor, as car-aero CFD steps or flattens the contact) \
                 narrows the first to +-4.5% but not the second. On more than one level of cells \
                 a finer level covers the contact (`refine::gap_level`), which held that wheel within +-4% and 3-20% of its \
                 drag at half the cells; on one level, take the force of what touches the floor as uncertain by about a third",
                contact.len()
            ));
        }
        let pieces = pieces(s, &mut vox, ctx);
        let law = turbulent(s, &vox, &sections, &port_bodies, nu, free_stream(s).map(|u| (u, false)));
        vox.rec.law = wall_law(s, &vox, ctx, &law);
        Ok(Domain { dims, vox, sections, port_cells, port_bodies, pieces, law, nu, speed, wall_speed: fastest, pressure })
    }
}

/// Per record, its profiled inlet's velocity there (mm/s, `Drive::Profile`);
/// empty where no port is profiled. A port's link closes at its midpoint
/// (Ladd's: what comes in is what left, plus the equilibrium's odd part,
/// 6 w_j c_j . u to first order, at the velocity there), and a node holds
/// one velocity for all its links: the one whose links bring what the
/// field's velocity at each link's midpoint (its speed along the section's
/// direction) would, sum_j 6 w_j c_j c_j . u = sum_j 6 w_j c_j c_j . u_j.
/// Where the field is uniform it is the field's; where it varies across
/// the stream it carries the momentum the stream's shear carries across
/// the edge (held at the field's value at the node, a pipe at Reynolds 100
/// fed its parabola took its links' transverse share as a flow toward the
/// axis a fifth of the stream's speed by the wall, and its centre ran 5%
/// fast a third of a diameter in); by a wall, whose links on the wall's
/// side are the wall's, what its own links bring (held at the node's
/// value, the first nodes of a plane channel at Reynolds 10 took in 25%
/// less than the developed flow there). A speed not finite is refused.
fn profile(s: &Setup, vox: &geometry::Voxels, sections: &[Section], ctx: &Ctx) -> Result<Vec<V3>, Error> {
    use d3q27::{C, Q};
    if !s.ports.iter().any(|p| matches!(p.drive, Drive::Profile(_))) {
        return Ok(vec![]);
    }
    let rec = &vox.rec;
    let mut out = vec![[0.0; 3]; rec.len()];
    for (k, p) in s.ports.iter().enumerate() {
        let Drive::Profile(f) = &p.drive else { continue };
        let code = geometry::Link::Port(k as u32 + 1).code();
        // per node: its port links' midpoints, and its direction
        let mut pts: Vec<V3> = vec![];
        let mut nodes: Vec<(usize, Vec<usize>, V3)> = vec![];
        for sec in sections.iter().filter(|c| c.port == k) {
            let dir = sec.oriented.map(|o| o / sec.area());
            for &r in &sec.records {
                let id = rec.cell[r] as usize;
                let x = geometry::node(s.lo, s.h, ijk(id, vox.dims));
                let links: Vec<usize> = (1..Q).filter(|&j| rec.q[j][r] == code).collect();
                for &j in &links {
                    pts.push(std::array::from_fn(|a| x[a] - 0.5 * C[j][a] as f64 * s.h));
                }
                pts.push(x);
                nodes.push((r, links, dir));
            }
        }
        let mut v = vec![];
        ink_core::eval::eval_points(f, ctx, &pts, &mut v);
        // (an undefined case, a division by zero or the root of a negative,
        // evaluates to 0: refused, not read as a still inlet)
        let undefined = ink_core::eval::undefined_cases(f, ctx, &pts).first().map(|u| (u.at, u.what.to_string()));
        if let Some((at, what)) = v.iter().position(|v| !v.is_finite()).map(|i| (pts[i], format!("{}", v[i]))).or(undefined) {
            return Err(Error::Setup(format!(
                "port '{}' is given a speed that is not a number at {at:?} mm ({what}): a profile must give a finite speed wherever the port meets its fluid",
                p.name
            )));
        }
        let mut at = 0;
        for (r, links, dir) in nodes {
            // M u = b: M = sum_j 6 w_j c_j c_j, b = sum_j 6 w_j c_j (c_j . dir) v_j
            let (mut m, mut b) = ([[0.0; 3]; 3], [0.0; 3]);
            for &j in &links {
                let c = C[j].map(|v| v as f64);
                let w = 6.0 * d3q27::w(j);
                let along = c[0] * dir[0] + c[1] * dir[1] + c[2] * dir[2];
                for a in 0..3 {
                    b[a] += w * c[a] * along * v[at];
                    for e in 0..3 {
                        m[a][e] += w * c[a] * c[e];
                    }
                }
                at += 1;
            }
            let own = v[at];
            at += 1;
            out[r] = if links.is_empty() { dir.map(|d| d * own) } else { solve3(m, b) };
            if !out[r].iter().all(|v| v.is_finite()) {
                return Err(Error::Setup(format!("port '{}': its profile gives a node no finite velocity ({:?})", p.name, out[r])));
            }
        }
    }
    Ok(out)
}

/// The least-norm solution of the symmetric 3 x 3 system m u = b, by its
/// pseudo-inverse: m's eigenvectors by Jacobi rotations, each eigenvalue
/// over a trillionth of the largest inverted, the rest (m's null space,
/// directions no link of the node reaches) given none. (Cramer's rule on m
/// regularized by a billionth of its trace lost every digit on a node with
/// one body-diagonal link: its determinant 1e-21 against cofactors' rounding
/// of 1e-19, a speed 26 times the profile's.)
pub(crate) fn solve3(m: [[f64; 3]; 3], b: V3) -> V3 {
    let mut a = m;
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..50 {
        let off = a[0][1].abs() + a[0][2].abs() + a[1][2].abs();
        if off <= 1e-300 {
            break;
        }
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if a[p][q] == 0.0 {
                continue;
            }
            let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
            let t = if theta == 0.0 { 1.0 } else { t };
            let (c, s) = (1.0 / (t * t + 1.0).sqrt(), t / (t * t + 1.0).sqrt());
            // a = J^T a J, v = v J, J the rotation in the (p, q) plane
            for k in 0..3 {
                let (akp, akq) = (a[k][p], a[k][q]);
                a[k][p] = c * akp - s * akq;
                a[k][q] = s * akp + c * akq;
            }
            for k in 0..3 {
                let (apk, aqk) = (a[p][k], a[q][k]);
                a[p][k] = c * apk - s * aqk;
                a[q][k] = s * apk + c * aqk;
            }
            for row in &mut v {
                let (vp, vq) = (row[p], row[q]);
                row[p] = c * vp - s * vq;
                row[q] = s * vp + c * vq;
            }
        }
    }
    let top = (0..3).map(|i| a[i][i].abs()).fold(0.0, f64::max);
    let mut u = [0.0; 3];
    for i in (0..3).filter(|&i| top > 0.0 && a[i][i] > 1e-12 * top) {
        // its eigenvector, column i of v
        let k = (0..3).map(|j| v[j][i] * b[j]).sum::<f64>() / a[i][i];
        for (j, u) in u.iter_mut().enumerate() {
            *u += k * v[j][i];
        }
    }
    u
}

/// Whether a closed flow (no port, no free face) is driven by a moving wall
/// on some level (each with its own setup's faces: a refined level's sides
/// inside the box are still walls): a box face moving with a link to
/// fluid, or a moving wall moving where it meets the fluid (its speed at
/// the crossings, `Domain::wall_speed`: a still moving-wall region there
/// drives nothing).
pub(crate) fn moves_fluid(levels: &[(&Setup, &geometry::Voxels, f64)]) -> bool {
    levels.iter().any(|(s, v, wall_speed)| {
        let moving_face = |f: usize| matches!(s.faces[f / 2][f % 2], Face::Moving(u) if u != [0.0; 3]);
        *wall_speed > 0.0 || (0..v.rec.len()).any(|r| (1..d3q27::Q).any(|j| matches!(geometry::Link::from_code(v.rec.q[j][r]), geometry::Link::Face(f) if moving_face(f))))
    })
}

/// A closed flow given moving walls none of which reaches its fluid is
/// refused: nothing drives it (a moving-wall region away from the walls
/// passed, its flow at rest).
pub(crate) fn driven_where_closed(s: &Setup, levels: &[(&Setup, &geometry::Voxels, f64)]) -> Result<(), Error> {
    let closed = s.ports.is_empty() && free_stream(s).is_none();
    let declared =
        s.faces.iter().flatten().any(|f| matches!(f, Face::Moving(u) if *u != [0.0; 3])) || s.wall_motion.iter().any(|m| m.velocity.iter().chain(&m.spin).any(|v| *v != 0.0));
    if closed && declared && !moves_fluid(levels) {
        return Err(Error::Setup(
            "a closed flow (no port, no free face) is driven only by its moving walls, and none reaches the fluid: a moving-wall region holds none of the field's walls that bound it, or a moving face none of its fluid".into(),
        ));
    }
    Ok(())
}

/// The pieces of the field's wall, by the names on the path that decides
/// it (`ink_core::eval::provenance`: every def, body and tag the min, max
/// and select branches pass): per name (its graph tag id, in order), the
/// sums of force (`geometry::Records::sum`) on the wall links whose
/// crossings it names. A piece's force is its links', each link's to the
/// names at its own crossing: a record whose wall links are not all of one
/// kind (those names, and whether the wall rides the free stream, `Records::
/// rides`) keeps its first link's kind in its own sums and takes a share
/// for each other (`Records::shares`, set here: once the walls' motions
/// are), so a node between two pieces' walls, in a gap under two cells,
/// gives each its own. (A node's whole force to the piece of its nearest
/// crossing gave a block 3 mm over a bar the bar's links too: 6.3% under
/// its own on 2 mm cells and 16.5% on 4 mm.) Box faces are none (as in the
/// force).
pub(crate) fn pieces(s: &Setup, vox: &mut geometry::Voxels, ctx: &Ctx) -> Vec<(u32, Vec<u32>)> {
    use rayon::prelude::*;
    let rec = &vox.rec;
    // per record its links' kinds, each with its links
    let kinds: Vec<Vec<((bool, Vec<u32>), u32)>> = (0..rec.len())
        .into_par_iter()
        .map(|r| {
            let mut kinds: Vec<((bool, Vec<u32>), u32)> = vec![];
            for j in (1..d3q27::Q).filter(|&j| rec.q[j][r] > 0.0) {
                let kind = (rec.rides(r, j), ink_core::eval::provenance(s.named.as_ref().unwrap_or(&s.fluid), ctx, vox.crossing(r, j, s.lo, s.h)));
                match kinds.iter_mut().find(|k| k.0 == kind) {
                    Some(k) => k.1 |= 1 << j,
                    None => kinds.push((kind, 1 << j)),
                }
            }
            kinds
        })
        .collect();
    let mut shares = vec![];
    let mut by: std::collections::BTreeMap<u32, Vec<u32>> = Default::default();
    for (r, kinds) in kinds.iter().enumerate() {
        for (k, ((_, names), links)) in kinds.iter().enumerate() {
            let sum = if k == 0 {
                r
            } else {
                shares.push((r as u32, *links));
                rec.len() + shares.len() - 1
            };
            for &t in names {
                by.entry(t).or_default().push(sum as u32);
            }
        }
    }
    vox.rec.shares = shares;
    by.into_iter().collect()
}

/// The free stream a setup's free faces give, if any.
pub(crate) fn free_stream(s: &Setup) -> Option<V3> {
    s.faces.iter().flatten().find_map(|f| if let Face::Free(u) = f { Some(*u) } else { None })
}

/// Port `k`'s largest section that does not close on itself: its area
/// (mm^2) and that area's round diameter (mm).
pub(crate) fn port_section(sections: &[Section], h: f64, k: usize) -> Option<(f64, f64)> {
    let a = open_section(sections, h, k)?.area();
    (a > 0.0).then(|| (a, (4.0 * a / std::f64::consts::PI).sqrt()))
}

/// Port `k`'s largest section that does not close on itself.
fn open_section(sections: &[Section], h: f64, k: usize) -> Option<&Section> {
    sections.iter().filter(|s| s.port == k && !s.closed(h)).max_by(|a, b| a.area().total_cmp(&b.area()))
}

/// Each section's Reynolds number from its own flow (mm^3/s, None: not
/// known): as a round pipe's, area A and diameter D = sqrt(4 A / pi):
/// |flow| D / (A nu); None where its flow is not known or it closes on
/// itself. And each of `ports` ports' number: its sections' largest (None
/// where it has none). Planning (a speed or velocity inlet's turbulence)
/// and the report both take it.
pub(crate) fn port_reynolds(sections: &[Section], h: f64, nu: f64, ports: usize, flows: &[Option<f64>]) -> (Vec<Option<f64>>, Vec<Option<f64>>) {
    let each: Vec<Option<f64>> = sections
        .iter()
        .zip(flows)
        .map(|(s, q)| {
            let a = s.area();
            (!s.closed(h) && a > 0.0).then_some(())?;
            Some(q.as_ref()?.abs() * (4.0 * a / std::f64::consts::PI).sqrt() / (a * nu))
        })
        .collect();
    let port = (0..ports)
        .map(|k| sections.iter().zip(&each).filter(|(s, _)| s.port == k).filter_map(|(_, r)| *r).fold(None, |m: Option<f64>, r| Some(m.map_or(r, |m| m.max(r)))))
        .collect();
    (each, port)
}
