//! A clamped elastic guide in the corridor, then tangent arc pairs for
//! Ink's analytic path, sweep and cut-length operations.
use super::*;

// Six biarcs, with four control intervals per pair. The fit is C1,
// even though the guide has continuous curvature. Only the fitted
// pieces are used for clearance, minimum radius and length.
const N: usize = 24;
const TETHER: f64 = 0.006;
type Spine = [V3; N + 1];

pub(super) fn station(path: &[Piece], mut s: f64) -> V3 {
    for p in path {
        if s <= p.length() {
            return match p.arc {
                None => add(p.a, scale(unit(sub(p.b, p.a)), s)),
                Some((c, axis, r, _)) => {
                    let (sin, cos) = libm::sincos(s / r);
                    let d = sub(p.a, c);
                    add(c, add(scale(d, cos), scale(cross(axis, d), sin)))
                }
            };
        }
        s -= p.length();
    }
    path.last().map_or([0.0; 3], |p| p.b)
}

// Minimize sum |second difference|² + k |p - target|². The target
// includes a bounded downward load. Clamp the first and last two
// controls so the cubic B-spline leaves each straight lead tangentially.
fn relax(mut p: Spine) -> Spine {
    let k = TETHER;
    // Interior of D²ᵀD² is pentadiagonal (1,-4,6,-4,1). Eliminate
    // in place, sharing the factorization between all three coordinates.
    let mut diag = [6. + k; N];
    let mut off = [-4.; N];
    for x in &mut p[2..N - 1] {
        *x = scale(*x, k);
    }
    p[2] = add(p[2], sub(scale(p[1], 4.), p[0]));
    p[3] = sub(p[3], p[1]);
    p[N - 2] = add(p[N - 2], sub(scale(p[N - 1], 4.), p[N]));
    p[N - 3] = sub(p[N - 3], p[N - 1]);
    for i in 2..N - 1 {
        let inv = diag[i].recip();
        if i + 1 < N - 1 {
            diag[i + 1] -= off[i] * off[i] * inv;
            p[i + 1] = sub(p[i + 1], scale(p[i], off[i] * inv));
        }
        if i + 2 < N - 1 {
            off[i + 1] -= off[i] * inv;
            diag[i + 2] -= inv;
            p[i + 2] = sub(p[i + 2], scale(p[i], inv));
        }
    }
    for i in (2..N - 1).rev() {
        if i + 1 < N - 1 {
            p[i] = sub(p[i], scale(p[i + 1], off[i]));
        }
        if i + 2 < N - 1 {
            p[i] = sub(p[i], p[i + 2]);
        }
        p[i] = scale(p[i], diag[i].recip());
    }
    p
}

fn smooth(t: f64) -> f64 {
    let u = t.clamp(0., 1.);
    u * u * (3. - 2. * u)
}

// Parallel-transport the row, then distribute the remaining socket
// rotation along the span. Separate adjacent pins in depth before
// closing their pitch, so they can nest without crossing.
fn gather(mut p: Spine, a: Port, b: Port, pin: usize, count: usize, pitch: f64, spacing: f64) -> Spine {
    if count == 1 {
        return p;
    }
    let t: Spine = std::array::from_fn(|i| match i {
        0 | 1 => a.exit,
        N => scale(b.exit, -1.),
        _ if i == N - 1 => scale(b.exit, -1.),
        _ => unit(sub(p[i + 1], p[i - 1])),
    });
    let mut row = [a.row; N + 1];
    for i in 1..=N {
        let h = unit(add(t[i - 1], t[i]));
        row[i] = sub(row[i - 1], scale(h, 2. * dot(h, row[i - 1])));
    }
    let roll = libm::atan2(dot(cross(row[N], b.row), t[N]), dot(row[N], b.row));
    let d = pitch * (pin as f64 - (count - 1) as f64 / 2.);
    let (x, y) = if count == 2 {
        (spacing * (pin as f64 - 0.5), 0.)
    } else if count == 3 {
        ((pin as f64 - 1.) * spacing * 0.8, if pin == 1 { -0.35 * spacing } else { 0.35 * spacing })
    } else {
        let cols = count.div_ceil(2);
        (((pin / 2) as f64 - (cols - 1) as f64 / 2.) * spacing, if pin.is_multiple_of(2) { -spacing / 2. } else { spacing / 2. })
    };
    for i in 0..=N {
        let u = (i as f64 - 1.) / (N - 2) as f64;
        let f = u.min(1. - u);
        let (s, c) = libm::sincos(smooth(u) * roll);
        let w = add(scale(row[i], c), scale(cross(t[i], row[i]), s));
        let along = d + (x - d) * smooth((f - 0.04) / 0.26);
        p[i] = add(p[i], add(scale(w, along), scale(cross(t[i], w), y * smooth(f / 0.16))));
    }
    p
}

