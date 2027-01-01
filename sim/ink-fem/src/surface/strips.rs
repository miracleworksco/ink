use crate::eval::{Ctx, eval_points};
use crate::tape::Tape;
use ink_core::{V3, eval, v3};

pub(crate) const RIM: f64 = 0.866;

/// Each point where its own line, along a direction and as far as a reach, first crosses the surface: out of the part
/// from inside it, into it from outside. Where it does not, the point.
pub(crate) fn crossed(shape: &Tape, ctx: &Ctx, pts: &[V3], along: &[(V3, f64)]) -> Vec<V3> {
    let (mut from, mut read) = (Vec::with_capacity(pts.len()), Vec::with_capacity(pts.len()));
    eval_points(shape, ctx, pts, &mut from);
    let at = |k: usize, t: f64| v3::add(pts[k], v3::scale(along[k].0, if from[k] < 0.0 { t * along[k].1 } else { -t * along[k].1 }));
    // As shares of its reach, how far it is known to stay and where it has crossed.
    let mut span: Vec<(f64, f64)> = vec![(0.0, 0.0); pts.len()];
    let mut past = |probes: &[(usize, f64)]| -> Vec<bool> {
        let to: Vec<V3> = probes.iter().map(|&(k, t)| at(k, t)).collect();
        eval_points(shape, ctx, &to, &mut read);
        read.iter().zip(probes).map(|(f, &(k, _))| f.is_finite() && (*f < 0.0) != (from[k] < 0.0)).collect()
    };
    let mut open: Vec<usize> = (0..pts.len()).filter(|&k| from[k].is_finite() && from[k] != 0.0).collect();
    let mut within = Vec::with_capacity(open.len());
    // By growing steps, for the nearest: halving all of the reach may end at one past a gap.
    let mut last = 0.0;
    for step in (0..8).rev().map(|j| 0.0625f64.powi(j)) {
        let probes: Vec<(usize, f64)> = open.iter().map(|&k| (k, step)).collect();
        open.clear();
        for (k, past) in probes.iter().map(|p| p.0).zip(past(&probes)) {
            if past {
                span[k] = (last, step);
                within.push(k);
            } else {
                open.push(k);
            }
        }
        last = step;
    }
    while !within.is_empty() {
        let probes: Vec<(usize, f64)> = within.iter().map(|&k| (k, 0.5 * (span[k].0 + span[k].1))).collect();
        for (&(k, t), past) in probes.iter().zip(past(&probes)) {
            if past { span[k].1 = t } else { span[k].0 = t }
        }
        within.retain(|&k| span[k].1 - span[k].0 > 2.0 * f64::EPSILON);
    }
    span.into_iter().enumerate().map(|(k, (a, b))| at(k, 0.5 * (a + b))).collect()
}

pub(crate) fn onto_surface(shape: &Tape, ctx: &Ctx, pts: &[V3], n: V3, reach: f64) -> Vec<V3> {
    crossed(shape, ctx, pts, &vec![(n, reach); pts.len()])
}

pub(crate) fn onto_face(shape: &Tape, ctx: &Ctx, pts: &[V3], n: V3, reach: f64) -> Vec<V3> {
    let on = onto_surface(shape, ctx, pts, n, reach);
    let grads = eval::eval_grads(shape, ctx, &on);
    on.into_iter().zip(pts).zip(&grads).map(|((q, p), g)| if v3::direction([g[1], g[2], g[3]]).is_some_and(|g| v3::dot(g, n) >= RIM) { q } else { *p }).collect()
}
