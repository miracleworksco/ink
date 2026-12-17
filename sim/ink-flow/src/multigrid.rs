//! Multigrid on the cell grid: the heat's block-diagonal preconditioner,
//! and the pressure solve that makes the flow divergence-free.

use super::*;

/// The conjugate heat's preconditioner: `PressureMg`'s V-cycle on the
/// operator's symmetric part, its coarse cells aggregates of 2^3 cells of
/// one block each, so it is block-diagonal as the system is (a block's
/// residual reaches no other block's cells) and each level's work is O(its
/// cells), however many blocks.
pub(crate) struct BlockMg {
    /// The cell grid, with no face between blocks.
    fine: Lap,
    /// Each cell's block (u32::MAX: held; the preconditioner leaves it 0).
    block: Vec<u32>,
    levels: Vec<Coarse>,
}

/// A coarse level: its cells, each an aggregate of the level above's.
struct Coarse {
    /// The aggregate of each cell above (u32::MAX: none, a held cell).
    parent: Vec<u32>,
    /// Each aggregate's cells above: `child[start[c]..start[c + 1]]`.
    start: Vec<usize>,
    child: Vec<u32>,
    /// Per aggregate: its block and coordinates (halved per level), its
    /// neighbour (aggregate, conductance) below and above along each axis,
    /// its ground conductance, and its diagonal.
    key: Vec<(u32, [usize; 3])>,
    nb: Vec<[(u32, f64); 6]>,
    ground: Vec<f64>,
    diag: Vec<f64>,
}

impl Coarse {
    /// Aggregate a level of `len` cells: each cell's block and coordinates
    /// (None: in none), its neighbours (cell, conductance) per side, and its
    /// ground. Aggregates join cells of one block only, so a face between
    /// blocks (none has conductance) joins none.
    fn new(len: usize, key: impl Fn(usize) -> Option<(u32, [usize; 3])>, nb: impl Fn(usize) -> [(u32, f64); 6], ground: impl Fn(usize) -> f64) -> Coarse {
        let mut index = std::collections::HashMap::new();
        let mut keys = vec![];
        let parent: Vec<u32> = (0..len)
            .map(|i| match key(i) {
                None => u32::MAX,
                Some((k, q)) => *index.entry((k, q.map(|v| v / 2))).or_insert_with(|| {
                    keys.push((k, q.map(|v| v / 2)));
                    keys.len() as u32 - 1
                }),
            })
            .collect();
        let m = keys.len();
        let (mut nbs, mut g) = (vec![[(0u32, 0.0); 6]; m], vec![0.0; m]);
        let mut count = vec![0usize; m + 1];
        for i in 0..len {
            let p = parent[i];
            if p == u32::MAX {
                continue;
            }
            count[p as usize + 1] += 1;
            g[p as usize] += ground(i);
            for (d, (j, c)) in nb(i).into_iter().enumerate() {
                let q = parent[j as usize];
                if c > 0.0 && q != p {
                    nbs[p as usize][d] = (q, nbs[p as usize][d].1 + c);
                }
            }
        }
        for c in 0..m {
            count[c + 1] += count[c];
        }
        let start = count.clone();
        let mut child = vec![0u32; start[m]];
        for (i, p) in parent.iter().enumerate() {
            if *p != u32::MAX {
                child[count[*p as usize]] = i as u32;
                count[*p as usize] += 1;
            }
        }
        let diag = (0..m).map(|c| (g[c] + nbs[c].iter().map(|n| n.1).sum::<f64>()).max(1e-300)).collect();
        Coarse { parent, start, child, key: keys, nb: nbs, ground: g, diag }
    }

    /// y_i = f(i, (A x)_i); a neighbour of conductance 0 (none) skipped when
    /// SKIP (`Lap::sweep`).
    fn map<const SKIP: bool>(&self, x: &[f64], y: &mut [f64], f: impl Fn(usize, f64) -> f64 + Sync) {
        y.par_iter_mut().with_min_len(GRAIN).enumerate().for_each(|(i, y)| {
            let xi = x[i];
            let ax = self.ground[i] * xi + self.nb[i].iter().filter(|(_, c)| !SKIP || *c != 0.0).map(|(j, c)| c * (xi - x[*j as usize])).sum::<f64>();
            *y = f(i, ax);
        });
    }

