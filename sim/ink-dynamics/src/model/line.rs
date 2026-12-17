//! A link's line read as the line alone, from the numbers it is written in.

use super::V3;
use crate::exact::{Exact, two_under};
use ink_core::v3::{add, cross, dot, sub};
use std::array::from_fn;
use std::sync::Arc;

/// A line at a moment: a point on it, its direction of length 1, and their rates over t.
#[derive(Clone, Debug)]
pub(crate) struct Line {
    pub(crate) p: V3,
    pub(crate) u: V3,
    pub(crate) dp: V3,
    pub(crate) du: V3,
    /// A link's line as it is written, which all that is read of it is read from (`Line::link`).
    written: Option<Arc<Written>>,
}

type Whole3 = [Exact; 3];

fn whole(v: V3) -> Whole3 {
    v.map(Exact::of)
}

fn plus(a: &Whole3, b: &Whole3) -> Whole3 {
    from_fn(|k| &a[k] + &b[k])
}

fn less(a: &Whole3, b: &Whole3) -> Whole3 {
    from_fn(|k| &a[k] - &b[k])
}

fn times(a: &Whole3, s: &Exact) -> Whole3 {
    from_fn(|k| &a[k] * s)
}

fn dot_of(a: &Whole3, b: &Whole3) -> Exact {
    (0..3).map(|k| &a[k] * &b[k]).sum()
}

fn cross_of(a: &Whole3, b: &Whole3) -> Whole3 {
    from_fn(|k| &(&a[(k + 1) % 3] * &b[(k + 2) % 3]) - &(&a[(k + 2) % 3] * &b[(k + 1) % 3]))
}

/// A link's line as its numbers give it, each held whole: the point P and the direction R (of any length), their
/// rates, and what every reading of the line is made of.
#[derive(Debug)]
struct Written {
    p: Whole3,
    dp: Whole3,
    r: Whole3,
    dr: Whole3,
    /// D = R . R, its square and its cube.
    d: [Exact; 3],
    /// R . dR: half of D's rate.
    grows: Exact,
    /// |R|^3 dU, dR D - R (R . dR): R's rate with its length's change taken out.
    turned: Whole3,
}

impl Written {
    fn of(p: V3, raw: V3, dp: V3, draw: V3) -> Written {
        let (r, dr) = (whole(raw), whole(draw));
        let (d, grows) = (dot_of(&r, &r), dot_of(&r, &dr));
        let turned = less(&times(&dr, &d), &times(&r, &grows));
        let square = &d * &d;
        let cube = &square * &d;
        Written { p: whole(p), dp: whole(dp), r, dr, d: [d, square, cube], grows, turned }
    }

    /// `n` over |R|^k (k from 1 to 4), each part the float nearest it: over D or its square, or over the root of D or
    /// of its cube.
    fn over(&self, n: &Whole3, k: usize) -> V3 {
        let [d, square, cube] = &self.d;
        from_fn(|i| match k {
            1 => n[i].over_root(d),
            2 => n[i].over(d),
            3 => n[i].over_root(cube),
            _ => n[i].over(square),
        })
    }

    /// Q = P - o.
    fn from(&self, o: V3) -> Whole3 {
        less(&self.p, &whole(o))
    }

    /// dQ = dP - do.
    fn rate_from(&self, d_o: V3) -> Whole3 {
        less(&self.dp, &whole(d_o))
    }

    /// Q x U: Q x R over |R|.
    fn moment(&self, q: &Whole3) -> V3 {
        self.over(&cross_of(q, &self.r), 1)
    }

    /// dQ x U + Q x dU: (dQ x R) D + Q x (|R|^3 dU), over |R|^3.
    fn moment_rate(&self, q: &Whole3, dq: &Whole3) -> V3 {
        self.over(&plus(&times(&cross_of(dq, &self.r), &self.d[0]), &cross_of(q, &self.turned)), 3)
    }

    /// From o to the line's nearest point to it, Q - R (Q . R) / D: Q D - R (Q . R), over D.
    fn arm(&self, q: &Whole3) -> V3 {
        self.over(&less(&times(q, &self.d[0]), &times(&self.r, &dot_of(q, &self.r))), 2)
    }

