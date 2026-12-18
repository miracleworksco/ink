//! A small analytical model built by hand with exact double-precision ray truth.
//!
//! Four 8 mm bodies (holed ball, 4-hole plate, 10 nm sheet + 1 µm shim, V-groove block),
//! one 4 m far-corner ball, and an optional thick block with omitted interior boxes
//! (`with_block`), placed with rotations. The ball and plate each have one refused octant
//! marched from their `Changing` formulas via `Shapes`.
#![allow(dead_code)]
use ink_viewport::compiled::{Changing, Step};
use ink_viewport::lit::looks::{self, Tables};
use ink_viewport::scene::*;
use ink_viewport::shapes::{self, Part, Shapes};

pub type V = [f64; 3];
pub fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[derive(Clone, Copy)]
pub enum Prim {
    Plane(V, f64),
    Sphere(V, f64),
    CylZ([f64; 2], f64),
    Vee(f64, f64, f64),
}

impl Prim {
    pub fn value(&self, x: V) -> f64 {
        match *self {
            Prim::Plane(n, c) => dot(n, x) + c,
            Prim::Sphere(c, r) => (0..3).map(|k| (x[k] - c[k]).powi(2)).sum::<f64>() - r * r,
            Prim::CylZ(c, r) => ((x[0] - c[0]).powi(2) + (x[1] - c[1]).powi(2)).sqrt() - r,
            Prim::Vee(cx, cz, slope) => (x[0] - cx).abs() * slope - (x[2] - cz),
        }
    }

    pub fn roots(&self, o: V, d: V, out: &mut Vec<f64>) {
        let mut quadratic = |a: f64, b: f64, c: f64| {
            if a == 0.0 {
                if b != 0.0 {
                    out.push(-c / b);
                }
                return;
            }
            let disc = b * b - 4.0 * a * c;
            if disc > 0.0 {
                let v = -0.5 * (b + disc.sqrt().copysign(b));
                out.push(v / a);
                if v != 0.0 {
                    out.push(c / v);
                }
            }
        };
        match *self {
            Prim::Plane(n, c) => quadratic(0.0, dot(n, d), dot(n, o) + c),
            Prim::Sphere(c, r) => {
                let oc: V = std::array::from_fn(|k| o[k] - c[k]);
                quadratic(dot(d, d), 2.0 * dot(oc, d), dot(oc, oc) - r * r)
            }
            Prim::CylZ(c, r) => {
                let (ox, oy) = (o[0] - c[0], o[1] - c[1]);
                quadratic(d[0] * d[0] + d[1] * d[1], 2.0 * (ox * d[0] + oy * d[1]), ox * ox + oy * oy - r * r)
            }
            Prim::Vee(cx, cz, slope) => {
                quadratic(0.0, slope * d[0] - d[2], slope * (o[0] - cx) - (o[2] - cz));
                quadratic(0.0, -slope * d[0] - d[2], -slope * (o[0] - cx) - (o[2] - cz));
                quadratic(0.0, d[0], o[0] - cx);
            }
        }
    }
}

pub struct Solid {
    pub prims: Vec<Prim>,
    pub inside: fn(u32) -> bool,
    pub lo: f64,
    pub hi: f64,
}

impl Solid {
    pub fn material(&self, x: V) -> bool {
        (self.inside)(self.prims.iter().enumerate().fold(0, |b, (j, p)| b | ((p.value(x) < 0.0) as u32) << j))
    }
}

pub const SIDE: f64 = 8.0;
pub const FAR: f64 = 4000.0;
pub const THIN: f64 = 1e-4;

pub struct Model {
    pub dump: Dump,
    pub solids: Vec<Solid>,
    /// Per instance: solid index, world-to-body rotation rows, body origin in world.
    pub placed: Vec<(usize, [V; 3], V)>,
}

pub fn rotation(axis: V, degrees: f64) -> [V; 3] {
    let n = dot(axis, axis).sqrt();
    let (x, y, z) = (axis[0] / n, axis[1] / n, axis[2] / n);
    let (s, c) = degrees.to_radians().sin_cos();
    let t = 1.0 - c;
    [[t * x * x + c, t * x * y - s * z, t * x * z + s * y], [t * x * y + s * z, t * y * y + c, t * y * z - s * x], [t * x * z - s * y, t * y * z + s * x, t * z * z + c]]
}

