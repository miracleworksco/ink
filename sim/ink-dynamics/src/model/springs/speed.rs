//! What a sprung part's give changes of the forces on it and on what carries it. The bodies are weighed where their
//! motion is written; on a base that turns or speeds up, each needs another force as its springs let it from there. To
//! first order in the give and its speed that is a stiffness and a gyration beside the springs' own, read here in
//! spatial vectors (Featherstone 2008, chapter 2) about each body's centre: a twist is a turn and the speed at that
//! point, a wrench a moment and a force.

use super::*;

type Six = [f64; 6];

fn halves(a: &Six) -> (V3, V3) {
    ([a[0], a[1], a[2]], [a[3], a[4], a[5]])
}

fn six(a: V3, b: V3) -> Six {
    [a[0], a[1], a[2], b[0], b[1], b[2]]
}

fn sum(a: &Six, b: &Six) -> Six {
    std::array::from_fn(|k| a[k] + b[k])
}

fn plus(a: V3, b: V3) -> V3 {
    std::array::from_fn(|k| a[k] + b[k])
}

/// A twist told at the origin, told at `c`.
fn at(x: &Six, c: V3) -> Six {
    let (w, u) = halves(x);
    six(w, plus(u, cross(w, c)))
}

/// The rate of a twist carried at `v`.
fn carried_twist(v: &Six, x: &Six) -> Six {
    let ((w, u), (a, b)) = (halves(v), halves(x));
    six(cross(w, a), plus(cross(w, b), cross(u, a)))
}

/// The rate of a wrench carried at `v`.
fn carried_wrench(v: &Six, f: &Six) -> Six {
    let ((w, u), (n, g)) = (halves(v), halves(f));
    six(plus(cross(w, n), cross(u, g)), cross(w, g))
}

/// A released joint as its base carries it.
pub(in crate::model) struct Swing {
    /// Its twist, about the origin, and that one's first two rates.
    twist: [Six; 3],
    /// What a unit of each coordinate, and of each released joint, that carries it moves it by.
    on: Vec<(usize, Six)>,
}

/// What each row needs for a unit of each released joint's give, and of its speed (1e6 N, or N mm).
#[derive(Clone)]
pub struct Give {
    pub place: Vec<Vec<f64>>,
    pub speed: Vec<Vec<f64>>,
    /// What a unit of a released joint's give changes of the inertia between two rows (kg mm^2, kg mm or kg), a body at a
    /// time: what the joints' own accelerations ask more by it is left out of the two above.
    pub inertia: Vec<(usize, usize, usize, f64)>,
}

impl Give {
    pub(in crate::model) fn none(rows: usize, joints: usize) -> Give {
        Give { place: vec![vec![0.0; joints]; rows], speed: vec![vec![0.0; joints]; rows], inertia: Vec::new() }
    }

    /// What row `k` needs for these gives, and the size of what it sums.
    pub fn needs(&self, k: usize, give: impl Iterator<Item = (usize, f64, f64)>) -> (f64, f64) {
        give.map(|(i, d, v)| (self.place[k][i] * d, self.speed[k][i] * v)).fold((0.0, 0.0), |(s, m), (a, b)| (s + 1e-6 * (a + b), m + 1e-6 * (a.abs() + b.abs())))
    }
}

/// A body on released joints: how it moves, the rows that move it by (each its speed at the centre, and its turn), and
/// what it weighs about its centre, turned as it stands.
pub(in crate::model) struct Riding<'a> {
    pub turning: V3,
    pub speeding: V3,
    pub centre: V3,
    pub speed: V3,
    pub acceleration: V3,
    pub rows: &'a [(usize, V3, V3)],
    pub mass: f64,
    pub inertia: M3,
}

impl Riding<'_> {
    pub(in crate::model) fn give(&self, swings: &[Swing], released: &[usize], out: &mut Give) {
        let weigh = |x: &Six| -> Six {
            let (w, u) = halves(x);
            six(mv(&self.inertia, &w), u.map(|x| self.mass * x))
        };
        let v = six(self.turning, self.speed);
        let held = weigh(&v);
        let spun = cross(self.turning, self.speed);
        let rate = six(self.speeding, std::array::from_fn(|k| self.acceleration[k] - spun[k]));
        let needed = sum(&weigh(&rate), &carried_wrench(&v, &held));
        // The wrench a base moving by `x` more, and that changing by `dx`, asks more of the body.
        let more = |x: &Six, dx: &Six| -> Six {
            let turned = weigh(&carried_twist(&v, x)).map(|y| -y);
            sum(&sum(&weigh(dx), &carried_wrench(&v, &weigh(x))), &sum(&turned, &carried_wrench(x, &held)))
        };
        for &i in released {
            let [x, dx, ddx] = swings[i].twist.each_ref().map(|x| at(x, self.centre));
            let (place, speed) = (more(&dx, &ddx), more(&x, &dx.map(|y| 2.0 * y)));
            for &(k, jv, jw) in self.rows {
                let row = six(jw, jv);
                out.place[k][i] += dot_n(&row, &place);
                out.speed[k][i] += dot_n(&row, &speed);
            }
            // What carries the joint stays as the joint gives: the wrench swings past it.
            let swung = carried_wrench(&x, &needed);
            for (k, row) in &swings[i].on {
                out.place[*k][i] += dot_n(&at(row, self.centre), &swung);
            }
            // The rows that carry the joint swing past the body, and the rest go with it.
            if swings[i].on.is_empty() {
                continue;
            }
            let rows = self.rows.iter().map(|&(k, jv, jw)| (k, six(jw, jv)));
            let rows: Vec<(usize, Six, Six)> = rows.map(|(k, row)| (k, row, weigh(&row))).collect();
            for (k, row, _) in rows.iter().filter(|r| swings[i].on.iter().any(|o| o.0 == r.0)) {
                let past = carried_twist(&x, row).map(|y| -y);
                for (l, _, held) in &rows {
                    let change = dot_n(&past, held);
                    out.inertia.extend([[*k, *l], [*l, *k]].map(|[k, l]| (i, k, l, change)));
                }
            }
        }
    }
}