    /// That arm's rate. With s = Q . R: dQ - (dR s + R ds) / D + R s dD / D^2, dD = 2 R . dR, all over D^2.
    fn arm_rate(&self, q: &Whole3, dq: &Whole3) -> V3 {
        let (s, ds) = (dot_of(q, &self.r), &dot_of(dq, &self.r) + &dot_of(q, &self.dr));
        let grown = &(&s * &self.grows) * &Exact::of(2.0);
        let slid = times(&plus(&times(&self.dr, &s), &times(&self.r, &ds)), &self.d[0]);
        self.over(&plus(&less(&times(dq, &self.d[1]), &slid), &times(&self.r, &grown)), 4)
    }
}

impl Line {
    /// A link's line through `p` along `raw` (of any length), their rates over t `dp` and `draw`: the same line wherever
    /// along it `p` stands, however fast `p` slides along it, however `raw`'s length changes, and wherever what it is
    /// read about stands. None of those is the line's own, and each can be as large as its author likes (a point 2^52 mm
    /// along the line, sliding at 2^88 mm/s, about a pivot 2^52 mm from the world's origin), so none is rounded into
    /// what the line is read as.
    ///
    /// Each thing read of it is a sum of products of its numbers over a power of its direction's length: its direction
    /// U = R / |R| and that's rate, its moment about a point o, (P - o) x U, and that's rate, and its nearest point to
    /// o and that's rate (`Written`). The sum is formed whole (`Exact`) and divided before anything is rounded, and each
    /// part of the answer is the float nearest what the numbers give, on its own. So what lies along the line cancels
    /// before it can be rounded: P x U's two products cancel what P has along U (subtracted after each was rounded, a P
    /// 2^52 mm along a line 0.707 mm from the origin read it 0.5 mm from it), dP x U cancels P's slide, and dU a change
    /// of R's length. And nothing on the way is a float, so nothing on the way is lost under the least of them or past
    /// the largest: a P and a pivot 2^1024 mm apart, a moment of 0.49 of the least float (rounded to the least float
    /// before it was divided by |R|, it was read as that), a direction turning at 2^1023 a second one way and 2^-200
    /// another (kept over one power of two, the second was none).
    ///
    /// So the line is the one its numbers give, to their last bit: what follows is sized by where the line runs from
    /// what reads it and how it moves, never by where its point or the world's origin was written, nor by how near the
    /// ends of the floats any of them is written. `p` and `dp` are where it passes nearest the world's origin, and that
    /// point's rate. None where the direction is none or the line is not finite (rates that are not finite are its
    /// motion's to refuse: what is read of one is not finite either, `Exact::Lost`).
    pub(crate) fn link(p: V3, raw: V3, dp: V3, draw: V3) -> Option<Line> {
        let big = raw.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        if !(big > 0.0 && big.is_finite()) {
            return None;
        }
        let w = Written::of(p, raw, dp, draw);
        let line = Line { p: w.arm(&w.p), u: w.over(&w.r, 1), dp: w.arm_rate(&w.p, &w.dp), du: w.over(&w.turned, 3), written: None };
        line.read().then_some(Line { written: Some(Arc::new(w)), ..line })
    }

    /// No line: a direction of no length, or a point that is not finite.
    pub(crate) const NONE: Line = Line { p: [f64::NAN; 3], u: [f64::NAN; 3], dp: [f64::NAN; 3], du: [f64::NAN; 3], written: None };

    pub(crate) fn read(&self) -> bool {
        self.p.iter().chain(&self.u).all(|x| x.is_finite())
    }

    /// Another coupling's line (a belt's span, a mesh's line of action): its point is where it leaves its part, and is
    /// kept. Its direction's length is taken over a power of two, as a link's: squared as written, a direction of 1e-200
    /// had no length.
    pub(crate) fn at(p: V3, raw: V3, dp: V3, draw: V3) -> Line {
        let two = two_under(raw.iter().fold(0.0f64, |m, x| m.max(x.abs())));
        let (r, dr) = (raw.map(|x| x / two), draw.map(|x| x / two));
        let n = dot(r, r).sqrt();
        let u = r.map(|x| x / n);
        Line { p, u, dp, du: from_fn(|k| (dr[k] - u[k] * dot(u, dr)) / n), written: None }
    }