struct Steps(Vec<Step>);
impl Steps {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn push(&mut self, op: u32, a: u32, b: u32, c: u32, v: f64) -> u32 {
        self.0.push(Step { op, a, b, c, v });
        self.0.len() as u32 - 1
    }
    fn k(&mut self, v: f64) -> u32 {
        self.push(0, 0, 0, 0, v)
    }
    fn axis(&mut self, k: u32) -> u32 {
        self.push(1 + k, 0, 0, 0, 0.0)
    }
    fn one(&mut self, op: u32, a: u32) -> u32 {
        self.push(op, a, 0, 0, 0.0)
    }
    fn two(&mut self, op: u32, a: u32, b: u32) -> u32 {
        self.push(op, a, b, 0, 0.0)
    }
}

const SQRT: u32 = 7;
const SQUARE: u32 = 8;
const ADD: u32 = 15;
const SUB: u32 = 16;
const MAX: u32 = 20;

/// Ball with a hole along z: `max(|x - c| - 3, 1 - rho)`.
pub fn ball_formula() -> Changing {
    let mut t = Steps::new();
    let four = t.k(4.0);
    let d: Vec<u32> = (0..3)
        .map(|k| {
            let x = t.axis(k);
            let dx = t.two(SUB, x, four);
            t.one(SQUARE, dx)
        })
        .collect();
    let xy = t.two(ADD, d[0], d[1]);
    let all = t.two(ADD, xy, d[2]);
    let r = t.one(SQRT, all);
    let three = t.k(3.0);
    let ball = t.two(SUB, r, three);
    let rho = t.one(SQRT, xy);
    let one = t.k(1.0);
    let hole = t.two(SUB, one, rho);
    t.two(MAX, ball, hole);
    Changing::new(t.0)
}

/// Plate with 4 holes, slope 1.
pub fn plate_formula() -> Changing {
    let mut t = Steps::new();
    let (x, y, z) = (t.axis(0), t.axis(1), t.axis(2));
    let three = t.k(3.0);
    let five = t.k(5.0);
    let under = t.two(SUB, three, z);
    let over = t.two(SUB, z, five);
    let mut all = t.two(MAX, under, over);
    for (cx, cy, r) in [(2.0, 2.0, 0.8), (6.0, 2.0, 0.8), (2.0, 6.0, 0.8), (6.0, 6.0, 1.1)] {
        let (kx, ky, kr) = (t.k(cx), t.k(cy), t.k(r));
        let dx = t.two(SUB, x, kx);
        let dy = t.two(SUB, y, ky);
        let (sx, sy) = (t.one(SQUARE, dx), t.one(SQUARE, dy));
        let sum = t.two(ADD, sx, sy);
        let rho = t.one(SQRT, sum);
        let hole = t.two(SUB, kr, rho);
        all = t.two(MAX, all, hole);
    }
    Changing::new(t.0)
}

fn plane(n: V, c: f64) -> Quad {
    Quad { c: [c, n[0], n[1], n[2], 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] }
}

fn world_to_body(solid: usize, xf: &[f32; 12]) -> (usize, [V; 3], V) {
    let m = |row: usize, c: usize| xf[row * 4 + c] as f64;
    let det = m(0, 0) * (m(1, 1) * m(2, 2) - m(1, 2) * m(2, 1)) - m(0, 1) * (m(1, 0) * m(2, 2) - m(1, 2) * m(2, 0)) + m(0, 2) * (m(1, 0) * m(2, 1) - m(1, 1) * m(2, 0));
    let back: [V; 3] = std::array::from_fn(|r| {
        std::array::from_fn(|c| {
            let (a, b, p, q) = ((c + 1) % 3, (c + 2) % 3, (r + 1) % 3, (r + 2) % 3);
            (m(a, p) * m(b, q) - m(a, q) * m(b, p)) / det
        })
    });
    (solid, back, std::array::from_fn(|k| xf[k * 4 + 3] as f64))
}

