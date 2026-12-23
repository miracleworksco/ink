//! The field of one source element, in closed form or by a rule that converges to rounding.
//!
//! Four elements make every source: a charged disc and a charged rectangle (a magnet's poles, as
//! magnetic surface charge), a circular current and a straight current. Each is written once, over
//! [`Num`]: with `f64` it gives the field, with [`Dual`] the field and its exact derivatives.
//!
//! - Straight current, rectangle: closed form (Biot-Savart; edge logarithms and solid angle).
//! - Circle, disc: a line integral round the rim. Its integrand is analytic and periodic, so the
//!   trapezoid rule converges geometrically, at a rate the point's distance from the rim gives.
//!   Near the rim, Gauss-Legendre panels halving towards it do (`round`). Either takes enough points
//!   for a truncation under a double's rounding, however near. This is the elliptic integral's value
//!   (tests.rs compares them), with none of its cancellation on the axis, and it differentiates term
//!   by term.
//!
//! Each works in lengths over its own size and distance, so no power of one leaves a double's range
//! before the field does. A field that does is marked by an infinite error, never given as none.

use ink_core::V3;
use ink_core::v3::{cross, dot, sub};
use std::f64::consts::{PI, TAU};
use std::ops::{Add, Div, Mul, Neg, Sub};
use std::sync::OnceLock;

/// The vacuum permeability, T m/A (CODATA 2022).
pub const MU0: f64 = 1.256_637_061_27e-6;

/// mu0/4pi for a current in A along mm.
pub(super) const PER_AMP: f64 = MU0 / (4.0 * PI) * 1e3;

/// The length of `v`, whose squares may leave a double's range.
pub fn length(v: V3) -> f64 {
    libm::hypot(libm::hypot(v[0], v[1]), v[2])
}

pub(super) trait Num: Copy + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> + Div<Output = Self> + Neg<Output = Self> {
    fn of(x: f64) -> Self;
    fn value(self) -> f64;
    fn sqrt(self) -> Self;
    fn ln_1p(self) -> Self;
    /// The angle of (x, self).
    fn atan2(self, x: Self) -> Self;
    /// The sizes of the value and of its largest derivative, for a running rounding bound.
    fn sizes(self) -> [f64; 2];
}

impl Num for f64 {
    fn of(x: f64) -> f64 {
        x
    }
    fn value(self) -> f64 {
        self
    }
    fn sqrt(self) -> f64 {
        self.sqrt()
    }
    fn ln_1p(self) -> f64 {
        libm::log1p(self)
    }
    fn atan2(self, x: f64) -> f64 {
        libm::atan2(self, x)
    }
    fn sizes(self) -> [f64; 2] {
        [self.abs(), 0.0]
    }
}

/// A value and its derivatives along the three world axes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Dual(pub f64, pub V3);

impl Dual {
    fn chain(self, v: f64, slope: f64) -> Dual {
        Dual(v, self.1.map(|d| d * slope))
    }
}

impl Add for Dual {
    type Output = Dual;
    fn add(self, o: Dual) -> Dual {
        Dual(self.0 + o.0, std::array::from_fn(|k| self.1[k] + o.1[k]))
    }
}

impl Sub for Dual {
    type Output = Dual;
    fn sub(self, o: Dual) -> Dual {
        Dual(self.0 - o.0, sub(self.1, o.1))
    }
}

impl Mul for Dual {
    type Output = Dual;
    #[allow(clippy::suspicious_arithmetic_impl)] // the product rule
    fn mul(self, o: Dual) -> Dual {
        Dual(self.0 * o.0, std::array::from_fn(|k| self.1[k] * o.0 + self.0 * o.1[k]))
    }
}

impl Div for Dual {
    type Output = Dual;
    #[allow(clippy::suspicious_arithmetic_impl)] // the quotient rule
    fn div(self, o: Dual) -> Dual {
        let q = self.0 / o.0;
        Dual(q, std::array::from_fn(|k| (self.1[k] - q * o.1[k]) / o.0))
    }
}

impl Neg for Dual {
    type Output = Dual;
    fn neg(self) -> Dual {
        Dual(-self.0, self.1.map(|d| -d))
    }
}