    /// The line's moment about `o`, (P - o) x U: what a unit of its force turns about `o` by. A link's is read from P,
    /// o and the direction as written, so a line through `o` has none wherever `o` stands (read off the line's nearest
    /// point to the world's origin, itself rounded, a line through a pivot 2^52 mm out turned it through 0.5 mm), and
    /// a line 1e308 mm from `o` along (1, 1, 0) has a moment of 1.41e308, where (P - o) x R is 2e308.
    pub(crate) fn moment(&self, o: V3) -> V3 {
        match &self.written {
            Some(w) => w.moment(&w.from(o)),
            None => cross(sub(self.p, o), self.u),
        }
    }

    /// That moment's rate over t, `o` moving at `d_o`: (dP - do) x U + (P - o) x dU. A link's is read whole too, so P - o
    /// is never times a rounded dU (as wrong as P - o is long: a line turning about the origin, written through a point
    /// 2^52 mm along itself, read its nearest point as moving at 0.22 mm/s), and P - o is never a float (P and o at
    /// opposite ends of the floats stand twice the largest apart).
    pub(crate) fn moment_rate(&self, o: V3, d_o: V3) -> V3 {
        match &self.written {
            Some(w) => w.moment_rate(&w.from(o), &w.rate_from(d_o)),
            None => add(cross(sub(self.dp, d_o), self.u), cross(sub(self.p, o), self.du)),
        }
    }

    /// From `o` to where the line's force acts on what turns about `o`: a link's nearest point to `o` (its own point may
    /// be any on it), another line's own point.
    pub(crate) fn arm(&self, o: V3) -> V3 {
        match &self.written {
            Some(w) => w.arm(&w.from(o)),
            None => sub(self.p, o),
        }
    }

    /// `arm`'s rate over t, `o` moving at `d_o`.
    pub(crate) fn arm_rate(&self, o: V3, d_o: V3) -> V3 {
        match &self.written {
            Some(w) => w.arm_rate(&w.from(o), &w.rate_from(d_o)),
            None => sub(self.dp, d_o),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Line;
    use crate::exact::sum_of_products;
    use ink_core::v3::{cross, norm, sub};

    /// A line 1 / sqrt 2 mm from the origin along (1, 1, 0) is the same line written through (0, 1, 0) and through
    /// (2^52, 2^52 + 1, 0), and while its point slides along it at 2^88 mm/s or its direction's length grows at 2^88 a
    /// second: its nearest point is (-0.5, 0.5, 0) and at rest, to the last bits of 0.5, each way it is written.
    #[test]
    fn a_line_is_the_same_wherever_its_point_is_written_and_however_it_slides() {
        let (far, fast, u) = (2f64.powi(52), 2f64.powi(88), std::f64::consts::FRAC_1_SQRT_2);
        let still = Line::link([0.0, 1.0, 0.0], [u, u, 0.0], [0.0; 3], [0.0; 3]).unwrap();
        assert!(norm(sub(still.p, [-0.5, 0.5, 0.0])) < 4.0 * f64::EPSILON && norm(sub(still.u, [u, u, 0.0])) < 4.0 * f64::EPSILON, "{still:?}");
        for (p, raw, dp, draw) in [
            ([far, far + 1.0, 0.0], [u, u, 0.0], [0.0; 3], [0.0; 3]),
            ([0.0, 1.0, 0.0], [u, u, 0.0], [fast, fast, 0.0], [0.0; 3]),
            ([far, far + 1.0, 0.0], [1.0, 1.0, 0.0], [fast, fast, 0.0], [fast, fast, 0.0]),
            ([-far, 1.0 - far, 0.0], [3e-200, 3e-200, 0.0], [-fast, -fast, 0.0], [3e-190, 3e-190, 0.0]),
        ] {
            let line = Line::link(p, raw, dp, draw).unwrap();
            assert!(raw != [u, u, 0.0] || (line.p, line.u) == (still.p, still.u), "through {p:?}: {line:?} against {still:?}");
            assert!(norm(sub(line.p, still.p)) < 4.0 * f64::EPSILON && norm(sub(line.u, still.u)) < 4.0 * f64::EPSILON, "through {p:?} along {raw:?}: {line:?}");
            assert_eq!((line.dp, line.du), ([0.0; 3], [0.0; 3]), "{p:?} at {dp:?}, {raw:?} at {draw:?}");
        }
        // A line that does move: turning at 1 rad/s about z through the origin, written through a point 2^20 mm along it.
        let s = 2f64.powi(20);
        let swung = Line::link([s, 1.0, 0.0], [1.0, 0.0, 0.0], [-1.0, s, 0.0], [0.0, 1.0, 0.0]).unwrap();
        assert_eq!((swung.p, swung.u, swung.dp, swung.du), ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]));
        assert!(Line::link([0.0; 3], [0.0; 3], [0.0; 3], [0.0; 3]).is_none() && Line::link([f64::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0; 3], [0.0; 3]).is_none());
    }