pub fn placement(axis: V, degrees: f64, at: V) -> [f32; 12] {
    let r = rotation(axis, degrees);
    std::array::from_fn(|i| if i % 4 == 3 { at[i / 4] as f32 } else { r[i / 4][i % 4] as f32 })
}

pub const MOMENTS: usize = 6;
pub fn moment(m: &Model, k: usize) -> Vec<[f32; 12]> {
    let f = k as f64;
    let mut xf: Vec<[f32; 12]> = m.dump.instances.iter().map(|i| i.xf).collect();
    xf[0] = placement([0.0, 0.0, 1.0], 20.0 * f, [-5.0 * f, -1.5 * f, 0.0]);
    xf[1] = placement([1.0, 1.0, 0.0], 40.0 + 30.0 * f, [14.0 - 2.4 * f, 2.0 + 2.4 * f, 1.0]);
    xf[2] = placement([0.0, 0.0, 1.0], 25.0 + 15.0 * f, [0.0, 14.0, 0.0]);
    xf
}

impl Model {
    pub fn placed_at(&mut self, xf: &[[f32; 12]]) {
        self.placed = xf.iter().zip(&self.dump.instances).map(|(x, i)| world_to_body(i.body as usize, x)).collect();
    }

    pub fn new() -> Model {
        Model::build(false)
    }

    pub fn with_block() -> Model {
        Model::build(true)
    }

    /// Formulas for the two bodies that have refused octants (ball = 0, plate = 1).
    pub fn refused_parts() -> Vec<Part> {
        vec![
            Part {
                body: 0,
                name: "ball".into(),
                lo: [0.0; 3],
                hi: [SIDE as f32; 3],
                formula: ball_formula(),
                paint: None,
                own: vec![],
                named: vec![],
                windows: vec![],
                sets: vec![],
            },
            Part {
                body: 1,
                name: "plate".into(),
                lo: [0.0; 3],
                hi: [SIDE as f32; 3],
                formula: plate_formula(),
                paint: None,
                own: vec![],
                named: vec![],
                windows: vec![],
                sets: vec![],
            },
        ]
    }

    /// Build a `Scene` and `Tables` with default grey looks (or `clear_body` made clear),
    /// attaching the refused-octant formulas.
    pub fn scene_and_tables(&self, clear_body: Option<u32>) -> (Scene, Tables) {
        let stores = vec![None; self.dump.bodies.len()];
        let mut s = Scene::build(&self.dump, &stores, Anchor::Block(3)).unwrap();
        let body_looks: Vec<[f32; 6]> = (0..self.dump.bodies.len() as u32).map(|b| [0.55, 0.55, 0.55, 0.0, 0.4, if clear_body == Some(b) { 1.0 } else { 0.0 }]).collect();
        let mut tables = looks::of_bodies(&self.dump, &s, &body_looks);
        let shapes = Shapes { t0: 0.0, t1: 1.0, parts: Self::refused_parts(), grids: Default::default() };
        shapes::attach_shapes(&mut s, &mut tables, shapes).unwrap();
        (s, tables)
    }

