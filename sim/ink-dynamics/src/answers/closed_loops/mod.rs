//! Closed loops: a loop's closure is a coupling of links' lines, `(vec "link" P U)`, which push as they pull. Each mechanism is held to
//! Newton's and Euler's equations written body by body with every pin's force unknown (`Free`), which shares nothing with how the
//! model finds them (Kane's projection for the effort, the passive joints' balances for the closure's forces).

mod invariance;
mod mechanisms;
mod singularities;

use super::doc;
use crate::{Model, build_states, gravity};

/// What std's kinds would be. A pin closing a loop: its two parts turn about F's z through its origin, and it holds them together
/// across it, its tensions the force on B along F's x and y. A rigid link pinned at P on A and at Q on B: its tension pulls them
/// together (below 0, it pushes them apart).
pub(super) const KINDS: &str = r#"(fn pin (f)
  (lambda (fa fb sa sb)
    (relation pin (couple (vec (vec "link" (get f "origin") (get f "x")) (vec "link" (get f "origin") (get f "y"))) 0))))
(fn pin-link (p q)
  (lambda (fa fb sa sb)
    (relation pin-link (couple (vec (vec "link" q (unit (- p q)))) 0))))"#;

pub(super) const WORLD: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

pub(super) type V2 = [f64; 2];

pub(super) fn at(angle: f64) -> V2 {
    [angle.cos(), angle.sin()]
}

pub(super) fn across(angle: f64) -> V2 {
    [-angle.sin(), angle.cos()]
}

pub(super) fn sum<const N: usize>(a: [f64; N], b: [f64; N]) -> [f64; N] {
    std::array::from_fn(|k| a[k] + b[k])
}

pub(super) fn by<const N: usize>(a: [f64; N], s: f64) -> [f64; N] {
    a.map(|x| s * x)
}