    /// A line turning about the world's origin, U(t) = (1, 0.5 + t, 0), is the same line written through the origin and
    /// through P(t) = 2^52 U(t): it passes through the origin at every t, so its nearest point to it is the origin, at
    /// rest. Its direction's rate is known only rounded, (-0.4, 0.8, 0) / |U|, and P times that less dP x U left 0.25
    /// where the two cancel: the nearest point read as moving at (0.1, -0.2, 0) mm/s. What P has along the line is taken
    /// out of the moment's rate in whole products, so the line moves as its numbers say, whatever multiple of U its P is
    /// and however that slides.
    #[test]
    fn a_turning_line_moves_the_same_wherever_along_it_its_point_is_written() {
        let far = 2f64.powi(52);
        let (u, du) = ([1.0, 0.5, 0.0], [0.0, 1.0, 0.0]);
        let through = Line::link([0.0; 3], u, [0.0; 3], du).unwrap();
        let written = Line::link(u.map(|x| far * x), u, du.map(|x| far * x), du).unwrap();
        assert_eq!((through.p, through.dp), ([0.0; 3], [0.0; 3]));
        assert_eq!((written.p, written.dp), ([0.0; 3], [0.0; 3]), "P = 2^52 U");
        assert_eq!((written.u, written.du), (through.u, through.du));
        assert!(norm(sub(written.du, [-0.4 / 1.25f64.sqrt(), 0.8 / 1.25f64.sqrt(), 0.0])) < 4.0 * f64::EPSILON, "{:?}", written.du);
        // dP x U + P x (the rounded turning), about z: -2^52 + 2^52 (0.8 + 0.4 / 2), each rounded up from 0.8 and 0.4.
        assert_eq!(sum_of_products(&[(0.0, 0.5), (-far, 1.0), (far, 0.8), (0.5 * far, 0.4)]), 0.25);
        // Any multiple, sliding as the line turns out of its plane: P = 2^60 U, dP = 2^70 U + 2^60 dU.
        let (u, du) = ([1.0, 0.75, 0.375], [0.25, 1.0, -0.5]);
        let slid = Line::link(u.map(|x| 2f64.powi(60) * x), u, [0, 1, 2].map(|k| 2f64.powi(70) * u[k] + 2f64.powi(60) * du[k]), du).unwrap();
        assert_eq!((slid.p, slid.dp), ([0.0; 3], [0.0; 3]), "P = 2^60 U, sliding");
        // About a pivot 2^52 mm from the world's origin it turns the same: the line through the pivot, P 2^52 U from it.
        let o = [0.0, far, 0.0];
        let about = Line::link([far, 1.5 * far, 0.0], [1.0, 0.5, 0.0], [0.0, far, 0.0], [0.0, 1.0, 0.0]).unwrap();
        assert_eq!((about.moment(o), about.moment_rate(o, [0.0; 3]), about.arm(o), about.arm_rate(o, [0.0; 3])), ([0.0; 3], [0.0; 3], [0.0; 3], [0.0; 3]));
        // And one that stands off its pivot moves as it does at the origin: 1 mm off, turning at 1 rad/s, P 2^20 mm along it.
        let s = 2f64.powi(20);
        let swung = Line::link([s, far + 1.0, 0.0], [1.0, 0.0, 0.0], [-1.0, s, 0.0], [0.0, 1.0, 0.0]).unwrap();
        assert_eq!((swung.moment(o), swung.moment_rate(o, [0.0; 3])), ([0.0, 0.0, -1.0], [0.0; 3]));
        assert_eq!((swung.arm(o), swung.arm_rate(o, [0.0; 3])), ([0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]));
        // A pivot moving along the line moves its arm by nothing more, and one closing on the line shortens it as fast.
        assert_eq!((swung.arm_rate(o, [-1.0, 0.0, 0.0]), swung.arm_rate(o, [0.0, 1.0, 0.0])), ([-1.0, 0.0, 0.0], [-1.0, -1.0, 0.0]));
    }