    fn build(block: bool) -> Model {
        let ball = Solid { prims: vec![Prim::Sphere([4.0; 3], 3.0), Prim::CylZ([4.0, 4.0], 1.0)], inside: |b| b & 1 != 0 && b & 2 == 0, lo: 0.0, hi: SIDE };
        let plate = Solid {
            prims: vec![
                Prim::Plane([0.0, 0.0, -1.0], 3.0),
                Prim::Plane([0.0, 0.0, 1.0], -5.0),
                Prim::CylZ([2.0, 2.0], 0.8),
                Prim::CylZ([6.0, 2.0], 0.8),
                Prim::CylZ([2.0, 6.0], 0.8),
                Prim::CylZ([6.0, 6.0], 1.1),
            ],
            inside: |b| b & 3 == 3 && b & 0b111100 == 0,
            lo: 0.0,
            hi: SIDE,
        };
        let sheets = Solid {
            prims: vec![
                Prim::Plane([0.0, 0.0, 1.0], -1.0),
                Prim::Plane([0.0, 0.0, -1.0], 2.0),
                Prim::Plane([0.0, 0.0, 1.0], -2.00001),
                Prim::Plane([0.0, 0.0, -1.0], 5.0),
                Prim::Plane([0.0, 0.0, 1.0], -5.001),
            ],
            inside: |b| b & 1 != 0 || b & 6 == 6 || b & 24 == 24,
            lo: 0.0,
            hi: SIDE,
        };
        let groove = Solid { prims: vec![Prim::Plane([0.0, 0.0, 1.0], -6.0), Prim::Vee(4.0, 4.5, 1.5)], inside: |b| b & 3 == 3, lo: 0.0, hi: SIDE };
        let far = Solid { prims: vec![Prim::Sphere([FAR + 0.5; 3], 0.45)], inside: |b| b & 1 != 0, lo: FAR, hi: FAR + 1.0 };
        let mut solids = vec![ball, plate, sheets, groove, far];
        if block {
            solids.push(Solid {
                prims: vec![
                    Prim::Plane([-1.0, 0.0, 0.0], 1.5),
                    Prim::Plane([1.0, 0.0, 0.0], -6.5),
                    Prim::Plane([0.0, -1.0, 0.0], 1.5),
                    Prim::Plane([0.0, 1.0, 0.0], -6.5),
                    Prim::Plane([0.0, 0.0, -1.0], 1.5),
                    Prim::Plane([0.0, 0.0, 1.0], -6.5),
                ],
                inside: |b| b & 63 == 63,
                lo: 0.0,
                hi: SIDE,
            });
        }

        let mut d = Dump { cell: 4.0, ..Dump::default() };
        for (si, solid) in solids.iter().enumerate() {
            let first_atom = d.atoms.len() as u32;
            for p in &solid.prims {
                let mut quad = |q: Quad| {
                    d.quads.push(q);
                    d.quads.len() as i32 - 1
                };
                let atom = match *p {
                    Prim::Plane(n, c) => Atom { p: quad(plane(n, c)), q: -1, k: 0.0 },
                    Prim::Sphere(c, r) => Atom { p: quad(Quad { c: [dot(c, c) - r * r, -2.0 * c[0], -2.0 * c[1], -2.0 * c[2], 1.0, 1.0, 1.0, 0.0, 0.0, 0.0] }), q: -1, k: 0.0 },
                    Prim::CylZ(c, r) => {
                        Atom { p: quad(plane([0.0; 3], -r)), q: quad(Quad { c: [c[0] * c[0] + c[1] * c[1], -2.0 * c[0], -2.0 * c[1], 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0] }), k: 1.0 }
                    }
                    Prim::Vee(cx, cz, slope) => {
                        Atom { p: quad(plane([0.0, 0.0, -1.0], cz)), q: quad(Quad { c: [cx * cx, -2.0 * cx, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0] }), k: slope }
                    }
                };
                d.atoms.push(atom);
            }
            let n = solid.prims.len();
            let qoffset = d.atom_idx.len() as i32;
            d.atom_idx.extend(first_atom..first_atom + n as u32);
            let program = |ops: Vec<u8>, d: &mut Dump| -> u32 {
                let offset = d.ops.len() as i32;
                d.programs.push(Program { offset, count: ops.len() as i32, slots: 0, root: 0, qoffset, qcount: n as i32, closed: 3 });
                d.ops.extend(ops);
                d.programs.len() as u32 - 1
            };
            let mut table = vec![255u8];
            table.extend((0..(1usize << n).div_ceil(8)).map(|byte| (0..8).fold(0u8, |m, bit| m | ((solid.inside)((byte * 8 + bit) as u32) as u8) << bit)));
            let tabled = program(table, &mut d);
            let mut stepped = tabled;
            if si == 1 {
                let mut ops = vec![0u8, 0];
                let step = |kind: u8, a: u8, b: u8, ops: &mut Vec<u8>| -> u8 {
                    ops.extend([kind, a, b]);
                    ops[1] += 1;
                    ops[1] - 1
                };
                let a = step(2, 0, 0, &mut ops);
                let b = step(2, 1, 0, &mut ops);
                let mut all = step(3, a, b, &mut ops);
                for hole in 2..6 {
                    let h = step(2, hole, 0, &mut ops);
                    let not = step(5, h, 0, &mut ops);
                    all = step(3, all, not, &mut ops);
                }
                stepped = program(ops, &mut d);
            }
            let start = d.cells.len() as u32;
            if si == 5 {
                for c in 0..512u32 {
                    let at = [c % 8, c / 8 % 8, c / 64];
                    if at.iter().all(|&k| (1..=6).contains(&k)) && !at.iter().all(|&k| (2..=5).contains(&k)) {
                        let lo = at.map(|k| k as f32);
                        d.cells.push(Cell { lo, hi: lo.map(|v| v + 1.0), program: tabled, lipschitz: 0.0 });
                    }
                }
                d.bodies.push(Body { start, count: d.cells.len() as u32 - start, full: 0, lo: [0.0; 3], hi: [SIDE as f32; 3] });
                continue;
            }
            if si == 4 {
                d.cells.push(Cell { lo: [FAR as f32; 3], hi: [FAR as f32 + 1.0; 3], program: tabled, lipschitz: 0.0 });
                d.bodies.push(Body { start, count: 1, full: 0, lo: [0.0; 3], hi: [4096.0; 3] });
                continue;
            }
            for octant in 0..8u32 {
                let lo: [f32; 3] = std::array::from_fn(|k| 4.0 * (octant >> k & 1) as f32);
                let mut cell = Cell { lo, hi: lo.map(|v| v + 4.0), program: if octant % 2 == 1 { stepped } else { tabled }, lipschitz: 0.0 };
                if octant == 0 {
                    for sub in 0..8u32 {
                        let l: [f32; 3] = std::array::from_fn(|k| 2.0 * (sub >> k & 1) as f32);
                        d.cells.push(Cell { lo: l, hi: l.map(|v| v + 2.0), ..cell });
                    }
                    continue;
                }
                if si < 2 && octant == 7 {
                    d.programs.push(Program { offset: 0, count: 0, slots: 0, root: 0, qoffset: 0, qcount: 0, closed: 0 });
                    cell.program = d.programs.len() as u32 - 1;
                    cell.lipschitz = 1.0;
                    d.compiled.insert(cell.program, (0, u32::MAX));
                }
                d.cells.push(cell);
            }
            d.bodies.push(Body { start, count: d.cells.len() as u32 - start, full: 0, lo: [0.0; 3], hi: [SIDE as f32; 3] });
        }
        let mut places: Vec<(usize, V, f64, V)> = vec![
            (0, [0.0, 0.0, 1.0], 0.0, [0.0, 0.0, 0.0]),
            (0, [1.0, 1.0, 0.0], 40.0, [14.0, 2.0, 1.0]),
            (1, [0.0, 0.0, 1.0], 25.0, [0.0, 14.0, 0.0]),
            (2, [1.0, 0.0, 0.0], 10.0, [14.0, 14.0, 0.0]),
            (3, [0.0, 1.0, 0.0], -15.0, [28.0, 6.0, 0.0]),
            (4, [0.0, 0.0, 1.0], 0.0, [28.0 - FAR, 16.0 - FAR, -FAR]),
        ];
        if block {
            places.push((5, [0.0, 0.0, 1.0], 20.0, [0.0, -20.0, 0.0]));
        }
        let mut placed = Vec::new();
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for (solid, axis, degrees, at) in places {
            let r = rotation(axis, degrees);
            let xf: [f32; 12] = std::array::from_fn(|i| if i % 4 == 3 { at[i / 4] as f32 } else { r[i / 4][i % 4] as f32 });
            d.instances.push(Instance { body: solid as u32, xf });
            placed.push(world_to_body(solid, &xf));
            let (from, to) = (solids[solid].lo as f32, solids[solid].hi as f32);
            for corner in 0..8 {
                for k in 0..3 {
                    let w = (0..3).map(|c| xf[k * 4 + c] * if corner >> c & 1 == 1 { to } else { from }).sum::<f32>() + xf[k * 4 + 3];
                    lo[k] = lo[k].min(w);
                    hi[k] = hi[k].max(w);
                }
            }
        }
        d.lo = lo;
        d.hi = hi;
        Model { dump: d, solids, placed }
    }

