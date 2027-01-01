//! The section's own dimensions: how thick its flat walls are and how wide the gaps between them
//! (a heatsink's fins, gaps and base), each said once with how many there are, and only where the
//! sizes, steps, holes and pockets dimensioned already do not give it.

use super::across;
use crate::drawing::{Composer, Placed};
use crate::features::Hole;
use crate::geom::*;
use crate::model::Model;
use crate::section::{Flat, flats_for};

/// No more than this many along either way of the section: a shop reads them, not a list.
const MOST: usize = 3;

/// Places along one axis of the model, and which of them the drawing gives one from another.
struct Given {
    at: Vec<f64>,
    set: Vec<usize>,
    tol: f64,
}

impl Given {
    fn place(&mut self, x: f64) -> usize {
        let i = self.at.iter().position(|y| (x - y).abs() <= self.tol).unwrap_or_else(|| {
            self.at.push(x);
            self.set.push(self.set.len());
            self.at.len() - 1
        });
        self.set[i]
    }

    /// Whether `a` and `b` were not given one from the other before now.
    fn join(&mut self, a: f64, b: f64) -> bool {
        let (a, b) = (self.place(a), self.place(b));
        self.set.iter_mut().filter(|s| **s == b).for_each(|s| *s = a);
        a != b
    }
}

impl Composer {
    /// `given`: what is dimensioned already, as a model axis and two places along it.
    pub(in crate::drawing) fn dimension_section_walls(&mut self, model: &Model, sec: &Placed, views: &[Placed], bores: &[Vec<Hole>], given: &[(usize, f64, f64)], ext: f64) {
        let cam = sec.view.cam;
        let clock = std::time::Instant::now();
        let found = flats_for(model, &cam, sec.view.cut.unwrap(), (sec.view.lo, sec.view.hi), &self.precision);
        if std::env::var_os("INK_DRAW_TIMING").is_some() {
            eprintln!("section walls: {} in {:.2?}", found.len(), clock.elapsed());
        }
        for axis in 0..2 {
            // The model axis this way of the picture runs along, and its sense.
            let e = if axis == 0 { cam.u } else { cam.v };
            let k = (0..3).max_by(|&a, &b| e[a].abs().total_cmp(&e[b].abs())).unwrap();
            let on_axis = |p: [f64; 3]| p[k] * e[k].signum();
            let mut known = Given { at: Vec::new(), set: Vec::new(), tol: 2e-3f64.max(1e-5 * ext) };
            let (lo, hi) = (sec.view.lo[axis], sec.view.hi[axis]);
            known.join(lo, hi);
            for &(_, a, b) in given.iter().filter(|g| g.0 == k) {
                known.join(a * e[k].signum(), b * e[k].signum());
            }
            // A step is dimensioned from its view's edge or centred on it, a feature from the datum.
            for (parent, holes) in views.iter().zip(bores) {
                let c = parent.view.cam;
                let deep = |t: f64| on_axis(c.point([0.0; 2], t));
                if c.d[k].abs() > 0.5 {
                    // Looking along this axis: depths, from the face each cut opens in.
                    for h in holes {
                        known.join(deep(h.span.0), deep(h.span.1));
                        h.near_cbores().for_each(|(_, d)| _ = known.join(deep(h.span.0), deep(h.span.0 + d)));
                        h.far_cbores().for_each(|(_, d)| _ = known.join(deep(h.span.1), deep(h.span.1 - d)));
                    }
                    let spans = parent.view.pockets.iter().map(|p| p.span).chain(parent.view.slots.iter().map(|s| s.span)).chain(parent.view.half_bores.iter().map(|h| h.span));
                    spans.for_each(|(a, b)| _ = known.join(deep(a), deep(b)));
                } else {
                    for p in parent.view.pockets.iter() {
                        for (u, size) in [(p.u, p.length), (perp(p.u), p.width)] {
                            let ends = [-0.5, 0.5].map(|f| on_axis(c.point(add(p.centre, mul(u, f * size)), 0.0)));
                            if (ends[0] - ends[1]).abs() > size - known.tol {
                                ends.iter().for_each(|&x| _ = known.join(lo, x));
                            }
                        }
                    }
                    for s in parent.view.slots.iter() {
                        let centre = on_axis(c.point(lerp(s.c1, s.c2, 0.5), 0.0));
                        let along = (on_axis(c.point(s.c1, 0.0)) - on_axis(c.point(s.c2, 0.0))).abs();
                        let half = s.r + 0.5 * along;
                        known.join(lo, centre - half);
                        known.join(lo, centre + half);
                    }
                }
            }

            // Alike walls are one dimension, walls before gaps, the longest first.
            let mut alike: Vec<Vec<&Flat>> = Vec::new();
            for f in found.iter().filter(|f| f.axis == axis && !(f.lo - lo <= known.tol && hi - f.hi <= known.tol)) {
                match alike.iter_mut().find(|g| g[0].solid == f.solid && self.precision.same(g[0].hi - g[0].lo, f.hi - f.lo)) {
                    Some(g) => g.push(f),
                    None => alike.push(vec![f]),
                }
            }
            let long = |g: &[&Flat]| g.iter().map(|f| f.long).sum::<f64>();
            alike.sort_by(|a, b| b[0].solid.cmp(&a[0].solid).then(long(b).total_cmp(&long(a))));
            let mut placed = 0;
            for mut group in alike {
                if placed == MOST {
                    break;
                }
                let mut new = false;
                for f in &group {
                    new |= known.join(f.lo, f.hi);
                }
                if !new {
                    continue;
                }
                let size = self.precision.size(group[0].hi - group[0].lo);
                let label = if group.len() > 1 { format!("{}\u{d7} {size}", group.len()) } else { size };
                // From the outside in, on the side its faces are nearer: from the other its lines would
                // start at something else.
                let mid = 0.5 * (lo + hi);
                group.sort_by(|a, b| (0.5 * (b.lo + b.hi) - mid).abs().total_cmp(&(0.5 * (a.lo + a.hi) - mid).abs()));
                let cross = 0.5 * (sec.view.lo[1 - axis] + sec.view.hi[1 - axis]);
                let done = [false, true].iter().any(|&other| {
                    [8.0, 14.5, 21.0].iter().any(|&off| {
                        group.iter().any(|f| {
                            let side = across(sec, axis, f.lo, f.hi)[usize::from((f.mid < cross - known.tol) != other)];
                            self.place_across(sec, [side; 2], &[off], &label, [false; 4], None)
                        })
                    })
                });
                placed += usize::from(done);
            }
        }
    }
}
