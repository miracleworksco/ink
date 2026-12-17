use super::solid::Solid;
use rayon::prelude::*;
use std::ops::Range;

const MAX_ROWS: f64 = 4096.0;

pub(super) struct Grid {
    y0: f64,
    dy: f64,
    pub(super) rows: usize,
}

impl Grid {
    pub(super) fn new(y0: f64, y1: f64, h: f64) -> Grid {
        Grid::of(y0, y1, ((y1 - y0) / h).ceil().clamp(1.0, MAX_ROWS) as usize, h)
    }
    fn of(y0: f64, y1: f64, rows: usize, h: f64) -> Grid {
        Grid { y0, dy: if y1 > y0 { (y1 - y0) / rows as f64 } else { h }, rows }
    }
    pub(super) fn y(&self, j: u32) -> f64 {
        self.y0 + (j as f64 + 0.5) * self.dy
    }
    pub(super) fn rows(&self, a: f64, b: f64) -> Range<u32> {
        let n = self.rows as f64;
        let lo = (((a - self.y0) / self.dy - 0.5).ceil() - 1.0).clamp(0.0, n);
        let hi = (((b - self.y0) / self.dy - 0.5).floor() + 2.0).clamp(lo, n);
        lo as u32..hi as u32
    }
}

pub(super) fn crossing(p: [f64; 2], q: [f64; 2], y: f64) -> Option<f64> {
    ((p[1] > y) != (q[1] > y)).then(|| p[0] + (y - p[1]) * (q[0] - p[0]) / (q[1] - p[1]))
}

pub(super) fn footprint(s: &Solid, mut g: Grid, cap: usize) -> Option<f64> {
    let ys = |t: &[u32; 3]| {
        let y = t.map(|i| s.p(i)[1]);
        (y[0].min(y[1]).min(y[2]), y[0].max(y[1]).max(y[2]))
    };
    loop {
        let n: usize = s.tris.par_iter().map(|t| g.rows(ys(t).0, ys(t).1).len()).sum();
        if n <= cap {
            break;
        }
        if g.rows == 1 {
            return None;
        }
        let rows = (g.rows / 2).min((g.rows as f64 * cap as f64 / n as f64) as usize).max(1);
        g = Grid::of(g.y0, g.y0 + g.dy * g.rows as f64, rows, g.dy);
    }
    let g = &g;
    let mut spans: Vec<(u32, f64, f64)> = s
        .tris
        .par_iter()
        .flat_map_iter(|t| {
            let p = t.map(|i| [s.p(i)[0], s.p(i)[1]]);
            let (ya, yb) = ys(t);
            g.rows(ya, yb).filter_map(move |j| {
                let xs = (0..3).filter_map(|e| crossing(p[e], p[(e + 1) % 3], g.y(j)));
                let (a, b) = xs.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)));
                (a <= b).then_some((j, a, b))
            })
        })
        .collect();
    debug_assert!(spans.len() <= cap);
    spans.par_sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let (mut sum, mut cur): (f64, Option<(u32, f64, f64)>) = (0.0, None);
    for sp in spans {
        cur = match cur {
            Some((j, a, b)) if j == sp.0 && sp.1 <= b => Some((j, a, b.max(sp.2))),
            Some((_, a, b)) => {
                sum += b - a;
                Some(sp)
            }
            None => Some(sp),
        };
    }
    Some((sum + cur.map_or(0.0, |c| c.2 - c.1)) * g.dy)
}