pub(super) fn dot2(a: V2, b: V2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

pub(super) fn cross2(p: V2, f: V2) -> f64 {
    p[0] * f[1] - p[1] * f[0]
}

/// A planar body cut free: its mass (g), its moment about its centre (g mm^2), where its centre is (mm), and its centre's and its
/// own acceleration (mm/s^2, rad/s^2).
pub(super) struct Body {
    pub(super) m: f64,
    pub(super) i: f64,
    pub(super) c: V2,
    pub(super) a: V2,
    pub(super) alpha: f64,
}

/// One unknown, and what it does to each body it acts on.
pub(super) enum Unknown {
    /// A force along `dir` on body `on` at `at`.
    Force { on: usize, at: V2, dir: V2 },
    /// A moment on body `on`.
    Moment { on: usize },
}

/// Bodies cut free in a plane: three equations each (N, N, N mm about its centre), gravity `g` in mm/s^2.
pub(super) struct Free {
    pub(super) bodies: Vec<Body>,
    pub(super) unknowns: Vec<Unknown>,
    pub(super) g: V2,
}

impl Free {
    /// A pin at `p`: a force on `on` and its opposite on `from` (None: the ground). Its two unknowns' index.
    pub(super) fn pin(&mut self, from: Option<usize>, on: usize, p: V2) -> usize {
        let first = self.unknowns.len();
        for dir in [[1.0, 0.0], [0.0, 1.0]] {
            self.push(from, on, p, p, dir);
        }
        first
    }

    /// A force along `dir` on `on` at `q`, its opposite on `from` at `p` (a pin's component, a link's pull, a guide's push).
    pub(super) fn push(&mut self, from: Option<usize>, on: usize, p: V2, q: V2, dir: V2) -> usize {
        self.unknowns.push(Unknown::Force { on, at: q, dir });
        self.unknowns.push(match from {
            Some(b) => Unknown::Force { on: b, at: p, dir: by(dir, -1.0) },
            None => Unknown::Force { on: usize::MAX, at: p, dir },
        });
        self.unknowns.len() - 2
    }

    pub(super) fn moment(&mut self, on: usize) -> usize {
        self.unknowns.push(Unknown::Moment { on });
        self.unknowns.push(Unknown::Moment { on: usize::MAX });
        self.unknowns.len() - 2
    }

    /// Each unknown's value: `unknowns` holds each as itself and its reaction, so unknown k is entry 2 k's.
    pub(super) fn solve(&self) -> Vec<f64> {
        let (n, rows) = (self.unknowns.len() / 2, 3 * self.bodies.len());
        assert_eq!(n, rows, "as many unknowns as equations");
        let mut a = vec![vec![0.0; n + 1]; rows];
        for (k, u) in self.unknowns.iter().enumerate() {
            match *u {
                Unknown::Force { on, at, dir } if on != usize::MAX => {
                    let arm = sum(at, by(self.bodies[on].c, -1.0));
                    a[3 * on][k / 2] += dir[0];
                    a[3 * on + 1][k / 2] += dir[1];
                    a[3 * on + 2][k / 2] += arm[0] * dir[1] - arm[1] * dir[0];
                }
                Unknown::Moment { on } if on != usize::MAX => a[3 * on + 2][k / 2] += 1.0,
                _ => {}
            }
        }
        for (b, body) in self.bodies.iter().enumerate() {
            a[3 * b][n] = 1e-6 * body.m * (body.a[0] - self.g[0]);
            a[3 * b + 1][n] = 1e-6 * body.m * (body.a[1] - self.g[1]);
            a[3 * b + 2][n] = 1e-6 * body.i * body.alpha;
        }
        gauss(a)
    }
}

/// Gaussian elimination with partial pivoting of the augmented rows.
fn gauss(mut a: Vec<Vec<f64>>) -> Vec<f64> {
    let n = a.len();
    for k in 0..n {
        let p = (k..n).max_by(|&i, &j| a[i][k].abs().total_cmp(&a[j][k].abs())).unwrap();
        a.swap(k, p);
        assert!(a[k][k].abs() > 1e-12, "a singular reference");
        for i in k + 1..n {
            let f = a[i][k] / a[k][k];
            for j in k..=n {
                a[i][j] -= f * a[k][j];
            }
        }
    }
    let mut x = vec![0.0; n];
    for k in (0..n).rev() {
        x[k] = (a[k][n] - (k + 1..n).map(|j| a[k][j] * x[j]).sum::<f64>()) / a[k][k];
    }
    x
}

pub(super) fn bar(mass: f64, len: f64) -> [[f64; 3]; 3] {
    [[0.0; 3], [0.0, mass * len * len / 12.0, 0.0], [0.0, 0.0, mass * len * len / 12.0]]
}

/// A four-bar: crank a (ground pivot at the origin), coupler b, rocker c (ground pivot at (d, 0)), each a bar of mass m with its
/// centre at its middle. Validation's P3 (the reference table's crank-rocker at 10 rad/s) is DIMS and MASSES.
pub(super) const DIMS: [f64; 4] = [100.0, 400.0, 300.0, 350.0];
pub(super) const MASSES: [f64; 3] = [200.0, 800.0, 600.0];
/// Benchmark 32's (kernel/benchmarks/32-four-bar.ink): crank 15, coupler 60, rocker 50, ground 55.
pub(super) const BENCH: [f64; 4] = [15.0, 60.0, 50.0, 55.0];

pub(super) const PINNED: &str = "(relate coupler rocker (pin (frame-of rocker pin)))";
pub(super) const JOINTS: [&str; 3] = ["root/f/crank", "root/f/coupler", "root/f/rocker"];

/// The linkage written as joints: the crank an actuator, the coupler on a joint on the crank's pin, the rocker on a joint on the
/// ground, each passive joint's angle the loop's closed form, and a pin closing the loop where the coupler meets the rocker.
pub(super) fn fourbar(dims: [f64; 4], gravity: &str, place: &str, crank: &str, close: &str, tail: &str) -> String {
    let [a, b, c, d] = dims;
    format!(
        r#"(import "std") (gravity {gravity}) (t-span 0 0.6s)
{KINDS}
(def a {a}) (def b {b}) (def c {c}) (def o4 {d})
(fn bar-shape (length) (box length 4 4))
(body crank (shape (move (bar-shape {a}) {} 0 0)) (attr density 1g/cm3) (frame pin (at (move {a} 0 0))))
(body coupler (shape (move (bar-shape {b}) {} 0 0)) (attr density 1g/cm3) (frame pin (at (move {b} 0 0))) (frame mid (at (move {} 0 0))))
(body rocker (shape (move (bar-shape {c}) {} 0 0)) (attr density 1g/cm3) (frame pin (at (move {c} 0 0))) (frame mid (at (move {} 0 0))))
(fn ax (p) (* a (cos (deg->rad p))))
(fn ay (p) (* a (sin (deg->rad p))))
(fn ee (p) (sqrt (+ (square (- o4 (ax p))) (square (ay p)))))
(fn th3 (p) (+ (atan2 (neg (ay p)) (- o4 (ax p))) (acos (/ (- (+ (* b b) (square (ee p))) (* c c)) (* 2 b (ee p))))))
(fn bx (p) (+ (ax p) (* b (cos (th3 p)))))
(fn by (p) (+ (ay p) (* b (sin (th3 p)))))
(fn th4 (p) (atan2 (by p) (- (bx p) o4)))
(assembly (fourbar (p 0))
  (instance crank crank (at) (turn z p) (effort-limits -1e6N*mm 1e6N*mm))
  (instance coupler coupler (frame-of crank pin) (turn z (- (rad->deg (th3 p)) p)))
  (instance rocker rocker (at (move o4 0 0)) (turn z (rad->deg (th4 p))))
  {close})
(assembly root (instance f (fourbar {crank}) {place}))
{tail}"#,
        a / 2.0,
        b / 2.0,
        b / 2.0,
        c / 2.0,
        c / 2.0
    )
}

pub(super) fn exact(m: &mut Model, dims: [f64; 4], masses: [f64; 3]) {
    for ((path, mass), len) in JOINTS.iter().zip(masses).zip(dims) {
        m.set_mass(path, mass, [len / 2.0, 0.0, 0.0], bar(mass, len));
    }
}

/// The coupler's and the rocker's angle, rate and acceleration at the crank's (th, w, al): the closed form, and the loop's
/// velocity and acceleration equations solved.
fn fourbar_motion(dims: [f64; 4], [th, w, al]: [f64; 3]) -> [[f64; 3]; 3] {
    let [a, b, c, d] = dims;
    let (ax, ay) = (a * th.cos(), a * th.sin());
    let e = ((d - ax).powi(2) + ay * ay).sqrt();
    let th3 = (-ay).atan2(d - ax) + ((b * b + e * e - c * c) / (2.0 * b * e)).acos();
    let th4 = (ay + b * th3.sin()).atan2(ax + b * th3.cos() - d);
    let two = |rhs: V2| -> V2 {
        // -b sin th3 x + c sin th4 y = rhs[0]; b cos th3 x - c cos th4 y = rhs[1].
        let (p, q, r, s) = (-b * th3.sin(), c * th4.sin(), b * th3.cos(), -c * th4.cos());
        let det = p * s - q * r;
        [(rhs[0] * s - q * rhs[1]) / det, (p * rhs[1] - r * rhs[0]) / det]
    };
    let [w3, w4] = two([a * w * th.sin(), -a * w * th.cos()]);
    let [al3, al4] = two([
        a * al * th.sin() + a * w * w * th.cos() + b * w3 * w3 * th3.cos() - c * w4 * w4 * th4.cos(),
        -a * al * th.cos() + a * w * w * th.sin() + b * w3 * w3 * th3.sin() - c * w4 * w4 * th4.sin(),
    ]);
    [[th, w, al], [th3, w3, al3], [th4, w4, al4]]
}

/// The point at `r` along a bar turning at (th, w, al) about a pivot accelerating at `a0`: its acceleration.
pub(super) fn point_acc(a0: V2, [th, w, al]: [f64; 3], r: f64) -> V2 {
    sum(a0, sum(by(across(th), r * al), by(at(th), -r * w * w)))
}

pub(super) struct FourBar {
    /// The crank's torque (N mm); the ground's force on the crank at A, the crank's on the coupler at B, the coupler's on the rocker
    /// at C, the ground's on the rocker at D (N); the three angles.
    pub(super) tau: f64,
    pub(super) pins: [V2; 4],
    pub(super) th: [f64; 3],
}

/// The four-bar's nine equations, one body at a time, with gravity `g` (mm/s^2) in its plane.
pub(super) fn fourbar_free(dims: [f64; 4], masses: [f64; 3], crank: [f64; 3], g: V2) -> FourBar {
    let [a, b, c, d] = dims;
    let [m2, m3, m4] = fourbar_motion(dims, crank);
    let (pa, pb, pd) = ([0.0, 0.0], by(at(m2[0]), a), [d, 0.0]);
    let pc = sum(pb, by(at(m3[0]), b));
    let ab = point_acc([0.0; 2], m2, a);
    let body = |mass: f64, len: f64, pivot: V2, a0: V2, m: [f64; 3]| Body {
        m: mass,
        i: mass * len * len / 12.0,
        c: sum(pivot, by(at(m[0]), len / 2.0)),
        a: point_acc(a0, m, len / 2.0),
        alpha: m[2],
    };
    let mut free = Free { bodies: vec![body(masses[0], a, pa, [0.0; 2], m2), body(masses[1], b, pb, ab, m3), body(masses[2], c, pd, [0.0; 2], m4)], unknowns: Vec::new(), g };
    let (ia, ib, ic, id) = (free.pin(None, 0, pa), free.pin(Some(0), 1, pb), free.pin(Some(1), 2, pc), free.pin(None, 2, pd));
    let it = free.moment(0);
    let x = free.solve();
    let pin = |i: usize| [x[i / 2], x[i / 2 + 1]];
    FourBar { tau: x[it / 2], pins: [pin(ia), pin(ib), pin(ic), pin(id)], th: [m2[0], m3[0], m4[0]] }
}

pub(super) fn states(src: &str) -> Model {
    let doc = doc(src);
    build_states(&doc.reloader().unwrap(), "root", gravity(&doc).expect("a gravity")).unwrap_or_else(|e| panic!("{} ({:?})", e.message, e.hint))
}

/// Trial 9's lid: a servo's horn (12 mm, at (28, -22)) and a 31 mm link lift a lid hinged at the origin by a lug 40 mm along it.
pub(super) const LID: (V2, f64, f64, f64) = ([28.0, -22.0], 12.0, 40.0, 31.0);
pub(super) const LINE: &str = r#"(relate horn lid (pin-link (get (frame-of horn tip) "origin") (get (frame-of lid lug) "origin")))"#;

pub(super) fn lid(link: &str, motion: &str, tail: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
{KINDS}
(def sx 28) (def sy -22) (def horn 12) (def lug 40) (def rod 31)
(body horn (shape (move (box 12 4 3) 6 0 0)) (attr mass 2g) (frame tip (at (move 12 0 0))))
(body lid (shape (move (box 120 3 80) 60 0 0)) (attr mass 150g) (frame lug (at (move 40 0 0))))
(body link (shape (move (box 31 3 3) 15.5 0 0)) (attr mass 1.5g) (frame eye (at (move 31 0 0))))
(fn kx (a) (+ sx (* horn (cos (deg->rad a)))))
(fn ky (a) (+ sy (* horn (sin (deg->rad a)))))
(fn lift (a) (+ (atan2 (ky a) (kx a)) (acos (/ (- (+ (* lug lug) (square (kx a)) (square (ky a))) (* rod rod)) (* 2 lug (sqrt (+ (square (kx a)) (square (ky a)))))))))
(fn slant (a) (atan2 (- (* lug (sin (lift a))) (ky a)) (- (* lug (cos (lift a))) (kx a))))
(assembly (flap (a 0))
  (instance horn horn (at (move sx sy 0)) (turn z a) (effort-limits -300N*mm 300N*mm))
  (instance lid lid (at) (turn z (rad->deg (lift a))))
  {link})
(assembly root (instance e (flap {motion})))
{tail}"#
    )
}