    pub fn truth(&self, eye: V, dir: V) -> Option<(f64, usize)> {
        self.truth_and_line(eye, dir).0
    }

    pub fn truth_and_line(&self, eye: V, dir: V) -> (Option<(f64, usize)>, f64) {
        self.truth_among(eye, dir, &|_| true)
    }

    pub fn truth_among(&self, eye: V, dir: V, which: &dyn Fn(usize) -> bool) -> (Option<(f64, usize)>, f64) {
        let mut best: Option<(f64, usize)> = None;
        let mut line = f64::MAX;
        for (ii, (solid, back, at)) in self.placed.iter().enumerate() {
            if !which(ii) {
                continue;
            }
            let rel: V = std::array::from_fn(|k| eye[k] - at[k]);
            let o: V = std::array::from_fn(|c| dot(back[c], rel));
            let d: V = std::array::from_fn(|c| dot(back[c], dir));
            let s = &self.solids[*solid];
            let (mut t_in, mut t_out) = (0f64, f64::MAX);
            for k in 0..3 {
                let (a, b) = ((s.lo - o[k]) / d[k], (s.hi - o[k]) / d[k]);
                t_in = t_in.max(a.min(b));
                t_out = t_out.min(a.max(b));
            }
            if t_out.partial_cmp(&t_in) != Some(std::cmp::Ordering::Greater) {
                continue;
            }
            let mut ts = vec![t_in, t_out];
            let mut found = Vec::new();
            for p in &s.prims {
                p.roots(o, d, &mut found);
            }
            ts.extend(found.into_iter().filter(|&t| t > t_in && t < t_out));
            ts.sort_by(|a, b| a.total_cmp(b));
            let filled: Vec<bool> = ts.windows(2).map(|w| s.material(std::array::from_fn(|k| o[k] + d[k] * 0.5 * (w[0] + w[1])))).collect();
            let mut i = 0;
            while i < filled.len() {
                if !filled[i] {
                    i += 1;
                    continue;
                }
                let from = ts[i];
                while i < filled.len() && filled[i] {
                    i += 1;
                }
                let stay = (ts[i] - from).max(1e-30);
                line = line.min((stay / THIN).max(THIN / stay));
                if stay >= THIN {
                    if best.is_none_or(|b| from < b.0) {
                        best = Some((from, ii));
                    }
                    break;
                }
            }
        }
        (best, line)
    }

