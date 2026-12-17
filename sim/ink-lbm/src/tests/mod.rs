//! The solver's tests: each steps a lattice, on a GPU or on lavapipe
//! (the CPU tests skip them, `scripts/cpu_test.py`).

use super::*;
use ink_core::graph::{BinOp, Graph, UnOp, Var};

mod contact;
mod kernels;
mod levels;
mod means;
mod moving;
mod ports;
mod riding;
mod stress;
mod wall_law;

/// A pipe `d` cells across and `len` diameters long, its velocity inlet
/// at `u` mm/s (nu 1 mm^2/s, cells of 1 mm) and a pressure outlet.
fn pipe(d: f64, len: f64, u: f64) -> Setup {
    pipe_along(d, len, u, [1.0, 0.0, 0.0])
}

/// The same along the unit `axis` from the origin.
fn pipe_along(d: f64, len: f64, u: f64, axis: V3) -> Setup {
    let r = d / 2.0;
    let x1 = len * d;
    let mut g = Graph::new();
    let p = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let along = |g: &mut Graph| {
        let t: Vec<_> = (0..3)
            .map(|i| {
                let c = g.constant(axis[i]);
                g.mul(p[i], c)
            })
            .collect();
        let s = g.add(t[0], t[1]);
        g.add(s, t[2])
    };
    let t = along(&mut g);
    // the distance from the axis: |p - (p . a) a|
    let sq: Vec<_> = (0..3)
        .map(|i| {
            let c = g.constant(axis[i]);
            let ta = g.mul(t, c);
            let e = g.sub(p[i], ta);
            g.un(ink_core::graph::UnOp::Square, e)
        })
        .collect();
    let s2 = g.add(sq[0], sq[1]);
    let s2 = g.add(s2, sq[2]);
    let l = g.un(ink_core::graph::UnOp::Sqrt, s2);
    let rr = g.constant(r);
    let f = g.sub(l, rr);
    let lo: V3 = std::array::from_fn(|i| (x1 * axis[i]).min(0.0) - (r + 1.0) * (1.0 - axis[i] * axis[i]).sqrt());
    let hi: V3 = std::array::from_fn(|i| (x1 * axis[i]).max(0.0) + (r + 1.0) * (1.0 - axis[i] * axis[i]).sqrt());
    let mut st = Setup::new(Tape::new(&g, f), lo, hi, 1.0, 1e-3, 1000.0);
    let port = |below: bool| {
        let mut g = Graph::new();
        let p = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let t: Vec<_> = (0..3)
            .map(|i| {
                let c = g.constant(axis[i]);
                g.mul(p[i], c)
            })
            .collect();
        let s = g.add(t[0], t[1]);
        let x = g.add(s, t[2]);
        let c = g.constant(if below { 1.0 } else { x1 - 2.0 });
        let d = if below { g.sub(x, c) } else { g.sub(c, x) };
        Tape::new(&g, d)
    };
    let ua = axis.map(|v| v * u);
    st.ports.push(Port { name: "in".into(), region: port(true), drive: Drive::Velocity(ua) });
    st.ports.push(Port { name: "out".into(), region: port(false), drive: Drive::Pressure(0.0) });
    st.speed = Some(1.3 * u);
    st.initial_velocity = ua;
    st
}

/// A field from its graph over x, y, z.
fn field(build: impl FnOnce(&mut Graph, [ink_core::graph::NodeId; 3]) -> ink_core::graph::NodeId) -> Tape {
    let mut g = Graph::new();
    let p = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let f = build(&mut g, p);
    Tape::new(&g, f)
}

/// Water (nu 1 mm^2/s) through `fluid`, in lo..hi on cells of `h`,
/// periodic along x and y, driven by the acceleration `g` (mm/s^2).
fn water(fluid: Tape, lo: V3, hi: V3, h: f64, g: V3, u: f64) -> Setup {
    let mut s = Setup::new(fluid, lo, hi, h, 1e-3, 1000.0);
    s.faces[0] = [Face::Periodic; 2];
    s.faces[1] = [Face::Periodic; 2];
    s.accel = g;
    s.speed = Some(u);
    s.tol = 1e-6;
    s
}

/// A box's distance (a bound: the largest of its slabs'), `lo` to `hi`.
fn box_d(g: &mut Graph, p: [ink_core::graph::NodeId; 3], lo: V3, hi: V3) -> ink_core::graph::NodeId {
    let mut out = None;
    for a in 0..3 {
        let c = g.constant((lo[a] + hi[a]) / 2.0);
        let d = g.sub(p[a], c);
        let ad = g.un(UnOp::Abs, d);
        let half = g.constant((hi[a] - lo[a]) / 2.0);
        let s = g.sub(ad, half);
        out = Some(out.map_or(s, |o| g.max(o, s)));
    }
    out.unwrap()
}

/// A wheel's distance: radius `r` about (`cx`, `cz`) in x and z, `hw`
/// either side of y 0.
fn wheel_d(g: &mut Graph, [x, y, z]: [ink_core::graph::NodeId; 3], cx: f64, cz: f64, r: f64, hw: f64) -> ink_core::graph::NodeId {
    let (cx, cz, r, hw) = (g.constant(cx), g.constant(cz), g.constant(r), g.constant(hw));
    let dx = g.sub(x, cx);
    let dz = g.sub(z, cz);
    let x2 = g.un(UnOp::Square, dx);
    let z2 = g.un(UnOp::Square, dz);
    let s2 = g.add(x2, z2);
    let rr = g.un(UnOp::Sqrt, s2);
    let round = g.sub(rr, r);
    let ay = g.un(UnOp::Abs, y);
    let side = g.sub(ay, hw);
    g.max(round, side)
}

fn spinning_cylinder(viscosity: f64, velocity: V3, omega: f64) -> Setup {
    let mut g = Graph::new();
    let [x, y, _] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let c = g.constant(8.0);
    let dx = g.sub(x, c);
    let dy = g.sub(y, c);
    let x2 = g.un(UnOp::Square, dx);
    let y2 = g.un(UnOp::Square, dy);
    let s2 = g.add(x2, y2);
    let r = g.un(UnOp::Sqrt, s2);
    let r0 = g.constant(4.0);
    let f = g.sub(r0, r);
    let m = g.constant(4.5);
    let region = g.sub(r, m);
    let mut st = Setup::new(Tape::new(&g, f), [0.0; 3], [16.0, 16.0, 4.0], 1.0, viscosity, 1000.0);
    st.faces = [[Face::Periodic; 2]; 3];
    st.speed = Some(100.0);
    st.wall_motion = vec![WallMotion { region: Tape::new(&g, region), velocity, spin: [0.0, 0.0, omega], about: [8.0, 8.0, 0.0] }];
    st
}