    /// A line's moment about a pivot is the line's and the pivot's, wherever the world's origin is. A line along (1, 1, 0)
    /// through a pivot at (0, 2^52, 0) turns it through nothing, and so does one along (1, 3, 0); read off that line's
    /// nearest point to the world's origin (2^50 mm away, and no float) less the pivot, it turns it through 0.25 mm.
    /// The moment is (P - o) x U summed from P, o and U as written: none through the pivot, wherever on the line P is,
    /// and 1 / sqrt 2 mm where the line stands that far off, to the last bits, where P - o itself has no float.
    #[test]
    fn a_lines_moment_about_a_pivot_is_whole_wherever_the_pivot_stands() {
        let (far, s) = (2f64.powi(52), std::f64::consts::FRAC_1_SQRT_2);
        let along = |p: [f64; 3]| Line::link(p, [1.0, 1.0, 0.0], [0.0; 3], [0.0; 3]).unwrap();
        let o = [0.0, far, 0.0];
        for p in [o, [far, 2.0 * far, 0.0], [-3.0, far - 3.0, 0.0], [7.0, far + 7.0, 0.0]] {
            let line = along(p);
            assert_eq!((line.moment(o), line.arm(o)), ([0.0; 3], [0.0; 3]), "a line through the pivot, written through {p:?}");
        }
        // One along (1, 3, 0) through the pivot passes nearest the world's origin at (-0.3, 0.1) 2^52, which no float is.
        let foot = Line::link(o, [1.0, 3.0, 0.0], [0.0; 3], [0.0; 3]).unwrap();
        assert_eq!((cross(sub(foot.p, o), foot.u)[2], foot.moment(o), foot.arm(o)), (0.25, [0.0; 3], [0.0; 3]), "read off its nearest point to the origin, and whole");
        let whole = |m: [f64; 3], want: f64| m[0] == 0.0 && m[1] == 0.0 && (m[2] - want).abs() <= 2.0 * f64::EPSILON * want.abs();
        for (p, o, want) in [
            ([far, far + 1.0, 0.0], [0.0; 3], -s),
            ([far + 1.0, far + 1.0, 0.0], [1.0, 1.0, 0.0], 0.0),
            ([far, far + 1.0, 0.0], [0.25, 0.5, 0.0], -0.75 * s),
            ([1.0, far + 2.0, 0.0], [0.0, far, 0.0], -s),
            ([far + 1.0, 2.0 * far + 2.0, 0.0], [0.0, far, 0.0], -s),
        ] {
            let line = along(p);
            assert!(whole(line.moment(o), want), "through {p:?} about {o:?}: {:?} against {want}", line.moment(o));
            assert!(norm(sub(line.arm(o), [want * s, -want * s, 0.0])) <= 4.0 * f64::EPSILON * want.abs(), "{:?}", line.arm(o));
        }
        // P - o rounded before the products: (2^52 - 0.25, 2^52 + 0.5) is (2^52, 2^52), a line through the pivot.
        assert_eq!(cross(sub([far, far + 1.0, 0.0], [0.25, 0.5, 0.0]), [s, s, 0.0])[2], 0.0);
    }