/// What a load asks more of each row as the joints `leans` names give: `force` and `torque` at `x`, which its point and its
/// direction go with, or stay as they are.
pub(in crate::model) fn lean(x: V3, [force, torque]: [V3; 2], rows: &[(usize, V3, V3)], leans: &[(usize, bool, bool)], swings: &[Swing], out: &mut Give) {
    let needed = six(torque.map(|y| -1e6 * y), force.map(|y| -1e6 * y));
    for &(i, rides, turns) in leans {
        let twist = at(&swings[i].twist[0], x);
        let (turn, _) = halves(&twist);
        let swung = carried_wrench(&twist, &needed);
        let (_, push) = halves(&needed);
        let turned = if turns { carried_wrench(&six(turn, [0.0; 3]), &needed) } else { [0.0; 6] };
        let moved = if rides { six(cross(halves(&twist).1, push), [0.0; 3]) } else { [0.0; 6] };
        // The rows past the joint swing with the part, the rest stay.
        let change = sum(&turned, &moved);
        let past: Six = std::array::from_fn(|k| change[k] - swung[k]);
        for &(k, jv, jw) in rows {
            out.place[k][i] += dot_n(&six(jw, jv), &past);
        }
        for (k, row) in &swings[i].on {
            out.place[*k][i] += dot_n(&at(row, x), &swung);
        }
    }
}

impl Model {
    /// Each released joint as it is carried at this state, its base speeding up against gravity.
    pub(in crate::model) fn swings(&self, ctx: &Ctx, frames: &[(V3, V3, bool)]) -> Vec<Swing> {
        let Some(s) = &self.springs else { return Vec::new() };
        let gv = self.gravity.map(|x| 1000.0 * x);
        let twist = |&(a, o, turn): &(V3, V3, bool)| if turn { six(a, cross(o, a)) } else { six([0.0; 3], a) };
        (s.joints.iter().zip(frames))
            .map(|(j, frame)| {
                let base = &j.base;
                let (r, p) = (rot(&base.r.each_ref().map(|n| n.at(ctx))), base.p.each_ref().map(|n| n.at(ctx)));
                let about = |dr: &M3, dp: V3| -> Six {
                    let w = vee(&mul(dr, &tr(&r)));
                    let swept = cross(w, p);
                    six(w, std::array::from_fn(|k| dp[k] - swept[k]))
                };
                let (rd, pd) = (rot(&base.dr.each_ref().map(|n| n.at(ctx))), base.dp.each_ref().map(|n| n.at(ctx)));
                let (rdd, pdd) = split(&base.dt2.each_ref().map(|n| n.at(ctx)));
                let v = about(&rd, pd);
                let (w, _) = halves(&v);
                let (a, b) = (mul(&rdd, &tr(&r)), mul(&rd, &tr(&rd)));
                let al = vee(&std::array::from_fn(|i| std::array::from_fn(|j| a[i][j] + b[i][j])));
                let (swept, spun) = (cross(al, p), cross(w, pd));
                let dv = six(al, std::array::from_fn(|k| pdd[k] - gv[k] - swept[k] - spun[k]));
                let x = twist(frame);
                let dx = carried_twist(&v, &x);
                let coordinates = base.dq.iter().filter(|(k, _)| self.simulated.iter().any(|s| s.0 == *k)).map(|(k, d)| {
                    let (dr, dp) = split(&d.each_ref().map(|n| n.at(ctx)));
                    (*k, about(&dr, dp))
                });
                let joints = j.on.iter().map(|&i| (self.coords.len() + i, twist(&frames[i])));
                Swing { twist: [x, dx, sum(&carried_twist(&dv, &x), &carried_twist(&v, &dx))], on: coordinates.chain(joints).collect() }
            })
            .collect()
    }
}