impl Num for Dual {
    fn of(x: f64) -> Dual {
        Dual(x, [0.0; 3])
    }
    fn value(self) -> f64 {
        self.0
    }
    fn sqrt(self) -> Dual {
        let r = self.0.sqrt();
        self.chain(r, 0.5 / r)
    }
    fn ln_1p(self) -> Dual {
        self.chain(libm::log1p(self.0), 1.0 / (1.0 + self.0))
    }
    fn atan2(self, x: Dual) -> Dual {
        let s = self.0 * self.0 + x.0 * x.0;
        Dual(libm::atan2(self.0, x.0), std::array::from_fn(|k| (self.1[k] * x.0 - self.0 * x.1[k]) / s))
    }
    fn sizes(self) -> [f64; 2] {
        [self.0.abs(), self.1.iter().fold(0.0, |m, d| d.abs().max(m))]
    }
}

/// A field summed, with the sizes of its terms: rounding moves the sum by a few ulps of those.
#[derive(Clone, Copy)]
pub(super) struct Sum<S> {
    pub b: [S; 3],
    pub terms: [f64; 2],
}

impl<S: Num> Sum<S> {
    pub fn zero() -> Sum<S> {
        Sum { b: [S::of(0.0); 3], terms: [0.0; 2] }
    }

    /// Adds `b`, given along `f`'s axes, its terms' sizes grown by `loose`: how far the rounding of the
    /// places it is worked out from moves it, in ulps. Infinite where `b` left a double's range.
    fn add(&mut self, f: &Frame, b: [S; 3], terms: [f64; 2], loose: f64) {
        for k in 0..3 {
            self.b[k] = self.b[k] + b[0] * S::of(f.axes[0][k]) + b[1] * S::of(f.axes[1][k]) + b[2] * S::of(f.axes[2][k]);
        }
        let held = b.iter().all(|c| c.sizes().iter().all(|s| s.is_finite()));
        // The least is past what an underflow lost.
        let size = |t: f64| if held && !t.is_nan() { t * loose + 1e-290 } else { f64::INFINITY };
        self.terms = [self.terms[0] + size(terms[0]), self.terms[1] + size(terms[1])];
    }

    pub fn add_constant(&mut self, b: V3) {
        self.b = std::array::from_fn(|k| self.b[k] + S::of(b[k]));
        self.terms[0] += length(b);
    }
}

/// A place on a face to this many of its coordinates' ulps is on it.
pub(super) const SNAP: f64 = 8.0 * f64::EPSILON;

/// `q` over the larger of its own size and `own`, that size, and `own` over it.
fn sized<S: Num>(q: [S; 3], own: f64) -> ([S; 3], f64, f64) {
    let size = q.iter().fold(own, |m, c| m.max(c.value().abs()));
    (q.map(|c| c / S::of(size)), size, own / size)
}

fn sizes_of<S: Num>(of: impl IntoIterator<Item = S>) -> [f64; 2] {
    of.into_iter().map(Num::sizes).fold([0.0; 2], |a, s| [a[0] + s[0], a[1] + s[1]])
}

/// A right-handed placement: an origin, mm, and unit x, y, z axes, in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub origin: V3,
    pub axes: [V3; 3],
}

impl Frame {
    pub const WORLD: Frame = Frame { origin: [0.0; 3], axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };

    pub fn at(origin: V3) -> Frame {
        Frame { origin, ..Frame::WORLD }
    }

    /// The world point at local `p`.
    pub fn point(&self, p: V3) -> V3 {
        let d = self.direction(p);
        std::array::from_fn(|k| self.origin[k] + d[k])
    }

    pub fn direction(&self, v: V3) -> V3 {
        std::array::from_fn(|k| v[0] * self.axes[0][k] + v[1] * self.axes[1][k] + v[2] * self.axes[2][k])
    }

    /// World `p` in this frame.
    pub fn local(&self, p: V3) -> V3 {
        let d = sub(p, self.origin);
        self.axes.map(|a| dot(a, d))
    }

    /// `inner`, written in this frame, in the world.
    pub fn compose(&self, inner: &Frame) -> Frame {
        Frame { origin: self.point(inner.origin), axes: inner.axes.map(|a| self.direction(a)) }
    }

    /// The frame `d` along this one's own z.
    pub(super) fn along(&self, d: f64) -> Frame {
        Frame { origin: self.point([0.0, 0.0, d]), axes: self.axes }
    }