    /// A link through (1e308, -1e308, 0) along (1, 1, 0) passes nearest the world's origin at that point, and turns it
    /// by 1.41e308: both floats, where (P - o) x R, 2e308, is not. So it was no line, and its moment about a pivot on
    /// it, which is nothing, was never read. The sum is divided by the direction's length before it is held to a float.
    #[test]
    fn a_line_as_far_as_the_largest_floats_is_a_line() {
        let p = [1e308, -1e308, 0.0];
        assert_eq!(p[0] * 1.0 - p[1] * 1.0, f64::INFINITY);
        let near = |x: f64, want: f64| (x / want - 1.0).abs() <= 4.0 * f64::EPSILON;
        for (dp, draw) in [([0.0; 3], [0.0; 3]), ([1e308, 1e308, 0.0], [0.0; 3]), ([1e308, 1e308, 0.0], [1e308, 1e308, 0.0])] {
            let line = Line::link(p, [1.0, 1.0, 0.0], dp, draw).unwrap();
            assert!(near(line.p[0], p[0]) && near(line.p[1], p[1]) && line.p[2] == 0.0, "{:?}", line.p);
            assert_eq!((line.dp, line.du), ([0.0; 3], [0.0; 3]), "sliding at {dp:?}, its direction growing at {draw:?}");
            let about = line.moment([0.0; 3]);
            assert!(about[0] == 0.0 && about[1] == 0.0 && near(about[2], 1e308 * 2f64.sqrt()), "{about:?}");
            // About pivots on the line: where P is written, and 2^1000 mm along the line from it.
            let along = 2f64.powi(1000);
            for o in [p, [p[0] + along, p[1] + along, 0.0], [p[0] - along, p[1] - along, 0.0]] {
                assert_eq!((line.moment(o), line.moment_rate(o, [0.0; 3]), line.arm(o), line.arm_rate(o, [0.0; 3])), ([0.0; 3], [0.0; 3], [0.0; 3], [0.0; 3]), "about {o:?}");
            }
        }
        // P and the pivot at opposite ends of the floats, on one line turning about the world's origin at 1 rad/s: P - o
        // is past the largest float, the line still passes through the pivot, and its moment about it grows as fast
        // as the pivot stands from where the line turns (dP x R is -1.8e308 there, and what lies along R 3.6e308).
        let (max, o) = (f64::MAX, [-f64::MAX, 0.0, 0.0]);
        let line = Line::link([max, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, max, 0.0], [0.0, 1.0, 0.0]).unwrap();
        assert_eq!((line.p, line.dp, line.moment(o), line.arm(o)), ([0.0; 3], [0.0; 3], [0.0; 3], [0.0; 3]));
        assert_eq!(line.moment_rate(o, [0.0; 3]), [0.0, 0.0, max]);
        // A direction whose parts lie 2^2074 apart is the direction written: along it from the origin, through the origin.
        let raw = [2f64.powi(1000), f64::from_bits(1), 0.0];
        assert_eq!(Line::link(raw.map(|x| x * 2f64.powi(23)), raw, [0.0; 3], [0.0; 3]).unwrap().p, [0.0; 3]);
    }

