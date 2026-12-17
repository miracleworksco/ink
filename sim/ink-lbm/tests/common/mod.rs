//! Helpers the test files share.
#![allow(dead_code)]

use ink_core::eval::Ctx;
use ink_core::graph::{Graph, NodeId, UnOp, Var};
use ink_core::tape::Tape;

/// An adapter to run on (a software one if no other): none fails the test.
/// Tests share it at once, as the unit tests do: a process opens one device
/// per adapter (`gpu::device`), so lattices queue on it rather than
/// time-slice separate devices, and the small ones here leave it idle
/// between their dispatches (regressions.rs on a GB300: 93 s one test at a
/// time, 13 s at once).
pub fn gpu() {
    if let Err(e) = ink_lbm::gpu_available() {
        panic!("no adapter to run on: {e}");
    }
}

pub fn tape(build: impl FnOnce(&mut Graph, [NodeId; 3]) -> NodeId) -> Tape {
    let mut g = Graph::new();
    let xyz = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let root = build(&mut g, xyz);
    Tape::new(&g, root)
}

/// Fluid throughout a box with its low corner at the origin.
pub fn filled_box(hi: [f64; 3], h: f64, viscosity: f64, density: f64) -> ink_lbm::Setup {
    ink_lbm::Setup::new(tape(|g, _| g.constant(-1.0)), [0.0; 3], hi, h, viscosity, density)
}

pub fn periodic_box(hi: [f64; 3], h: f64, viscosity: f64, density: f64) -> ink_lbm::Setup {
    let mut s = filled_box(hi, h, viscosity, density);
    s.faces = [[ink_lbm::Face::Periodic; 2]; 3];
    s
}

/// A 4 x 4 mm duct fed at 10 mm/s, with free-slip sides and a pressure outlet.
pub fn velocity_duct() -> ink_lbm::Setup {
    use ink_lbm::{Drive, Face, Port};
    let mut s = filled_box([16.0, 4.0, 4.0], 1.0, 0.01, 1000.0);
    // A no-slip wall's rim would take the corner links.
    s.faces[1..].fill([Face::Slip; 2]);
    s.speed = Some(100.0);
    let at = |c: f64, sign: f64| {
        tape(move |g, [x, ..]| {
            let c = g.constant(c);
            let d = g.sub(x, c);
            let k = g.constant(sign);
            g.mul(k, d)
        })
    };
    s.ports.push(Port { name: "in".into(), region: at(1.0, 1.0), drive: Drive::Velocity([10.0, 0.0, 0.0]) });
    s.ports.push(Port { name: "out".into(), region: at(15.0, -1.0), drive: Drive::Pressure(0.0) });
    s
}

/// sqrt(a^2 + b^2) - r.
pub fn circle(g: &mut Graph, a: NodeId, b: NodeId, r: f64) -> NodeId {
    let a2 = g.un(UnOp::Square, a);
    let b2 = g.un(UnOp::Square, b);
    let s = g.add(a2, b2);
    let l = g.un(UnOp::Sqrt, s);
    let r = g.constant(r);
    g.sub(l, r)
}

/// |v - c| - half: negative within `half` of c.
pub fn slab(g: &mut Graph, v: NodeId, c: f64, half: f64) -> NodeId {
    let c = g.constant(c);
    let d = g.sub(v, c);
    let a = g.un(UnOp::Abs, d);
    let k = g.constant(half);
    g.sub(a, k)
}

pub fn ctx() -> Ctx {
    Ctx::new(0.0, vec![])
}

/// A value a field holds per cell.
pub trait Finite: Copy {
    fn finite(&self) -> bool;
}
impl Finite for f32 {
    fn finite(&self) -> bool {
        self.is_finite()
    }
}
impl Finite for [f32; 3] {
    fn finite(&self) -> bool {
        self.iter().all(|v| v.is_finite())
    }
}

/// A field's values in the fluid's `cells` (`Lbm::fluid_cells`,
/// `fluid_cells(&sol)`), with their indices. Fields hold NaN in solid; a
/// lattice that blew up holds it too, so every fluid cell's value must be
/// finite: one that is not fails here rather than drop out of a sum.
pub fn in_fluid<T: Finite>(v: &[T], cells: usize) -> Vec<(usize, T)> {
    assert!(cells > 0, "no fluid cells to read");
    let f: Vec<(usize, T)> = v.iter().copied().enumerate().filter(|(_, v)| v.finite()).collect();
    assert_eq!(f.len(), cells, "{} of the fluid's {cells} cells are not finite", cells as i64 - f.len() as i64);
    f
}

/// A solution's fluid cells.
pub fn fluid_cells(sol: &ink_lbm::Solution) -> usize {
    sol.body.iter().filter(|b| **b != u32::MAX).count()
}

/// sqrt(x^2 + y^2 + z^2) - r, negated: fluid outside a ball of radius r.
pub fn circle3(g: &mut Graph, x: NodeId, y: NodeId, z: NodeId, r: f64) -> NodeId {
    let [x2, y2, z2] = [x, y, z].map(|v| g.un(UnOp::Square, v));
    let s = g.add(x2, y2);
    let s = g.add(s, z2);
    let l = g.un(UnOp::Sqrt, s);
    let r = g.constant(r);
    g.sub(r, l)
}