    fn local_of<S: Num>(&self, p: [S; 3]) -> [S; 3] {
        let d: [S; 3] = std::array::from_fn(|k| p[k] - S::of(self.origin[k]));
        self.axes.map(|a| d[0] * S::of(a[0]) + d[1] * S::of(a[1]) + d[2] * S::of(a[2]))
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Element {
    /// A disc of radius `r` across the frame's z, charged `sigma` T.
    Disc { at: Frame, r: f64, sigma: f64 },
    /// A rectangle of these half sides along the frame's x and y, charged `sigma` T.
    Rect { at: Frame, half: [f64; 2], sigma: f64 },
    /// A current, A, round the frame's z by its right hand.
    Circle { at: Frame, r: f64, amps: f64 },
    /// A current, A, from `a` to `b`.
    Line { a: V3, b: V3, amps: f64 },
}

/// The most points the trapezoid rule takes round a rim: nearer it, panels take fewer.
const EVEN: f64 = 512.0;

/// Points a panel takes.
const PANEL: usize = 20;

/// Half the width in angle, about the point's own azimuth, over which a rim of radius `r` seen from `rho`
/// off its axis and `z` above it is near: the integrands are analytic in |Im phi| < eta, cosh eta =
/// (r^2 + rho^2 + z^2) / (2 r rho).
fn nearness(r: f64, rho: f64, z: f64) -> f64 {
    let e = ((r - rho) * (r - rho) + z * z) / (2.0 * r * rho);
    if e < 1e8 { libm::log1p(e + (e * (2.0 + e)).sqrt()) } else { 20.0 }
}

/// Sums `f(cos, sin, share of the turn)` round a rim of radius `r` for a point at `x`, `y`, `z` from its middle.
///
/// The trapezoid rule's error on n points is under 2 M / (e^(n h) - 1), M the integrand's largest size on
/// |Im phi| = h < eta: with h = 0.9 eta and a distance to the fifth power at most (the derivatives), M is
/// within `growth` of its size on the rim. Where that takes too many points, panels [0, w], [w, 2w], [2w, 4w]
/// ... each way from the point's azimuth, w at most eta: each is at least 4 times nearer its own middle, by
/// its Bernstein ellipse, than the integrand's nearest singularity, and 4^-39 is no part of a double.
fn round(r: f64, [x, y, z]: V3, mut f: impl FnMut(f64, f64, f64)) {
    let rho = libm::hypot(x, y);
    let eta = nearness(r, rho, z);
    let h = 0.9 * eta;
    let ratio = libm::sinh(0.5 * eta).powi(2) / (libm::sinh(0.95 * eta) * libm::sinh(0.05 * eta));
    let growth = 2.5 * libm::log(ratio.max(1.0)) + 2.0 * h;
    let n = (40.0 + growth) / h;
    if n <= EVEN {
        let points = circle(n as usize + 1);
        let share = 1.0 / points.len() as f64;
        return points.iter().for_each(|&[c, s]| f(c, s, share));
    }
    let (c0, s0) = (x / rho, y / rho);
    let mut panel = |points: &[V3]| {
        for &[c, s, w] in points {
            f(c0 * c - s0 * s, s0 * c + c0 * s, w);
            f(c0 * c + s0 * s, s0 * c - c0 * s, w);
        }
    };
    let mut j = 0;
    while j < HALVINGS && PI / f64::from(1u32 << j) > eta {
        panel(halving(j, false));
        j += 1;
    }
    panel(halving(j, true));
}

/// Panels from the far side to the rim's nearest point: past the last, the point is within a billionth of it.
const HALVINGS: usize = 31;

/// Gauss-Legendre points (cosine, sine, share of the turn) on pi/2^(j+1) to pi/2^j, or from 0 if it is the last.
fn halving(j: usize, last: bool) -> &'static [V3] {
    static TABLES: [[OnceLock<Vec<V3>>; 2]; HALVINGS + 1] = [const { [const { OnceLock::new() }; 2] }; HALVINGS + 1];
    TABLES[j][usize::from(last)].get_or_init(|| {
        let hi = PI / f64::from(1u32 << j);
        let lo = if last { 0.0 } else { 0.5 * hi };
        let half = 0.5 * (hi - lo);
        gauss(PANEL).into_iter().map(|[x, w]| (lo + half * (1.0 + x), w * half / TAU)).map(|(t, w)| [libm::cos(t), libm::sin(t), w]).collect()
    })
}

/// Gauss-Legendre points and weights on [-1, 1].
pub(super) fn gauss(n: usize) -> Vec<[f64; 2]> {
    (0..n)
        .map(|i| {
            let mut x = libm::cos(PI * (i as f64 + 0.75) / (n as f64 + 0.5));
            let mut slope = 0.0;
            for _ in 0..100 {
                let (mut p, mut q) = (1.0, 0.0);
                for k in 0..n {
                    (p, q) = (((2 * k + 1) as f64 * x * p - k as f64 * q) / (k + 1) as f64, p);
                }
                slope = n as f64 * (x * p - q) / (x * x - 1.0);
                let step = p / slope;
                x -= step;
                if step.abs() < 1e-15 {
                    break;
                }
            }
            [x, 2.0 / ((1.0 - x * x) * slope * slope)]
        })
        .collect()
}

/// Points evenly round a circle, their cosines and sines, at least `n` (to `EVEN`) of them.
fn circle(n: usize) -> &'static [[f64; 2]] {
    // 8, 12, 16, 24, 32, ...
    const SIZES: usize = 14;
    static TABLES: [OnceLock<Vec<[f64; 2]>>; SIZES] = [const { OnceLock::new() }; SIZES];
    let size = |i: usize| (if i.is_multiple_of(2) { 8 } else { 12 }) << (i / 2);
    let i = (0..SIZES).find(|&i| size(i) >= n).expect("a table past EVEN");
    TABLES[i].get_or_init(|| {
        let n = size(i);
        (0..n).map(|k| TAU * (k as f64 + 0.5) / n as f64).map(|a| [libm::cos(a), libm::sin(a)]).collect()
    })
}