    /// A line turning about the world's origin at 1 rad/s out of its plane, R = (1, 1, 0) and dR = (0, 0, 1), written
    /// through P = 2^1023 R, which moves as the line turns (dP = 2^1023 dR): it passes through the origin throughout,
    /// so its nearest point to it is the origin, at rest. What of P lies along R was found from P . R, 2^1024, which is
    /// past the largest float: the nearest point's rate was no number. Summed from P and R as written it is 2^1023,
    /// and the rate nothing, at the largest floats and at the least.
    #[test]
    fn a_turning_line_written_at_the_ends_of_the_floats_moves_as_its_numbers_say() {
        let (r, dr) = ([1.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        assert_eq!(ink_core::v3::dot(r.map(|x| 2f64.powi(1023) * x), r), f64::INFINITY);
        let through = Line::link([0.0; 3], r, [0.0; 3], dr).unwrap();
        for far in [2f64.powi(1023), -2f64.powi(1023), 2f64.powi(-1022), 2f64.powi(-1074)] {
            let line = Line::link(r.map(|x| far * x), r, dr.map(|x| far * x), dr).unwrap();
            assert_eq!((line.p, line.dp), ([0.0; 3], [0.0; 3]), "P = {far:e} R");
            assert_eq!((line.u, line.du), (through.u, through.du));
            assert_eq!((line.moment([0.0; 3]), line.moment_rate([0.0; 3], [0.0; 3])), ([0.0; 3], [0.0; 3]));
        }
        // The direction itself written at either end, turning as fast for its length: the same line.
        for size in [2f64.powi(1023), 2f64.powi(-1074), 2f64.powi(-1022)] {
            let line = Line::link(r.map(|x| 2f64.powi(1023) * x), r.map(|x| size * x), dr.map(|x| 2f64.powi(1023) * x), dr.map(|x| size * x)).unwrap();
            assert_eq!((line.p, line.dp, line.u, line.du), ([0.0; 3], [0.0; 3], through.u, through.du), "a direction of length {size:e}");
        }
        // A direction of the least floats whose length grows at the largest turns by nothing, and its line with it.
        let grown = Line::link([0.0, 1.0, 0.0], r.map(|x| 2f64.powi(-1074) * x), [0.0; 3], r.map(|x| 2f64.powi(1023) * x)).unwrap();
        assert_eq!((grown.dp, grown.du), ([0.0; 3], [0.0; 3]));
        // One that stands off its pivot moves as it does at ordinary sizes: 1 mm off, turning at 1 rad/s about a pivot
        // 2^1000 mm out, P 2^1023 mm along it.
        let (s, out) = (2f64.powi(1023), 2f64.powi(1000));
        let o = [out, 0.0, 0.0];
        let swung = Line::link([s, 1.0, 0.0], [1.0, 0.0, 0.0], [-1.0, s - out, 0.0], [0.0, 1.0, 0.0]).unwrap();
        assert_eq!((swung.moment(o), swung.moment_rate(o, [0.0; 3])), ([0.0, 0.0, -1.0], [0.0; 3]));
        assert_eq!((swung.arm(o), swung.arm_rate(o, [0.0; 3])), ([0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]));
    }

    /// A moment under the least float is divided by its direction's length before it is rounded there. A line through
    /// (2^-1074, 0, 0) along (1, 9/16, 0) turns the origin by 9/16 of the least float over 1.147: 0.49 of it, which is
    /// none. Rounded to the least float first (9/16 of it is past half) and then divided, it read the least float.
    #[test]
    fn a_moment_under_the_least_float_is_divided_before_it_is_rounded() {
        let least = f64::from_bits(1);
        let along = |raw: [f64; 3]| Line::link([least, 0.0, 0.0], raw, [0.0; 3], [0.0; 3]).unwrap();
        assert_eq!(along([1.0, 0.5625, 0.0]).moment([0.0; 3]), [0.0; 3]);
        // 0.75 of it over 1.25 is 0.6 of it, which is the least float, and 3 of it over 5 no more.
        assert_eq!(along([1.0, 0.75, 0.0]).moment([0.0; 3]), [0.0, 0.0, least]);
        assert_eq!(along([-4.0, -3.0, 0.0]).moment([0.0; 3]), [0.0, 0.0, -least]);
        assert_eq!(Line::link([5.0 * least, 0.0, 0.0], [3.0, 4.0, 0.0], [0.0; 3], [0.0; 3]).unwrap().moment([0.0; 3]), [0.0, 0.0, 4.0 * least]);
    }

    /// A line along (1, 0, 1) through P = (0, 2^1023, 0), read about o = -P while its direction turns toward y at
    /// 2^-1023 a second: P - o is (0, 2^1024, 0), past the largest float, and lies along what the direction turns
    /// toward, so the moment's rate is nothing. P - o held as a float was infinite, and the rate no number.
    #[test]
    fn a_turning_lines_rate_is_read_where_its_point_and_pivot_stand_past_the_largest_float_apart() {
        let top = 2f64.powi(1023);
        let (p, o) = ([0.0, top, 0.0], [0.0, -top, 0.0]);
        assert_eq!(p[1] - o[1], f64::INFINITY);
        let line = Line::link(p, [1.0, 0.0, 1.0], [0.0; 3], [0.0, 2f64.powi(-1023), 0.0]).unwrap();
        assert_eq!(line.moment_rate(o, [0.0; 3]), [0.0; 3]);
        // Its moment there is 2^1024 / sqrt 2 about x and against z, a float, and a pivot moving at 1 mm/s along x
        // turns it at 1 / sqrt 2 about y.
        let (m, s) = (line.moment(o), std::f64::consts::FRAC_1_SQRT_2);
        assert_eq!(m, [top * std::f64::consts::SQRT_2, 0.0, -top * std::f64::consts::SQRT_2]);
        assert_eq!(line.moment_rate(o, [1.0, 0.0, 0.0]), [0.0, s, 0.0]);
    }

    /// A line along x through (0, 1, 0) whose direction turns toward y at 2^1023 a second and toward z at 2^-200:
    /// its moment about the origin turns about x at 2^-200. The direction's rate kept over one power of two for its
    /// three parts, 2^-200 was nothing beside 2^1023, and the rate read as none. Each part is its own.
    #[test]
    fn each_part_of_a_directions_rate_is_read_at_its_own_size() {
        let (fast, slow) = (2f64.powi(1023), 2f64.powi(-200));
        let line = Line::link([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0; 3], [0.0, fast, slow]).unwrap();
        assert_eq!(line.du, [0.0, fast, slow]);
        assert_eq!(line.moment_rate([0.0; 3], [0.0; 3]), [slow, 0.0, 0.0]);
        // From the least float to the largest in one rate, about a pivot off the line both ways.
        let line = Line::link([0.0, 1.0, 1.0], [1.0, 0.0, 0.0], [0.0; 3], [0.0, f64::MAX, f64::from_bits(1)]).unwrap();
        assert_eq!(line.du, [0.0, f64::MAX, f64::from_bits(1)]);
        assert_eq!(line.moment_rate([0.0; 3], [0.0; 3]), [-f64::MAX, 0.0, 0.0]);
    }

    /// A direction of 1e-200 is a direction, for a link's line and for any other's: its length is taken over a power of
    /// two. Squared as written it has none.
    #[test]
    fn a_direction_of_any_length_is_a_direction() {
        let tiny = [1e-200, 0.0, 0.0];
        assert_eq!(ink_core::v3::dot(tiny, tiny).sqrt(), 0.0);
        for raw in [tiny, [3e200, 0.0, 0.0], [5e-324, 0.0, 0.0]] {
            let (link, other) = (Line::link([0.0, 1.0, 0.0], raw, [0.0; 3], [0.0; 3]).unwrap(), Line::at([0.0, 1.0, 0.0], raw, [0.0; 3], [0.0; 3]));
            assert!(link.read() && other.read());
            assert_eq!((link.u, other.u, link.p, other.p), ([1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 0.0]), "along {raw:?}");
        }
        assert!(!Line::at([0.0; 3], [0.0; 3], [0.0; 3], [0.0; 3]).read() && !Line::at([0.0; 3], [f64::INFINITY, 0.0, 0.0], [0.0; 3], [0.0; 3]).read());
        // A direction of ordinary length reads as it always has, bit for bit.
        let (raw, draw) = ([3.0, -4.0, 12.0], [0.5, 0.25, -2.0]);
        let n = ink_core::v3::dot(raw, raw).sqrt();
        let u = raw.map(|x| x / n);
        let line = Line::at([1.0, 2.0, 3.0], raw, [0.0; 3], draw);
        assert_eq!((line.u, line.du), (u, std::array::from_fn(|k| (draw[k] - u[k] * ink_core::v3::dot(u, draw)) / n)));
    }
}