    /// Damped Jacobi sweeps, as `Lap::smooth`.
    fn smooth<const SKIP: bool>(&self, x: &mut Vec<f64>, b: &[f64], next: &mut Vec<f64>, sweeps: usize, from_zero: bool) {
        for s in 0..sweeps {
            if s == 0 && from_zero {
                x.par_iter_mut().with_min_len(GRAIN).enumerate().for_each(|(i, x)| *x = 0.7 * b[i] / self.diag[i]);
                continue;
            }
            self.map::<SKIP>(x, next, |i, ax| x[i] + 0.7 * (b[i] - ax) / self.diag[i]);
            std::mem::swap(x, next);
        }
    }

    /// Each aggregate's sum of `r` over its cells above.
    fn restrict(&self, r: &[f64]) -> Vec<f64> {
        (0..self.diag.len()).into_par_iter().with_min_len(GRAIN).map(|c| self.child[self.start[c]..self.start[c + 1]].iter().map(|i| r[*i as usize]).sum()).collect()
    }

    /// x += 1.8 xc on each cell above from its aggregate (`PressureMg`'s
    /// over-weighted coarse correction).
    fn prolong(&self, x: &mut [f64], xc: &[f64]) {
        x.par_iter_mut().with_min_len(GRAIN).zip(&self.parent).for_each(|(x, p)| {
            if *p != u32::MAX {
                *x += 1.8 * xc[*p as usize];
            }
        });
    }
}

impl BlockMg {
    /// From the cell grid's face conductances, its ground, and each cell's
    /// block: faces between blocks or to a held cell are cut, a face to a
    /// held cell grounding the cell beside it.
    pub(crate) fn new(n: [usize; 3], mut c: [Vec<f32>; 3], mut ground: Vec<f64>, block: Vec<u32>) -> BlockMg {
        let total = block.len();
        for a in 0..3 {
            let s = [1, n[0], n[0] * n[1]][a];
            for i in 0..total {
                if c[a][i] == 0.0 {
                    continue;
                }
                let j = i - s;
                if block[i] != block[j] || block[i] == u32::MAX {
                    for k in [i, j] {
                        if block[k] != u32::MAX {
                            ground[k] += c[a][i] as f64;
                        }
                    }
                    c[a][i] = 0.0;
                }
            }
        }
        let fine = Lap::new(n, c, ground);
        let mut levels: Vec<Coarse> = vec![];
        if total > 512 {
            let fl = &fine;
            let nb = |i: usize| {
                let q = ijk(i, n);
                let mut out = [(0u32, 0.0); 6];
                for a in 0..3 {
                    let s = [1, n[0], n[0] * n[1]][a];
                    if q[a] > 0 {
                        out[2 * a] = ((i - s) as u32, fl.c[a][i] as f64);
                    }
                    if q[a] + 1 < n[a] {
                        out[2 * a + 1] = ((i + s) as u32, fl.c[a][i + s] as f64);
                    }
                }
                out
            };
            levels.push(Coarse::new(total, |i| (block[i] != u32::MAX).then(|| (block[i], ijk(i, n))), nb, |i| fl.ground[i]));
            while levels.len() < 12 && levels.last().unwrap().diag.len() > 512 {
                let l = levels.last().unwrap();
                let next = Coarse::new(l.diag.len(), |i| Some(l.key[i]), |i| l.nb[i], |i| l.ground[i]);
                // (each block one cell already: no coarser)
                if next.diag.len() == l.diag.len() {
                    break;
                }
                levels.push(next);
            }
        }
        BlockMg { fine, block, levels }
    }

    /// One V-cycle for A x = b on the coarse level `lvl`.
    fn coarse<const SKIP: bool>(&self, lvl: usize, b: &[f64]) -> Vec<f64> {
        let l = &self.levels[lvl];
        let (mut x, mut scratch) = (vec![0.0; b.len()], vec![0.0; b.len()]);
        if lvl + 1 == self.levels.len() {
            l.smooth::<SKIP>(&mut x, b, &mut scratch, 60, true);
            return x;
        }
        l.smooth::<SKIP>(&mut x, b, &mut scratch, 2, true);
        l.map::<SKIP>(&x, &mut scratch, |i, ax| b[i] - ax);
        let next = &self.levels[lvl + 1];
        let xc = self.coarse::<SKIP>(lvl + 1, &next.restrict(&scratch));
        next.prolong(&mut x, &xc);
        l.smooth::<SKIP>(&mut x, b, &mut scratch, 2, false);
        x
    }