// The unique minor arc with the given start tangent and end point.
fn arc(a: V3, tangent: V3, b: V3, bend: f64) -> Option<Piece> {
    let chord = sub(b, a);
    let u = direction(chord)?;
    let n = cross(tangent, u);
    let sin = norm(n);
    if dot(tangent, u) <= 0. {
        return None;
    }
    if sin < 1e-10 {
        return Some(Piece { a, b, arc: None });
    }
    let r = norm(chord) / (2. * sin);
    if r < bend || !r.is_finite() {
        return None;
    }
    let axis = unit(n);
    let c = add(a, scale(cross(axis, tangent), r));
    Some(Piece { a, b, arc: Some((c, axis, r, 2. * libm::atan2(sin, dot(tangent, u)))) })
}

fn fit(p: Spine, start: V3, end: V3, bend: f64) -> Option<Vec<Piece>> {
    // At a uniform cubic B-spline knot the position weights are
    // (1,4,1)/6 and the derivative is the centred first difference.
    let mut path = vec![Piece { a: start, b: p[0], arc: None }];
    let (mut x, mut u) = (p[0], unit(sub(p[1], p[0])));
    for i in (4..=N).step_by(4) {
        let (y, v) = if i == N { (p[N], unit(sub(p[N], p[N - 1]))) } else { (scale(add(add(p[i - 1], p[i + 1]), scale(p[i], 4.)), 1. / 6.), unit(sub(p[i + 1], p[i - 1]))) };
        // Equal tangent distances d on the two arcs. At their join
        // |y - dv - (x + du)| = 2d, giving the stable positive root.
        let delta = sub(y, x);
        let h = dot(delta, add(u, v));
        let l2 = dot(delta, delta);
        let denom = h + (h * h + l2 * dot(sub(u, v), sub(u, v))).sqrt();
        if !(denom > 1e-18) || !l2.is_finite() {
            return None;
        }
        let d = l2 / denom;
        if !d.is_finite() {
            return None;
        }
        let join = add(mid(x, y), scale(sub(u, v), d / 2.));
        path.push(arc(x, u, join, bend)?);
        let back = arc(y, scale(v, -1.), join, bend)?;
        path.push(Piece { a: join, b: y, arc: back.arc.map(|(c, n, r, s)| (c, scale(n, -1.), r, s)) });
        (x, u) = (y, v);
    }
    path.push(Piece { a: p[N], b: end, arc: None });
    Some(path)
}

