use super::{I, V3, add_o, mul_o};
use ink_core::v3::{cross, dot, unit};

/// An orthographic camera: the picture's right and up in the model, and the way it looks.
/// `u x v = -d`. A picture point `(a, b)` at depth `t` is the model point `a u + b v + t d`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub u: V3,
    pub v: V3,
    pub d: V3,
}

impl Camera {
    /// From the front (-y), x to the right and z up.
    pub const FRONT: Camera = Camera { u: [1.0, 0.0, 0.0], v: [0.0, 0.0, 1.0], d: [0.0, 1.0, 0.0] };
    /// From above (+z), x to the right and y up: above the front view in third angle.
    pub const TOP: Camera = Camera { u: [1.0, 0.0, 0.0], v: [0.0, 1.0, 0.0], d: [0.0, 0.0, -1.0] };
    /// From the right (+x), y to the right and z up: right of the front view in third angle.
    pub const RIGHT: Camera = Camera { u: [0.0, 1.0, 0.0], v: [0.0, 0.0, 1.0], d: [-1.0, 0.0, 0.0] };

    /// The isometric view from the front, right and top.
    pub fn iso() -> Camera {
        Camera::looking(unit([-1.0, 1.0, -1.0]))
    }

    /// Looking along `d` with z up in the picture (falling back to y up when looking nearly along z).
    pub fn looking(d: V3) -> Camera {
        let d = unit(d);
        let up = if d[2].abs() < 0.99 { [0.0, 0.0, 1.0] } else { [0.0, 1.0, 0.0] };
        let v = unit(std::array::from_fn(|k| up[k] - dot(up, d) * d[k]));
        // v x (-d) = u
        let u = cross(v, d.map(|x| -x));
        Camera { u, v, d }
    }

    pub fn point(&self, p: [f64; 2], t: f64) -> V3 {
        std::array::from_fn(|k| p[0] * self.u[k] + p[1] * self.v[k] + t * self.d[k])
    }

    pub fn project(&self, w: V3) -> ([f64; 2], f64) {
        ([dot(w, self.u), dot(w, self.v)], dot(w, self.d))
    }

    /// The picture's box and depth range of a model box.
    pub fn window(&self, lo: V3, hi: V3) -> ([f64; 2], [f64; 2], (f64, f64)) {
        let (mut a, mut b, mut t) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2], (f64::INFINITY, f64::NEG_INFINITY));
        for c in 0..8 {
            let w: V3 = std::array::from_fn(|k| if c >> k & 1 == 1 { hi[k] } else { lo[k] });
            let (p, d) = self.project(w);
            for k in 0..2 {
                a[k] = a[k].min(p[k]);
                b[k] = b[k].max(p[k]);
            }
            t = (t.0.min(d), t.1.max(d));
        }
        (a, b, t)
    }

    /// The depths within `t` at which a ray through the picture's box `a` by `b` can be in the
    /// model's box `lo` to `hi`: None where none can. A ray seen slanting through a part (an
    /// isometric view of a plate) is in its box over a short stretch of the part's depths.
    pub(super) fn clip(&self, a: (f64, f64), b: (f64, f64), t: (f64, f64), (lo, hi): (V3, V3)) -> Option<(f64, f64)> {
        let (mut t0, mut t1) = t;
        for k in 0..3 {
            let s = add_o(mul_o(I::new(a.0, a.1), I::point(self.u[k])), mul_o(I::new(b.0, b.1), I::point(self.v[k])));
            let dk = self.d[k];
            if dk == 0.0 {
                if s.hi < lo[k] || s.lo > hi[k] {
                    return None;
                }
                continue;
            }
            // `lo <= s + t dk <= hi`. The box is padded far beyond these quotients' rounding.
            let (x, y) = ((lo[k] - s.hi) / dk, (hi[k] - s.lo) / dk);
            t0 = t0.max(x.min(y));
            t1 = t1.min(x.max(y));
        }
        (t0 < t1).then_some((t0, t1))
    }

    /// The model box enclosing a box of the picture and of depth.
    pub(super) fn enclosing(&self, a: (f64, f64), b: (f64, f64), t: (f64, f64)) -> [I; 3] {
        std::array::from_fn(|k| {
            let term = |r: (f64, f64), x: f64| mul_o(I::new(r.0, r.1), I::point(x));
            add_o(add_o(term(a, self.u[k]), term(b, self.v[k])), term(t, self.d[k]))
        })
    }
}