    /// One V-cycle for A x = b (symmetric: a valid preconditioner), 0 on the
    /// held cells. A value not finite (a block's overflow, or its input) can
    /// cross a cut face only as 0 x inf, and no step of the cycle makes one
    /// finite again, so an output all finite carried none: only otherwise
    /// is the cycle run again skipping the cut faces.
    pub(crate) fn vcycle(&self, b: &[f64]) -> Vec<f64> {
        let x = self.cycle::<false>(b);
        if x.par_iter().all(|v| v.is_finite()) { x } else { self.cycle::<true>(b) }
    }

    fn cycle<const SKIP: bool>(&self, b: &[f64]) -> Vec<f64> {
        let (mut x, mut scratch) = (vec![0.0; b.len()], vec![0.0; b.len()]);
        if self.levels.is_empty() {
            self.fine.smooth::<SKIP>(&mut x, b, &mut scratch, 60, true);
        } else {
            self.fine.smooth::<SKIP>(&mut x, b, &mut scratch, 2, true);
            self.fine.sweep::<SKIP>(&x, &mut scratch, |i, ax| b[i] - ax);
            let first = &self.levels[0];
            let xc = self.coarse::<SKIP>(0, &first.restrict(&scratch));
            first.prolong(&mut x, &xc);
            self.fine.smooth::<SKIP>(&mut x, b, &mut scratch, 2, false);
        }
        x.par_iter_mut().with_min_len(GRAIN).zip(&self.block).for_each(|(x, k)| {
            if *k == u32::MAX {
                *x = 0.0;
            }
        });
        x
    }
}

/// Run `f(row, values)` over the rows (x fastest, `nx` long) of a grid
/// array: in parallel on a big grid, in this thread on a small one (a
/// coarse multigrid level costs less than handing it to other threads).
fn rows_mut(y: &mut [f64], nx: usize, f: impl Fn(usize, &mut [f64]) + Sync) {
    if y.len() < GRAIN {
        y.chunks_mut(nx).enumerate().for_each(|(r, s)| f(r, s));
    } else {
        y.par_chunks_mut(nx).with_min_len((GRAIN / nx).max(1)).enumerate().for_each(|(r, s)| f(r, s));
    }
}

/// `f(y[i], x[i])` for every i: in parallel on a big array.
pub(crate) fn zip_mut(y: &mut [f64], x: &[f64], f: impl Fn(&mut f64, f64) + Sync) {
    if y.len() < GRAIN {
        y.iter_mut().zip(x).for_each(|(y, x)| f(y, *x));
    } else {
        y.par_iter_mut().with_min_len(GRAIN).zip(x).for_each(|(y, x)| f(y, *x));
    }
}

/// A cell-grid graph Laplacian: conductance on each face between cells
/// (per axis, faces between cell i-1 and i at index i, 1..n), plus a
/// ground conductance per cell (Dirichlet p = 0 cells get a strong one).
/// A x = sum over faces c (x_i - x_j) + g_i x_i: symmetric positive definite
/// whenever some cell is grounded. Swept row by row (x fastest).
struct Lap {
    n: [usize; 3],
    c: [Vec<f32>; 3],
    ground: Vec<f64>,
    diag: Vec<f64>,
}

impl Lap {
    fn new(n: [usize; 3], c: [Vec<f32>; 3], ground: Vec<f64>) -> Lap {
        let total = n[0] * n[1] * n[2];
        let diag = (0..total)
            .map(|i| {
                let q = ijk(i, n);
                let mut d = ground[i];
                for a in 0..3 {
                    if q[a] > 0 {
                        d += c[a][i] as f64;
                    }
                    if q[a] + 1 < n[a] {
                        let mut q1 = q;
                        q1[a] += 1;
                        d += c[a][index(q1, n)] as f64;
                    }
                }
                d.max(1e-300)
            })
            .collect();
        Lap { n, c, ground, diag }
    }

    fn apply(&self, x: &[f64], y: &mut [f64]) {
        self.map(x, y, |_, ax| ax);
    }

    /// y_i = f(i, (A x)_i), in one sweep.
    fn map(&self, x: &[f64], y: &mut [f64], f: impl Fn(usize, f64) -> f64 + Sync) {
        self.sweep::<false>(x, y, f)
    }