/// A height above a face, positive, and whether it is below it: one that rounding could have put below is on it.
fn above<S: Num>(z: S, snap: f64) -> (S, bool) {
    match z.value() {
        v if v < -snap => (-z, true),
        v if v < 0.0 => (z - S::of(v), false),
        _ => (z, false),
    }
}

/// ln((R1 + R2 + l) / (R1 + R2 - l)) for an edge of length l whose ends lie t1 and t2 along it from the
/// point, h2 the squared distance to its line: the integral of 1/R along it. And R1 + R2 - l itself,
/// kept accurate as the point nears the edge.
fn edge<S: Num>(t1: S, t2: S, h2: S) -> (S, S) {
    let (r1, r2, l) = ((t1 * t1 + h2).sqrt(), (t2 * t2 + h2).sqrt(), t2 - t1);
    let short = if t1.value() < 0.0 && t2.value() > 0.0 { h2 * (S::of(1.0) / (r1 - t1) + S::of(1.0) / (r2 + t2)) } else { r1 + r2 - l };
    ((S::of(2.0) * l / short).ln_1p(), short)
}

impl Element {
    /// Adds this element's field at `p`, mm, to `sum`, T. Its value on a pole face is the one just outside
    /// (the frame's +z side).
    /// `placed` is the size of the coordinates `p` was worked out from, mm: it is right to a few of their ulps.
    pub fn add<S: Num>(&self, p: [S; 3], placed: f64, sum: &mut Sum<S>) {
        if matches!(self, Element::Disc { sigma: 0.0, .. } | Element::Rect { sigma: 0.0, .. } | Element::Circle { amps: 0.0, .. } | Element::Line { amps: 0.0, .. }) {
            return;
        }
        let world = p.map(Num::value);
        let reach = self.reach(world).max(placed);
        // A place is right to a few ulps of its coordinates, and the field moves by about 1/distance of itself.
        // As near as a billionth of its size, past what `round`'s panels reach, nothing holds; nor where the
        // place is no surer than it is near.
        let near = self.edge_distance(world);
        let loose = if near > 1e-2 * self.too_near() && SNAP * reach < 1e-3 * near { 1.0 + reach / near } else { f64::INFINITY };
        let snap = SNAP * reach;
        match *self {
            Element::Disc { at, r, sigma } => {
                let (q, _, a) = sized(at.local_of(p), r);
                let [x, y, z] = q;
                let (z, below) = above(z, snap / r * a);
                let (rim, z2) = (S::of(a), z * z);
                let (mut b, mut terms) = ([S::of(0.0); 3], [0.0; 2]);
                round(a, [x, y, z].map(Num::value), |c, s, share| {
                    let (c, s) = (S::of(c), S::of(s));
                    let (px, py) = (rim * c - x, rim * s - y);
                    let d = (px * px + py * py + z2).sqrt();
                    let part = S::of(share) / d;
                    let add = [c * part, s * part, (px * c + py * s) * part / (d + z)];
                    b = std::array::from_fn(|k| b[k] + add[k]);
                    let size = sizes_of(add);
                    terms = [terms[0] + size[0], terms[1] + size[1]];
                });
                let k = 0.5 * sigma * a;
                let bz = if below { -b[2] } else { b[2] };
                sum.add(&at, [b[0], b[1], bz].map(|v| v * S::of(k)), terms.map(|t| t * k.abs()), loose);
            }
            Element::Rect { at, half: [a, c], sigma } => {
                let size = a.max(c);
                let (q, s, _) = sized(at.local_of(p), size);
                let [x, y, z] = q;
                let (a, c) = (a / s, c / s);
                let (z, below) = above(z, snap / s);
                let (us, vs) = ([S::of(-a) - x, S::of(a) - x], [S::of(-c) - y, S::of(c) - y]);
                let z2 = z * z;
                let along_v = us.map(|u| edge(vs[0], vs[1], u * u + z2).0);
                let along_u = vs.map(|v| edge(us[0], us[1], v * v + z2).0);
                let over = x.value().abs() <= a && y.value().abs() <= c;
                let mut angle = [S::of(0.0); 4];
                if over && z.value() < a.max(c) {
                    // Near the face and over it: a corner at a time.
                    for (i, w) in angle.iter_mut().enumerate() {
                        let (u, v) = (us[i % 2], vs[i / 2]);
                        let t = (u * v).atan2(z * (u * u + v * v + z2).sqrt());
                        *w = if i == 0 || i == 3 { t } else { -t };
                    }
                } else {
                    // Its two triangles (van Oosterom and Strackee), which keep their digits far away.
                    let corner = |i: usize| [us[usize::from(i == 1 || i == 2)], vs[usize::from(i >= 2)], z];
                    let inner = |p: [S; 3], q: [S; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
                    for (w, t) in angle.iter_mut().zip([[0, 1, 2], [0, 2, 3]]) {
                        let [p, q, r] = t.map(corner);
                        let [lp, lq, lr] = [p, q, r].map(|v| inner(v, v).sqrt());
                        let down = lp * lq * lr + inner(p, q) * lr + inner(p, r) * lq + inner(q, r) * lp;
                        *w = S::of(2.0) * (S::of(4.0 * a * c) * z).atan2(down);
                    }
                }
                let turned = angle[0] + angle[1] + angle[2] + angle[3];
                let k = sigma / (4.0 * PI);
                let b = [along_v[1] - along_v[0], along_u[1] - along_u[0], if below { -turned } else { turned }];
                let terms = sizes_of(along_v.into_iter().chain(along_u).chain(angle));
                sum.add(&at, b.map(|v| v * S::of(k)), terms.map(|t| t * k.abs()), loose);
            }
            Element::Circle { at, r, amps } => {
                let (q, size, a) = sized(at.local_of(p), r);
                let [x, y, z] = q;
                let (rim, z2) = (S::of(a), z * z);
                let (mut b, mut terms) = ([S::of(0.0); 3], [0.0; 2]);
                round(a, q.map(Num::value), |c, s, share| {
                    let (c, s) = (S::of(c), S::of(s));
                    let (px, py) = (rim * c - x, rim * s - y);
                    let d2 = px * px + py * py + z2;
                    let part = S::of(share) / (d2 * d2.sqrt());
                    let add = [c * z * part, s * z * part, (px * c + py * s) * part];
                    b = std::array::from_fn(|k| b[k] + add[k]);
                    let size = sizes_of(add);
                    terms = [terms[0] + size[0], terms[1] + size[1]];
                });
                let k = PER_AMP * TAU * a * (amps / size);
                sum.add(&at, b.map(|v| v * S::of(k)), terms.map(|t| t * k.abs()), loose);
            }
            Element::Line { a, b, amps } => {
                let l = sub(b, a);
                let along = l.map(|v| v / length(l));
                let from = |e: V3| -> [S; 3] { std::array::from_fn(|k| p[k] - S::of(e[k])) };
                let (ra, size, len) = sized(from(a), length(l));
                let rb = from(b).map(|v| v / S::of(size));
                let t = |r: [S; 3]| -(r[0] * S::of(along[0]) + r[1] * S::of(along[1]) + r[2] * S::of(along[2]));
                let round: [S; 3] = std::array::from_fn(|k| {
                    let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                    S::of(along[i]) * ra[j] - S::of(along[j]) * ra[i]
                });
                let h2 = round[0] * round[0] + round[1] * round[1] + round[2] * round[2];
                let (t1, t2) = (t(ra), t(rb));
                let (r1, r2) = ((t1 * t1 + h2).sqrt(), (t2 * t2 + h2).sqrt());
                let (_, short) = edge(t1, t2, h2);
                // (R1 + R2) l / (R1 R2 (R1 R2 + r1.r2)), its last factor ((R1 + R2)^2 - l^2) / 2.
                let k = S::of(2.0 * len * PER_AMP * (amps / size)) * (r1 + r2) / (r1 * r2 * short * (r1 + r2 + S::of(len)));
                let field = round.map(|v| v * k);
                sum.add(&Frame::WORLD, field, sizes_of(field).map(|s| 4.0 * s), loose);
            }
        }
    }

    /// The size of the coordinates its field at `p` is worked out from, mm.
    fn reach(&self, p: V3) -> f64 {
        length(p)
            + match *self {
                Element::Disc { at, r, .. } | Element::Circle { at, r, .. } => length(at.origin) + r,
                Element::Rect { at, half, .. } => length(at.origin) + half[0] + half[1],
                Element::Line { a, b, .. } => length(a) + length(b),
            }
    }

    /// The largest field its parts make from `d` mm off, adding as if all lay one way, T.
    pub fn strength(&self, d: f64) -> f64 {
        match *self {
            Element::Disc { r, sigma, .. } => 0.25 * sigma.abs() * (r / d) * (r / d),
            Element::Rect { half: [a, b], sigma, .. } => sigma.abs() / PI * (a / d) * (b / d),
            Element::Circle { r, amps, .. } => PER_AMP * TAU * (amps.abs() / d) * (r / d),
            Element::Line { a, b, amps } => PER_AMP * (amps.abs() / d) * (length(sub(b, a)) / d),
        }
    }

    /// How far `p` is from its nearest part, mm.
    pub fn distance(&self, p: V3) -> f64 {
        match *self {
            Element::Disc { at, r, .. } => {
                let [x, y, z] = at.local(p);
                libm::hypot((libm::hypot(x, y) - r).max(0.0), z)
            }
            Element::Rect { at, half, .. } => {
                let [x, y, z] = at.local(p);
                length([(x.abs() - half[0]).max(0.0), (y.abs() - half[1]).max(0.0), z])
            }
            Element::Circle { .. } | Element::Line { .. } => self.edge_distance(p),
        }
    }

    /// How far `p` is from where its field has no bound: a pole face's edge, a current's line.
    pub fn edge_distance(&self, p: V3) -> f64 {
        match *self {
            Element::Disc { at, r, .. } | Element::Circle { at, r, .. } => {
                let [x, y, z] = at.local(p);
                libm::hypot(libm::hypot(x, y) - r, z)
            }
            Element::Rect { at, half: [a, b], .. } => {
                let q = at.local(p);
                let side = |u: f64, v: f64, a: f64, b: f64| length([u.abs() - a, (v.abs() - b).max(0.0), q[2]]);
                side(q[0], q[1], a, b).min(side(q[1], q[0], b, a))
            }
            Element::Line { a, b, .. } => {
                let (l, d) = (sub(b, a), sub(p, a));
                let along = l.map(|v| v / length(l));
                let t = dot(d, along).clamp(0.0, length(l));
                length(std::array::from_fn(|k| d[k] - t * along[k]))
            }
        }
    }

    /// Nearer than this to its edge or line, mm, no field is given: the ideal one grows without bound there.
    pub fn too_near(&self) -> f64 {
        match *self {
            Element::Disc { r, .. } | Element::Circle { r, .. } => 1e-6 * r,
            Element::Rect { half: [a, b], .. } => 1e-6 * a.max(b),
            Element::Line { a, b, .. } => 1e-6 * length(sub(b, a)),
        }
    }

    /// A current's moment about `o`, A m^2 (a line's half of r x I dl: a closed path's add to the same about any point).
    pub fn moment(&self, o: V3) -> V3 {
        match *self {
            Element::Circle { at, r, amps } => at.axes[2].map(|v| v * amps * PI * r * r * 1e-6),
            Element::Line { a, b, amps } => cross(sub(a, o), sub(b, a)).map(|v| 0.5 * amps * v * 1e-6),
            _ => [0.0; 3],
        }
    }
}