impl Router {
    pub(super) fn elastic(&self, a: Port, b: Port, paths: &[Vec<Piece>], pitch: f64) -> Option<Vec<Vec<Piece>>> {
        let count = paths.len();
        if count == 0 || paths[0].is_empty() || paths[count - 1].is_empty() {
            return None;
        }
        // A direct twisted strip needs straight length to distribute its roll.
        if count == 1 && paths[0].len() == 1 && dot(a.row, b.row) < 1. - 1e-10 {
            return None;
        }
        let lead_a = a.lead.max(self.radius);
        let lead_b = b.lead.max(self.radius);
        let length = |path: &[Piece]| path.iter().map(|p| p.length()).sum::<f64>() - lead_a - lead_b;
        let left = &paths[0];
        let right = &paths[count - 1];
        let (l, r) = (length(left), length(right));
        let step = (l + r) / (2. * N as f64);
        if step <= 1e-6 {
            return None;
        }
        let mut target: Spine = std::array::from_fn(|i| {
            let t = i as f64 / N as f64;
            mid(station(left, lead_a + t * l), station(right, lead_a + t * r))
        });
        target[0] = add(a.point, scale(a.exit, lead_a));
        target[1] = add(target[0], scale(a.exit, step));
        target[N] = add(b.point, scale(b.exit, lead_b));
        target[N - 1] = add(target[N], scale(b.exit, step));
        let span = sub(a.point, b.point);
        let corridor = target;
        // A layout allowance, not a material model. Scale the load with
        // horizontal span, cap it in long runs and leave vertical leads alone.
        let sag = (libm::hypot(span[0], span[1]) * 0.045).min(2. * self.bend);
        for x in &mut target[2..N - 1] {
            x[2] -= sag;
        }
        let spacing = (2. * self.radius + self.gap) * 1.16;
        let free = relax(target);
        let mut spine = free;
        let mut slots = Vec::new();
        let mut choices = Vec::new();
        for _ in 0..10 {
            let mut trial = Vec::new();
            for (i, original) in paths.iter().enumerate() {
                let p = gather(spine, a, b, i, count, pitch, spacing);
                let path = fit(p, original[0].a, original.last()?.b, self.bend)?;
                let d = pitch * (i as f64 - (count - 1) as f64 / 2.);
                if self.flaw(&path, a.beside(d), b.beside(d), None).is_some() || !self.clear_of(&path, &trial) {
                    return None;
                }
                trial.push(path);
            }
            let reach = self.radius + self.gap;
            let Some((field, index, piece)) = self.blocked_in(&trial, &mut slots, &mut choices) else {
                return Some(trial);
            };
            // Each fitted half-arc covers two control intervals. Push
            // its neighbourhood back toward the clear side of the wall.
            // Use the free solution to keep that side stable across retries,
            // and the field normal when the guide was already in its corridor.
            let j = (2 * index).saturating_sub(1).clamp(2, N - 2);
            let t = unit(sub(spine[j + 1], spine[j - 1]));
            let delta = sub(corridor[j], free[j]);
            let normal = sub(delta, scale(t, dot(t, delta)));
            let [d, x, y, z] = eval::eval_grad(field, &self.ctx, piece.split().0.b);
            let grad = unit([x, y, z]);
            let dir = if norm(normal) > self.radius { unit(normal) } else { grad };
            let residual = dot(sub(corridor[j], spine[j]), dir);
            let push = scale(dir, (reach - d).max(residual + 1.5 * self.radius).max(self.radius) * 1.8);
            for (i, p) in target.iter_mut().enumerate().take(N - 1).skip(2) {
                *p = add(*p, scale(push, smooth(1. - (i.abs_diff(j) as f64) / 10.)));
            }
            spine = relax(target);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cable_routing_drapes_and_gathers_between_the_leads() {
        let a = Port { point: [0.; 3], exit: [1., 0., 0.], row: [0., 1., 0.], lead: 6. };
        let b = Port { point: [150., 0., 0.], exit: [-1., 0., 0.], ..a };
        let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 0.8, gap: 0.35, bend: 12., by_solid: false };
        let corridor = router.route(a, b, 4, 2.5, [0., 0., 1.]).unwrap();
        let paths = router.elastic(a, b, &corridor, 2.5).unwrap();
        let mut middle = Vec::new();
        for (i, path) in paths.iter().enumerate() {
            let first = path[0];
            let last = *path.last().unwrap();
            assert_eq!(first.a, corridor[i][0].a);
            assert_eq!(last.b, corridor[i][0].b);
            assert_eq!(sub(first.b, first.a), scale(a.exit, a.lead));
            assert_eq!(sub(last.a, last.b), scale(b.exit, b.lead));
            let mut tangent = a.exit;
            for p in path {
                if let Some((c, n, r, _)) = p.arc {
                    assert!(r >= router.bend);
                    assert!(norm(sub(unit(cross(n, sub(p.a, c))), tangent)) < 1e-9);
                    tangent = unit(cross(n, sub(p.b, c)));
                } else {
                    assert!(norm(sub(unit(sub(p.b, p.a)), tangent)) < 1e-9);
                }
            }
            let length = path.iter().map(|p| p.length()).sum::<f64>();
            assert!(length > 150.);
            let centre = station(path, 0.5 * length);
            assert!(centre[2] < 0.);
            for &other in &middle {
                let spacing = norm(sub(centre, other));
                assert!(spacing > 2. * router.radius + router.gap && spacing < 4.);
            }
            middle.push(centre);
        }
    }
}