    /// `map`, skipping a face of conductance 0 when SKIP (no value crosses
    /// it, whatever it is; 0 x inf is NaN).
    fn sweep<const SKIP: bool>(&self, x: &[f64], y: &mut [f64], f: impl Fn(usize, f64) -> f64 + Sync) {
        let [nx, ny, nz] = self.n;
        let (sy, sz) = (nx, nx * ny);
        let [c0, c1, c2] = &self.c;
        rows_mut(y, nx, |r, out| {
            let (j, k) = (r % ny, r / ny);
            let base = r * nx;
            for (i, o) in out.iter_mut().enumerate() {
                let l = base + i;
                let xl = x[l];
                let on = |c: f32| !SKIP || c != 0.0;
                let mut s = self.ground[l] * xl;
                if i > 0 && on(c0[l]) {
                    s += c0[l] as f64 * (xl - x[l - 1]);
                }
                if i + 1 < nx && on(c0[l + 1]) {
                    s += c0[l + 1] as f64 * (xl - x[l + 1]);
                }
                if j > 0 && on(c1[l]) {
                    s += c1[l] as f64 * (xl - x[l - sy]);
                }
                if j + 1 < ny && on(c1[l + sy]) {
                    s += c1[l + sy] as f64 * (xl - x[l + sy]);
                }
                if k > 0 && on(c2[l]) {
                    s += c2[l] as f64 * (xl - x[l - sz]);
                }
                if k + 1 < nz && on(c2[l + sz]) {
                    s += c2[l + sz] as f64 * (xl - x[l + sz]);
                }
                *o = f(l, s);
            }
        });
    }

    /// Damped Jacobi sweeps, skipping faces of conductance 0 when SKIP.
    fn smooth<const SKIP: bool>(&self, x: &mut Vec<f64>, b: &[f64], next: &mut Vec<f64>, sweeps: usize, from_zero: bool) {
        for s in 0..sweeps {
            if s == 0 && from_zero {
                zip_mut(x, b, |x, b| *x = b);
                zip_mut(x, &self.diag, |x, d| *x *= 0.7 / d);
                continue;
            }
            self.sweep::<SKIP>(x, next, |i, ax| x[i] + 0.7 * (b[i] - ax) / self.diag[i]);
            std::mem::swap(x, next);
        }
    }

    /// Galerkin coarsening with piecewise-constant aggregation of 2^3 cells:
    /// coarse conductances are sums of the fine faces between aggregates.
    fn coarsen(&self) -> Lap {
        let n = self.n;
        let nc = n.map(|v| v.div_ceil(2));
        let tc = nc[0] * nc[1] * nc[2];
        let mut c: [Vec<f32>; 3] = std::array::from_fn(|_| vec![0.0f32; tc]);
        let mut ground = vec![0.0; tc];
        let linc = |q: [usize; 3]| index(q, nc);
        for i in 0..n[0] * n[1] * n[2] {
            let q = ijk(i, n);
            let cq = q.map(|v| v / 2);
            ground[linc(cq)] += self.ground[i];
            for a in 0..3 {
                // A fine face below q along a crosses aggregates when q[a] is even.
                if q[a] > 0 && q[a].is_multiple_of(2) {
                    c[a][linc(cq)] += self.c[a][i];
                }
            }
        }
        Lap::new(nc, c, ground)
    }
}

struct PressureMg {
    levels: Vec<Lap>,
}

impl PressureMg {
    fn new(fine: Lap) -> PressureMg {
        let mut levels = vec![fine];
        while levels.last().unwrap().ground.len() > 512 && levels.len() < 12 {
            let c = levels.last().unwrap().coarsen();
            levels.push(c);
        }
        PressureMg { levels }
    }
    /// One V-cycle for A x = b at `lvl` (symmetric: a valid preconditioner).
    fn vcycle(&self, lvl: usize, b: &[f64]) -> Vec<f64> {
        let l = &self.levels[lvl];
        let mut x = vec![0.0; b.len()];
        let mut scratch = vec![0.0; b.len()];
        if lvl + 1 == self.levels.len() {
            l.smooth::<false>(&mut x, b, &mut scratch, 60, true);
            return x;
        }
        l.smooth::<false>(&mut x, b, &mut scratch, 2, true);
        l.map(&x, &mut scratch, |i, ax| b[i] - ax);
        let res = &scratch;
        // Restrict: each coarse cell sums the residual of its (up to) 8 cells.
        let c = &self.levels[lvl + 1];
        let (n, nc) = (l.n, c.n);
        let mut rc = vec![0.0; c.ground.len()];
        rows_mut(&mut rc, nc[0], |r, out| {
            let (jc, kc) = (r % nc[1], r / nc[1]);
            for k in 2 * kc..(2 * kc + 2).min(n[2]) {
                for j in 2 * jc..(2 * jc + 2).min(n[1]) {
                    let row = &res[(k * n[1] + j) * n[0]..][..n[0]];
                    for (i, v) in row.iter().enumerate() {
                        out[i / 2] += v;
                    }
                }
            }
        });
        let xc = self.vcycle(lvl + 1, &rc);
        // Aggregation under-corrects smooth errors; over-weighting the coarse
        // correction (symmetric, so still a CG preconditioner) recovers much
        // of the loss.
        rows_mut(&mut x, n[0], |r, out| {
            let (j, k) = (r % n[1], r / n[1]);
            let crow = &xc[((k / 2) * nc[1] + j / 2) * nc[0]..][..nc[0]];
            for (i, v) in out.iter_mut().enumerate() {
                *v += 1.8 * crow[i / 2];
            }
        });
        l.smooth::<false>(&mut x, b, &mut scratch, 2, false);
        x
    }
}

