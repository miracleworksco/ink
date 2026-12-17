//! Turbulent inflow. A speed port's section (`Drive::Speed`) bringing fluid
//! in whose Reynolds number (`port_reynolds`, its own) is past transition
//! brings in fully developed turbulent flow: the mean
//! and the Reynolds stresses of DNS pipe flow (El Khoury et al. 2013) at the
//! distance from the wall, u_tau fitted to the port's flow, and
//! fluctuations with those stresses from the synthetic eddy method (Jarrin,
//! Revell, Prosser & Laurence 2009), as ProLB and Palabos bring theirs in.
//! Below transition a speed section holds its speed uniform; each section
//! is along its own direction, its own profile and eddies past transition.
//! A section open on a side, its nodes' links meeting a free-slip or moving
//! face of the box, is no duct's: past transition too it holds its speed
//! uniform and quiet, as air comes into a wind tunnel's test section.
//! A velocity port (`Drive::Velocity`) is a plain Dirichlet velocity, held
//! as stated at every node and never given eddies; a profiled port
//! (`Drive::Profile`) too, at each node's own (`profile`).
//!
//! The eddy method: eddies fill a box round the port's nodes, carried
//! through it at the bulk speed along the inflow and made again on the face
//! opposite the one they leave by. Each has a position x_k and signs e_k
//! (+-1 each axis); at a node x the fluctuation is a (1/sqrt N) sum_k e_k
//! f(x - x_k), a the Cholesky factor of the stresses and f = sqrt(V_B /
//! sigma^3) t((x - x_k) / sigma) t(..) t(..), t(s) = sqrt(3/2) (1 - |s|) on
//! |s| < 1: the tent of unit square integral, so each factor has unit
//! variance where the eddies lie uniformly over the box of volume V_B. (The
//! paper's page prints sigma^-3, not sigma^-3/2: that scales the stresses
//! by sigma^-3; `the_eddies_carry_the_stresses` measures them.) sigma =
//! max(min(k^3/2 / eps, kappa delta), dx), kappa = 0.41, delta the port's
//! largest distance from a wall; N = V_B / sigma_min^3.

use crate::geometry::{Link, Section, Voxels};
use crate::inflow_tables::PIPE;
use crate::{Drive, Error, Lattice};
use ink_core::V3;

/// The port Reynolds number past which flow in a duct is turbulent in
/// practice (pipe flow is laminar below about 2300 if disturbed).
pub const TRANSITION: f64 = 2300.0;

/// Von Karman's constant: the eddies' largest size over delta (Jarrin).
const KAPPA: f64 = 0.41;

/// Developed pipe flow at y / R and Re_tau, wall units: U+, the stresses
/// (streamwise, away from the wall, across; the streamwise-normal shear,
/// away from the wall), k+ and eps+. Linear in y / R and in ln Re_tau
/// between the DNS's Reynolds numbers, the nearest past their ends.
fn developed(y: f64, re_tau: f64) -> [f64; 7] {
    let at = |t: &[[f64; 7]]| -> [f64; 7] {
        let y = y.clamp(0.0, 1.0);
        let i = t.partition_point(|r| r[0] <= y).clamp(1, t.len() - 1);
        let (a, b) = (&t[i - 1], &t[i]);
        let w = if b[0] > a[0] { (y - a[0]) / (b[0] - a[0]) } else { 0.0 };
        let v = |c: usize| a[c] + w * (b[c] - a[c]);
        [v(1), v(2), v(3), v(4), -v(5), 0.5 * (v(2) + v(3) + v(4)), v(6)]
    };
    let ln = re_tau.ln();
    let i = PIPE.partition_point(|t| t.0.ln() <= ln).clamp(1, PIPE.len() - 1);
    let (a, b) = (&PIPE[i - 1], &PIPE[i]);
    let w = ((ln - a.0.ln()) / (b.0.ln() - a.0.ln())).clamp(0.0, 1.0);
    let (pa, pb) = (at(a.1), at(b.1));
    std::array::from_fn(|c| pa[c] + w * (pb[c] - pa[c]))
}

