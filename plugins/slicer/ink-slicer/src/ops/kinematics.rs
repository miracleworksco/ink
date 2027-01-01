//! Acceleration envelopes across path, feature and fan changes. Store squared
//! junction speeds so each reachability constraint is linear in distance.
use super::Point;
use crate::plan::timing::{junction_speed, trapezoidal_segment_time};

#[derive(Default)]
pub(crate) struct Queue {
    moves: Vec<Segment>,
    exit: Option<Point>,
}
struct Segment {
    len: f64,
    accel: f64,
    speed: f64,
    entry2: f64,
    corner: f64,
    jerk: f64,
    stationary: f64,
}

impl Queue {
    pub fn stop(&mut self) {
        self.exit = None;
    }
    pub fn push(
        &mut self,
        from: Point,
        to: Point,
        arc: Option<([f64; 2], bool)>,
        len: f64,
        e: f64,
        speed: f64,
        accel: f64,
        jerk: f64,
    ) {
        let tangent = |p: Point| {
            if let Some(([x, y], ccw)) = arc {
                let dx = p[0] - x;
                let dy = p[1] - y;
                let k = if ccw { 1. } else { -1. } / dx.hypot(dy).max(1e-12);
                [-dy * k, dx * k, 0.]
            } else {
                std::array::from_fn(|i| (to[i] - from[i]) / len)
            }
        };
        let mut corner = -1.;
        if len > 0. {
            if let Some(prev) = self.exit {
                let dot = prev
                    .iter()
                    .zip(tangent(from))
                    .map(|(a, b)| a * b)
                    .sum::<f64>()
                    .clamp(-1., 1.);

                // Store the turn cosine for speed-dependent junction limits.
                corner = dot;
            }
            self.exit = Some(tangent(to));
        } else {
            self.stop();
        }
        self.moves.push(Segment {
            len,
            speed,
            accel: accel.max(1.),
            entry2: 0.,
            corner,
            jerk,
            stationary: if len == 0. { e.abs() / speed } else { 0. },
        });
    }
    pub fn solve(&mut self, speeds: impl Iterator<Item = f64>, times: &mut Vec<f64>) {
        let mut next2 = 0f64;
        let mut prev = 0f64;
        for (s, v) in self.moves.iter_mut().zip(speeds) {
            s.speed = v;
            let vj = if s.corner < -0.999999 {
                0.
            } else {
                junction_speed(prev.min(v), s.corner, s.jerk)
            };
            s.entry2 = next2.min(vj * vj);
            next2 = s.entry2 + 2. * s.accel * s.len;
            prev = v;
        }
        next2 = 0.;
        for s in self.moves.iter_mut().rev() {
            s.entry2 = s.entry2.min(next2 + 2. * s.accel * s.len);
            next2 = s.entry2;
        }
        times.clear();
        for (i, s) in self.moves.iter().enumerate() {
            let exit = self.moves.get(i + 1).map_or(0., |n| n.entry2.sqrt());
            times.push(
                s.stationary
                    + trapezoidal_segment_time(s.len, s.speed, s.accel, s.entry2.sqrt(), exit),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tiny_collinear_facets_share_acceleration_and_braking_distance() {
        let dt = |pieces, accel, speed| {
            let mut q = Queue::default();
            let dx = 10. / pieces as f64;
            for i in 0..pieces {
                q.push(
                    [dx * i as f64, 0., 0.],
                    [dx * (i + 1) as f64, 0., 0.],
                    None,
                    dx,
                    0.,
                    speed,
                    accel,
                    5.,
                );
            }
            let mut times = vec![];
            q.solve(std::iter::repeat_n(speed, pieces), &mut times);
            assert!((times[0] - times[pieces - 1]).abs() < 1e-12);
            times.iter().sum::<f64>()
        };
        // From rest and back over 10 mm, the peak is sqrt(a*d). Hundreds
        // of short subdivisions must neither eliminate nor repeat the ramps.
        let expected = 2. * (10_f64 / 100.).sqrt();
        assert!((dt(500, 100., 200.) - expected).abs() < 1e-10);
        assert!((dt(1, 100., 200.) - expected).abs() < 1e-10);
        assert!(dt(500, 200., 200.) < expected);
        assert!(dt(500, 100., 10.) > 1.);
    }
}