/// The projection's Poisson solve: the graph Laplacian over the faces the
/// flow crosses (`Cells::open`, across periodic faces too), by conjugate
/// gradients preconditioned with the multigrid on the faces within the box.
pub(crate) struct Pressure {
    mg: PressureMg,
    /// The faces across a periodic face (cell pairs), which the multigrid's
    /// grid does not hold.
    wrap: Vec<(usize, usize)>,
}

impl Pressure {
    pub(crate) fn new(g: &Cells) -> Pressure {
        let n = g.n;
        let total = g.total();
        let c: [Vec<f32>; 3] = std::array::from_fn(|a| {
            (0..total)
                .map(|i| {
                    let q = ijk(i, n);
                    if q[a] == 0 {
                        return 0.0;
                    }
                    let mut lo = q;
                    lo[a] -= 1;
                    if g.open[a][index(lo, n)] { 1.0 } else { 0.0 }
                })
                .collect()
        });
        let wrap: Vec<(usize, usize)> =
            (0..3).flat_map(|a| (0..total).filter(move |&l| ijk(l, n)[a] + 1 == n[a] && g.open[a][l]).map(move |l| (l, g.nb(l, a, true).unwrap()))).collect();
        // A trace everywhere keeps bodies with no source definite without
        // disturbing them; a cell with no face (solid, or fluid cut off) is
        // held at 0.
        let ground: Vec<f64> = (0..total).map(|i| if (0..3).any(|a| g.open[a][i] || g.nb(i, a, false).is_some_and(|d| g.open[a][d])) { 1e-9 } else { 1.0 }).collect();
        Pressure { mg: PressureMg::new(Lap::new(n, c, ground)), wrap }
    }

    fn apply(&self, x: &[f64], y: &mut [f64]) {
        self.mg.levels[0].apply(x, y);
        for &(i, j) in &self.wrap {
            let d = x[i] - x[j];
            y[i] += d;
            y[j] -= d;
        }
    }

    /// Solve for `p` from its current value, to a residual `rel` of the
    /// right side's.
    pub(crate) fn solve(&self, rhs: &[f64], p: &mut [f64], rel: f64) {
        let total = rhs.len();
        let norm = |v: &[f64]| dot(v, v).sqrt();
        let tol = rel * norm(rhs).max(1e-300);
        let mut ap = vec![0.0; total];
        self.apply(p, &mut ap);
        let mut r: Vec<f64> = rhs.to_vec();
        zip_mut(&mut r, &ap, |r, a| *r -= a);
        let mut z = self.mg.vcycle(0, &r);
        let mut dir = z.clone();
        let mut rz = dot(&r, &z);
        let mut its = 0;
        while its < 500 && norm(&r) > tol {
            its += 1;
            self.apply(&dir, &mut ap);
            let alpha = rz / dot(&dir, &ap).max(1e-300);
            zip_mut(p, &dir, |x, d| *x += alpha * d);
            zip_mut(&mut r, &ap, |r, a| *r -= alpha * a);
            z = self.mg.vcycle(0, &r);
            let rz2 = dot(&r, &z);
            let beta = rz2 / rz;
            rz = rz2;
            zip_mut(&mut dir, &z, |d, z| *d = z + beta * *d);
        }
    }
}