/// What the GPU needs for the turbulent ports.
#[derive(Default)]
pub struct Inflow {
    /// Per record, its velocity or speed port's velocity there (lattice
    /// units): a velocity port's as stated, a speed section's uniform below
    /// transition and the developed mean past it; else zero.
    pub ue: Vec<[f32; 3]>,
    /// Per node of a turbulent port, five vec4: its position (cells) and
    /// sigma; its mean velocity and record (u32 bits); the rows of M =
    /// F a (F the frame streamwise, away from the wall, across), the last
    /// row's w its port (u32 bits).
    pub nodes: Vec<[f32; 24]>,
    /// The eddies: position (cells) and its port | signs << 16 (u32 bits).
    pub eddies: Vec<[f32; 4]>,
    /// Per eddy, its random state.
    pub seeds: Vec<u32>,
    /// Per turbulent port, three vec4: the box's low corner and its first
    /// eddy (bits), its high corner and its end (bits), the eddies' step
    /// (cells) and sqrt(V_B / N) (3/2)^(3/2).
    pub ports: Vec<[f32; 12]>,
    /// Per turbulent port: its first node, its end (u32 bits), the planned
    /// sum of its nodes' velocities along its inflow, and a slot for the
    /// step's sum (`shader::influx`).
    pub flux: Vec<[f32; 4]>,
    /// Per port, its Re_tau where turbulent.
    pub re_tau: Vec<Option<f64>>,
}

/// One step of a 32-bit PCG; the shader's `rnd` is the same.
fn pcg(s: &mut u32) -> u32 {
    *s = s.wrapping_mul(747796405).wrapping_add(2891336453);
    let w = ((*s >> ((*s >> 28) + 4)) ^ *s).wrapping_mul(277803737);
    (w >> 22) ^ w
}

fn unit(s: &mut u32) -> f64 {
    (pcg(s) >> 8) as f64 / (1u32 << 24) as f64
}