    /// The faces of the bodies `which` along the ray, nearest first: how
    /// far, which instance, and whether the ray goes into material there.
    pub fn faces_among(&self, eye: V, dir: V, which: &dyn Fn(usize) -> bool, far: f64) -> (Vec<(f64, usize, bool)>, bool) {
        let (mut faces, mut cut) = (Vec::new(), false);
        for (ii, (solid, back, at)) in self.placed.iter().enumerate() {
            if !which(ii) {
                continue;
            }
            let rel: V = std::array::from_fn(|k| eye[k] - at[k]);
            let o: V = std::array::from_fn(|c| dot(back[c], rel));
            let d: V = std::array::from_fn(|c| dot(back[c], dir));
            let s = &self.solids[*solid];
            let (mut t_in, mut t_out) = (0f64, f64::MAX);
            for k in 0..3 {
                let (a, b) = ((s.lo - o[k]) / d[k], (s.hi - o[k]) / d[k]);
                t_in = t_in.max(a.min(b));
                t_out = t_out.min(a.max(b));
            }
            if t_out.partial_cmp(&t_in) != Some(std::cmp::Ordering::Greater) {
                continue;
            }
            let mut ts = vec![t_in, t_out];
            let mut found = Vec::new();
            for p in &s.prims {
                p.roots(o, d, &mut found);
            }
            ts.extend(found.into_iter().filter(|&t| t > t_in && t < t_out));
            ts.sort_by(|a, b| a.total_cmp(b));
            let filled: Vec<bool> = ts.windows(2).map(|w| s.material(std::array::from_fn(|k| o[k] + d[k] * 0.5 * (w[0] + w[1])))).collect();
            let mut i = 0;
            while i < filled.len() {
                if !filled[i] {
                    i += 1;
                    continue;
                }
                let from = i;
                while i < filled.len() && filled[i] {
                    i += 1;
                }
                let (a, b) = (ts[from], ts[i]);
                if b - a < THIN {
                    continue;
                }
                let begun = from == 0 && a == 0.0;
                cut |= (from == 0 && a < far && !begun) || (i == filled.len() && b < far);
                faces.extend([(a, ii, true), (b, ii, false)].into_iter().filter(|f| f.0 < far && !(begun && f.0 == a)));
            }
        }
        faces.sort_by(|a, b| a.0.total_cmp(&b.0));
        (faces, cut)
    }