/// The turbulent ports' nodes, eddies and boxes, and every velocity port's
/// velocity per record. `each`: each section's Reynolds number (None:
/// unknown); `nu` mm^2/s.
/// `moving`: per box face (2 axis + side), whether its wall moves.
pub fn plan(vox: &Voxels, lat: &Lattice, drives: &[Drive], sections: &[Section], each: &[Option<f64>], nu: f64, moving: [bool; 6]) -> Result<Inflow, Error> {
    let rec = &vox.rec;
    let c = lat.c();
    let [nx, ny, _] = vox.dims;
    let pos = |r: usize| -> V3 {
        let id = rec.cell[r] as usize;
        [(id % nx) as f64, ((id / nx) % ny) as f64, (id / (nx * ny)) as f64]
    };
    let mut f = Inflow { ue: vec![[0.0; 3]; rec.len()], re_tau: vec![None; drives.len()], ..Default::default() };
    // The flux a port delivers is its links' (one definition: the plan,
    // the profile's fit, the per-step rescale and the tests take it): a
    // node's links from the port bring 6 w_j rho c_j . u (Ladd), W . u for
    // W = sum_j 6 w_j c_j over them (cells of area), which a node by a wall,
    // its diagonals cut, falls short of.
    let weight = |r: usize, p: usize| -> V3 {
        let code = Link::Port(p as u32 + 1).code();
        (1..crate::d3q27::Q).filter(|&j| rec.q[j][r] == code).fold([0.0; 3], |w, j| std::array::from_fn(|a| w[a] + 6.0 * crate::d3q27::w(j) * crate::d3q27::C[j][a] as f64))
    };
    // Each velocity held: its port, its records, the velocity its nodes
    // hold (mm/s), the speed it brings in along its direction where it
    // brings fluid in turbulent-eligible (None: it does not), that
    // direction, the cells of area that speed is the mean over, and its
    // Reynolds number.
    // - A velocity port states a velocity: a plain Dirichlet condition, its
    //   nodes hold it as stated in any direction, and it brings no eddies in
    //   (its profile, fit and Reynolds number would need a flux along a
    //   section's direction, which it does not state).
    // - A speed port's section states a mean speed through its area along
    //   its own direction (`Drive::Speed`): its nodes hold the speed that
    //   makes its links bring v times its area (held at v itself, a pipe 20
    //   cells across took in 4.1% less); in where v > 0, out where v < 0 (a
    //   flow-rate inlet's sign). Each node's links must bring fluid in along
    //   that direction (W . dir >= 0, some > 0): then the plug and the
    //   profile's fit (sum W . dir U+ > 0) are defined by construction. A
    //   section with a node whose links bring fluid against it (a passage
    //   too narrow for its cells, W . dir -1/3 in a five-arm port) is
    //   refused: one rule for both.
    let mut held: Vec<(usize, Vec<usize>, V3, Option<f64>, V3, f64, Option<f64>)> = vec![];
    for (p, d) in drives.iter().enumerate() {
        match *d {
            Drive::Velocity(u) => {
                let mine: Vec<usize> = (0..rec.len()).filter(|&r| rec.port[r] == p as u32 + 1).collect();
                held.push((p, mine, u, None, [0.0; 3], 0.0, None));
            }
            Drive::Speed(v) => {
                for (sec, re) in sections.iter().zip(each).filter(|(s, _)| s.port == p) {
                    let a = sec.area();
                    let dir = sec.oriented.map(|o| o / a);
                    let pulls: Vec<f64> = sec.records.iter().map(|&r| dot(weight(r, p), dir)).collect();
                    let least = pulls.iter().cloned().fold(f64::INFINITY, f64::min);
                    let through: f64 = pulls.iter().sum();
                    if !(least >= 0.0 && through > 0.0) {
                        return Err(Error::Setup(format!(
                            "the {} port given is given a speed, but a node of one of its sections takes its links from the port \
                             against the section's direction (their sum along it {least:.3}): the port overhangs its fluid there, or \
                             the passage is too narrow for its cells; a speed is along one direction: cut the port across the \
                             passage, refine the grid, or give it a flow rate",
                            ["first", "second", "third"].get(p).map_or(format!("{}th", p + 1), |s| s.to_string())
                        )));
                    }
                    let cells = a / (lat.dx * lat.dx);
                    let u = dir.map(|o| v * o * cells / through);
                    held.push((p, sec.records.clone(), u, (v > 0.0).then_some(v), dir, cells, *re));
                }
            }
            // a profile: each node at the velocity its links take from the
            // field (`profile`), no eddies
            Drive::Profile(_) => {
                for r in (0..rec.len()).filter(|&r| rec.port[r] == p as u32 + 1) {
                    f.ue[r] = vox.profile[r].map(|v| (v / c) as f32);
                }
            }
            _ => {}
        }
    }
    for (p, mine, u, inflow, s, cells, re) in held {
        let plug = u.map(|v| (v / c) as f32);
        for &r in &mine {
            f.ue[r] = plug;
        }
        // turbulent inflow is inflow's: past transition, where fluid comes in,
        // through a duct's section (none of its links meets an open face)
        let open = mine.iter().any(|&r| {
            (1..crate::d3q27::Q).any(|j| match Link::from_code(rec.q[j][r]) {
                Link::Slip(_) => true,
                Link::Face(f) => moving[f],
                _ => false,
            })
        });
        let Some(ub) = inflow.filter(|_| !open && re.is_some_and(|re| re > TRANSITION)) else { continue };
        let ws: Vec<V3> = mine.iter().map(|&r| weight(r, p)).collect();
        // each node's weight along the flow
        let pull: Vec<f64> = ws.iter().map(|w| dot(*w, s)).collect();
        // the walls the port's nodes' links meet, where they meet them
        let mut walls: Vec<V3> = vec![];
        for &r in &mine {
            for j in 1..crate::d3q27::Q {
                let q = match Link::from_code(rec.q[j][r]) {
                    Link::Wall(q) => q as f64,
                    Link::Face(_) | Link::Bounce => 0.5,
                    _ => continue,
                };
                let cj = crate::d3q27::C[j];
                let x = pos(r);
                walls.push(std::array::from_fn(|a| x[a] - q * cj[a] as f64));
            }
        }
        if walls.is_empty() {
            continue;
        }
        // per node: its distance from the nearest wall (cells), and the
        // direction away from it across the stream
        let near: Vec<(f64, V3)> = mine
            .iter()
            .map(|&r| {
                let x = pos(r);
                let w = walls.iter().min_by(|a, b| dist(x, **a).total_cmp(&dist(x, **b))).unwrap();
                let d: V3 = std::array::from_fn(|a| x[a] - w[a]);
                let along = dot(d, s);
                let t: V3 = std::array::from_fn(|a| d[a] - along * s[a]);
                (dist(x, *w), t)
            })
            .collect();
        let delta = near.iter().map(|n| n.0).fold(0.0, f64::max);
        // u_tau so the nodes' weighted speeds make the port's
        let mut re_tau = 180.0;
        for _ in 0..50 {
            let mean = near.iter().zip(&pull).map(|(n, w)| w * developed(n.0 / delta, re_tau)[0]).sum::<f64>() / cells;
            re_tau = ub / mean * delta * lat.dx / nu;
        }
        let ut = re_tau * nu / (delta * lat.dx) / c; // lattice units
        f.re_tau[p] = Some(re_tau);
        let e0 = f.eddies.len();
        let n0 = f.nodes.len();
        let mut planned = 0.0;
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        let mut smin = f64::INFINITY;
        for (i, (&r, &(d, t))) in mine.iter().zip(&near).enumerate() {
            let v = developed(d / delta, re_tau);
            let sigma = (v[5].powf(1.5) / v[6] * delta / re_tau).min(KAPPA * delta).max(1.0);
            smin = smin.min(sigma);
            let x = pos(r);
            for a in 0..3 {
                lo[a] = lo[a].min(x[a] - sigma);
                hi[a] = hi[a].max(x[a] + sigma);
            }
            let tn = norm(t);
            let w: V3 = if tn > 1e-9 { t.map(|v| v / tn) } else { perpendicular(s) };
            let z = cross(s, w);
            // the stresses in the frame (s, w, z), u_tau^2 times
            let (uu, vv, ww, uv) = (v[1], v[2], v[3], v[4]);
            let a11 = uu.sqrt();
            let a21 = uv / a11;
            let a22 = (vv - a21 * a21).max(0.0).sqrt();
            let a33 = ww.sqrt();
            let a = [[a11, 0.0, 0.0], [a21, a22, 0.0], [0.0, 0.0, a33]];
            let frame = [s, w, z];
            // M = F a: row i, column j = sum_k F[k][i] a[k][j]
            let m = |i: usize, j: usize| ut * (0..3).map(|k| frame[k][i] * a[k][j]).sum::<f64>();
            let mean = s.map(|v| v * developed(d / delta, re_tau)[0] * ut);
            planned += dot(ws[i], mean);
            f.ue[r] = mean.map(|v| v as f32);
            let bits = |v: u32| f32::from_bits(v);
            f.nodes.push([
                x[0] as f32,
                x[1] as f32,
                x[2] as f32,
                sigma as f32,
                mean[0] as f32,
                mean[1] as f32,
                mean[2] as f32,
                bits(r as u32),
                m(0, 0) as f32,
                m(0, 1) as f32,
                m(0, 2) as f32,
                0.0,
                m(1, 0) as f32,
                m(1, 1) as f32,
                m(1, 2) as f32,
                0.0,
                m(2, 0) as f32,
                m(2, 1) as f32,
                m(2, 2) as f32,
                bits(f.ports.len() as u32),
                ws[i][0] as f32,
                ws[i][1] as f32,
                ws[i][2] as f32,
                0.0,
            ]);
        }
        let vb: f64 = (0..3).map(|a| hi[a] - lo[a]).product();
        let n = (vb / smin.powi(3)).ceil() as usize;
        let mut seed = 0x9e3779b9u32 ^ (f.ports.len() as u32).wrapping_mul(0x85ebca6b);
        let port = f.ports.len() as u32;
        for _ in 0..n {
            let x: V3 = std::array::from_fn(|a| lo[a] + unit(&mut seed) * (hi[a] - lo[a]));
            let signs = pcg(&mut seed) & 7;
            f.eddies.push([x[0] as f32, x[1] as f32, x[2] as f32, f32::from_bits(port | signs << 16)]);
            f.seeds.push(pcg(&mut seed));
        }
        let bits32 = |v: usize| f32::from_bits(v as u32);
        f.flux.push([bits32(n0), bits32(f.nodes.len()), planned as f32, planned as f32]);
        let uc = ub / c; // cells per step: the bulk speed
        let bits = |v: usize| f32::from_bits(v as u32);
        f.ports.push([
            lo[0] as f32,
            lo[1] as f32,
            lo[2] as f32,
            bits(e0),
            hi[0] as f32,
            hi[1] as f32,
            hi[2] as f32,
            bits(f.eddies.len()),
            (s[0] * uc) as f32,
            (s[1] * uc) as f32,
            (s[2] * uc) as f32,
            ((vb / n as f64).sqrt() * 1.5f64.powf(1.5)) as f32,
        ]);
    }
    Ok(f)
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}
fn dist(a: V3, b: V3) -> f64 {
    norm(std::array::from_fn(|i| a[i] - b[i]))
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
/// A unit vector across `s`.
fn perpendicular(s: V3) -> V3 {
    let e = if s[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let t = cross(s, e);
    t.map(|v| v / norm(t))
}