    pub fn facing(&self, ii: usize, at: V) -> Option<V> {
        let (solid, back, origin) = &self.placed[ii];
        let rel: V = std::array::from_fn(|k| at[k] - origin[k]);
        let p: V = std::array::from_fn(|c| dot(back[c], rel));
        let s = &self.solids[*solid];
        let mut near: Vec<(f64, usize)> = s.prims.iter().enumerate().map(|(j, q)| (q.value(p).abs(), j)).collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        if near[0].0 > 1e-4 || near.get(1).is_some_and(|n| n.0 < 1e-3) || p.iter().any(|&c| (c - s.lo).abs() < 1e-3 || (c - s.hi).abs() < 1e-3) {
            return None;
        }
        let q = &s.prims[near[0].1];
        let g: V = std::array::from_fn(|k| {
            let (mut a, mut b) = (p, p);
            a[k] += 1e-6;
            b[k] -= 1e-6;
            q.value(a) - q.value(b)
        });
        let w: V = std::array::from_fn(|r| (0..3).map(|c| back[c][r] * g[c]).sum());
        let n = dot(w, w).sqrt();
        (n > 0.0).then(|| w.map(|v| v / n))
    }

    pub fn sure(&self, eye: V, dir: V, right: V, up: V, aside: f64) -> Option<Option<(f64, usize)>> {
        let (centre, line) = self.truth_and_line(eye, dir);
        if line < 3.0 {
            return None;
        }
        let aside = centre.map_or(aside, |hit| aside.max(1.5e-5 / hit.0.max(1e-9)));
        for (a, b) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            let d: V = std::array::from_fn(|k| dir[k] + aside * (a * right[k] + b * up[k]));
            let (other, line) = self.truth_and_line(eye, d);
            if line < 3.0 {
                return None;
            }
            match (centre, other) {
                (None, None) => {}
                (Some(x), Some(y)) if x.1 == y.1 && (x.0 - y.0).abs() <= 5e-5 => {}
                _ => return None,
            }
        }
        Some(centre)
    }
}

pub fn camera_rays(at: [f32; 4], yaw: f32, pitch: f32, zoom: f32, size: (usize, usize)) -> ([f32; 3], Vec<[f32; 3]>, V, V) {
    let pi = std::f32::consts::PI;
    let distance = at[3] / (15.0 * pi / 180.0).sin() * 1.05;
    let (yaw, pitch) = (yaw * pi / 180.0, pitch * pi / 180.0);
    let dir = [pitch.cos() * yaw.cos(), pitch.cos() * yaw.sin(), pitch.sin()];
    let eye: [f32; 3] = std::array::from_fn(|k| at[k] + dir[k] * distance);
    let f = dir.map(|v| -v);
    let n = (f[1] * f[1] + f[0] * f[0]).sqrt();
    let r = [f[1] / n, -f[0] / n, 0.0];
    let u = [r[1] * f[2], -r[0] * f[2], r[0] * f[1] - r[1] * f[0]];
    let (scale, aspect) = ((15.0 * pi / 180.0).tan() / zoom, size.0 as f32 / size.1 as f32);
    let mut dirs = Vec::new();
    for i in 0..size.0 * size.1 {
        let x = (2.0 * ((i % size.0) as f32 + 0.5) / size.0 as f32 - 1.0) * aspect * scale;
        let y = (1.0 - 2.0 * ((i / size.0) as f32 + 0.5) / size.1 as f32) * scale;
        let d: [f32; 3] = std::array::from_fn(|k| f[k] + r[k] * x + u[k] * y);
        let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        dirs.push(d.map(|v| v / l));
    }
    (eye, dirs, r.map(|v| v as f64), u.map(|v| v as f64))
}
