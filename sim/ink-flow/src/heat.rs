//! Conjugate heat on the solved flow: a steady energy solve on the
//! lattice's cells, advected by the flow's time average made exactly
//! divergence-free on the cells' faces.

use super::*;
use ink_core::interval::I;

/// The conjugate heat's tolerance: the 2-norm of the whole equation's
/// residual (its second-order corrections included) at the temperatures
/// returned, over each block's, relative to that block's sources. Its value is Fluent's default convergence
/// criterion for the energy equation, 1e-6 (ANSYS FLUENT 12.0 User's
/// Guide, 26.18.1), whose residual is measured otherwise (summed |r| over
/// the sum of |a_P T_P|): the same value, not the same test.
pub(crate) const HEAT_TOL: f64 = 1e-6;
/// Its solves within the corrections stop at this fraction of where each
/// starts (OpenFOAM's relTol within a step).
const HEAT_REL: f64 = 0.01;
/// Iterations per solve, and advection corrections, at most.
pub(crate) const HEAT_ITERATIONS: usize = 2000;
const HEAT_CORRECTIONS: usize = 1000;

/// The heat's cells and faces, as the lattice's geometry made them (one rule
/// for flow and heat: `ink_lbm::Solution`): the lattice's fluid, the ports'
/// cells (outside the lattice and the heat, whatever else holds them), each
/// cell's neighbour along each axis (across a periodic face, the opposite
/// face's cell), and the faces the flow crosses (the lattice's links).
/// Faces are stored per axis by the cell below them: face `l` along `a` is
/// between cell `l` and its neighbour above.
pub(crate) struct Cells {
    pub(crate) n: [usize; 3],
    pub(crate) h: f64,
    pub(crate) o: V3,
    pub(crate) periodic: [bool; 3],
    pub(crate) fluid: Vec<bool>,
    pub(crate) port: Vec<bool>,
    pub(crate) open: [Vec<bool>; 3],
}

impl Cells {
    pub(crate) fn from(sol: &ink_lbm::Solution) -> Cells {
        let n = sol.dims;
        let fluid: Vec<bool> = sol.body.iter().map(|b| *b != u32::MAX).collect();
        let port: Vec<bool> = sol.port_of.iter().map(|p| *p != 0).collect();
        let mut c = Cells { n, h: sol.h, o: sol.origin, periodic: sol.periodic, fluid, port, open: Default::default() };
        let total = n[0] * n[1] * n[2];
        c.open = std::array::from_fn(|a| (0..total).map(|l| sol.links[l] & (1 << a) != 0 && c.fluid[l] && c.nb(l, a, true).is_some_and(|u| c.fluid[u])).collect());
        c
    }
    pub(crate) fn total(&self) -> usize {
        self.n[0] * self.n[1] * self.n[2]
    }
    /// Cell `l`'s neighbour along axis `a`, above or below: across a
    /// periodic face, the opposite face's cell; none past another face.
    pub(crate) fn nb(&self, l: usize, a: usize, up: bool) -> Option<usize> {
        let mut q = ijk(l, self.n);
        if up {
            q[a] += 1;
            if q[a] == self.n[a] {
                if !self.periodic[a] {
                    return None;
                }
                q[a] = 0;
            }
        } else if q[a] == 0 {
            if !self.periodic[a] {
                return None;
            }
            q[a] = self.n[a] - 1;
        } else {
            q[a] -= 1;
        }
        Some(index(q, self.n))
    }
    fn cell_pos(&self, l: usize) -> V3 {
        let q = ijk(l, self.n);
        std::array::from_fn(|a| self.o[a] + (q[a] as f64 + 0.5) * self.h)
    }
}

/// The value at the face between `cur` and `next`, the flow coming from
/// `prev` through `cur`: second order where the values change smoothly,
/// `cur` (first-order upwind) at an extremum, never outside [cur, next]
/// (van Leer's limiter, as the harmonic mean of the two differences).
fn upwind_face(prev: f64, cur: f64, next: f64) -> f64 {
    let (d0, d1) = (cur - prev, next - cur);
    if d0 * d1 > 0.0 { cur + d0 * d1 / (d0 + d1) } else { cur }
}

/// The flow on the cells' faces for the heat solve: each face's normal
/// velocity, the mean of its two cells' where the link between them is open
/// (none across walls, the box and into the ports' cells, which are outside
/// the lattice), changed least (less the gradient of phi) so that every
/// cell's net outflow is its source: none, or at a port's edge the flow the
/// lattice measured that node's port links bringing in (`edge`, per node,
/// in one body and with its sign: what leaves a body into a port and what
/// comes into another from it are not netted). The lattice's flow conserves
/// mass on its links, not on these faces, and node velocities miss the flow
/// beyond the last node at a curved wall (5% of a 3-cell-radius channel's);
/// the projection takes both out, so the advection carries the measured
/// flow and energy exactly (`heat`). The measured flows balance to the
/// steadiness asked (1e-4): within each body joined by open faces, what is
/// left is shared among its edge nodes by their flows. (Each port's whole
/// flow spread over its cells by their open faces made two passages of
/// unequal resistance between shared ports carry the same flow, 207 and 207
/// mm^3/s for the lattice's 280 and 133; per port cell, a port between two
/// bodies netted what left one and came into the other and joined them.)
pub(crate) fn faces(g: &Cells, velocity: &[V3], edge: &[f64]) -> (Vec<Vec<f64>>, Vec<f64>) {
    let h = g.h;
    let total = g.total();
    let open = &g.open;
    let mut u: Vec<Vec<f64>> = (0..3)
        .map(|a| {
            (0..total)
                .into_par_iter()
                .map(|l| match g.nb(l, a, true) {
                    Some(up) if open[a][l] => 0.5 * (velocity[l][a] + velocity[up][a]),
                    _ => 0.0,
                })
                .collect()
        })
        .collect();
    // the bodies the open faces join (union-find), and each one's sources
    // balanced
    let mut parent: Vec<usize> = (0..total).collect();
    for a in 0..3 {
        for l in 0..total {
            if let Some(up) = g.nb(l, a, true).filter(|_| open[a][l]) {
                let (x, y) = (find(&mut parent, l), find(&mut parent, up));
                parent[x] = y;
            }
        }
    }
    let body: Vec<usize> = (0..total).map(|l| find(&mut parent, l)).collect();
    // per body, what comes in (pos) and goes out (neg): both scaled to their
    // harmonic mean, so a body with flow only one way has none (exactly)
    let (mut pos, mut neg) = (vec![0.0; total], vec![0.0; total]);
    for l in 0..total {
        if edge[l] > 0.0 {
            pos[body[l]] += edge[l];
        } else {
            neg[body[l]] -= edge[l];
        }
    }
    let source: Vec<f64> = (0..total)
        .map(|l| {
            let (p, q) = (pos[body[l]], neg[body[l]]);
            if p == 0.0 || q == 0.0 {
                0.0
            } else if edge[l] > 0.0 {
                edge[l] * 2.0 * q / (p + q)
            } else {
                edge[l] * 2.0 * p / (p + q)
            }
        })
        .collect();
    let pressure = Pressure::new(g);
    // A phi = (source - div u) / h (A x = sum c (x_i - x_j), c = 1 per open
    // face): the net outflow h^2 (div u) + h A phi is the source
    let rhs: Vec<f64> = (0..total)
        .into_par_iter()
        .map(|l| {
            let mut out = 0.0;
            for a in 0..3 {
                out += u[a][l] - g.nb(l, a, false).map_or(0.0, |d| u[a][d]);
            }
            (source[l] - out * h * h) / h
        })
        .collect();
    let mut phi = vec![0.0; total];
    pressure.solve(&rhs, &mut phi, 1e-12);
    for a in 0..3 {
        u[a].par_iter_mut().enumerate().for_each(|(l, v)| {
            if let Some(up) = g.nb(l, a, true).filter(|_| open[a][l]) {
                *v -= (phi[up] - phi[l]) / h;
            }
        });
    }
    (u, source)
}

/// How much of the `h` mm from `from` along axis `a` lies outside `solid`: none where bounds show it solid
/// throughout, else halved to a millionth of the way where they show neither.
fn air_along(solid: &Tape, ctx: &Ctx, from: V3, a: usize, h: f64) -> f64 {
    let (mut air, mut todo) = (0.0, vec![(0.0, h)]);
    while let Some((lo, hi)) = todo.pop() {
        let mut b = from.map(I::point);
        b[a] = I::new(from[a] + lo, from[a] + hi);
        let r = ink_core::eval::eval_interval(solid, ctx, b, None);
        if r.hi <= 0.0 {
            continue;
        }
        if r.lo > 0.0 {
            air += hi - lo;
        } else if hi - lo > 1e-6 * h {
            let m = 0.5 * (lo + hi);
            todo.extend([(m, hi), (lo, m)]);
        }
    }
    air
}

/// Steady conjugate heat on the flow's cells (see `Heat`): conduction across
/// faces with the harmonic mean conductivity, advection by the face
/// velocities (conservative, so energy balances exactly; upwind in the
/// matrix, limited second order by deferred correction), BiCGSTAB, until
/// the whole equation's residual is `tol` of the sources (HEAT_TOL).
pub(crate) fn heat(g: &Cells, ht: &Heat, ctx: &Ctx, u: &[Vec<f64>], source: &[f64], density: f64, tol: f64) -> Result<(Vec<f64>, HeatReport), String> {
    let n = g.n;
    let h = g.h;
    let total = g.total();
    let cfluid = &g.fluid;
    let cpts: Vec<V3> = (0..total).map(|l| g.cell_pos(l)).collect();
    // the solid: the field's, where the lattice has neither fluid nor a
    // port (a port's cells are outside the heat whatever the field says)
    let solid: Vec<bool> = inside_at(&ht.solid, ctx, &cpts).iter().enumerate().map(|(l, v)| *v && !cfluid[l] && !g.port[l]).collect();
    // W/(mm K), and rho cp in J/(mm^3 K).
    let kc: Vec<f64> = (0..total)
        .map(|l| {
            if cfluid[l] {
                ht.k_fluid * 1e-3
            } else if solid[l] {
                ht.k_solid * 1e-3
            } else {
                0.0
            }
        })
        .collect();
    let rcp = density * ht.cp_fluid * 1e-9;
    // Sources: power over the solid volume in each region.
    let mut qv = vec![0.0; total];
    let mut power_in = 0.0;
    for (name, region, power) in &ht.sources {
        let r = inside_at(region, ctx, &cpts);
        let cells: Vec<usize> = (0..total).filter(|&l| r[l] && solid[l]).collect();
        if cells.is_empty() {
            return Err(format!("heat source '{name}' covers no solid"));
        }
        for &l in &cells {
            qv[l] += power / cells.len() as f64;
        }
        power_in += power;
    }
    let lin = |q: [usize; 3]| index(q, n);
    // How much of the way (mm) between two solid cells' middles is a gap, by the lower cell: a gap thinner
    // than a cell holds no cell of its own, and is no metal.
    let gaps: [Vec<f64>; 3] = std::array::from_fn(|a| {
        (0..total)
            .into_par_iter()
            .map(|l| match g.nb(l, a, true) {
                Some(u) if solid[l] && solid[u] => air_along(&ht.solid, ctx, cpts[l], a, h),
                _ => 0.0,
            })
            .collect()
    });
    // Face `side` (0 below, 1 above) of cell i along axis a: the neighbour,
    // the conduction coefficient (harmonic mean, W/K), and the outward
    // advective capacity flux (W/K). Advection is counted on every face: the
    // velocity is divergence-free over the whole grid (slow in the Brinkman
    // layer), so it conserves energy exactly.
    let face = |i: usize, a: usize, side: usize| -> Option<(usize, f64, f64)> {
        let j = g.nb(i, a, side == 1)?;
        let (ki, kj) = (kc[i], kc[j]);
        // between two fluid nodes, only where the lattice joins them (a wall
        // it found between them, however thin, conducts nothing here)
        let lower = if side == 1 { i } else { j };
        let joined = !(cfluid[i] && cfluid[j]) || g.open[a][lower];
        let gap = gaps[a][lower];
        let c = if !(ki > 0.0 && kj > 0.0 && joined) {
            0.0
        } else if gap > 0.0 {
            // Solid, gap and solid in series, the gap's fluid still.
            h * h / ((h - gap) / ki + gap / (ht.k_fluid * 1e-3))
        } else {
            2.0 * ki * kj / (ki + kj) * h
        };
        let uf = if side == 1 { u[a][i] } else { -u[a][j] };
        Some((j, c, rcp * uf * h * h))
    };
    // Row i: sum_f [c_f (T_i - T_j)] + sum_f F_f T_upwind = q_i, F_f outward
    // (W/K). Stored per cell: 6 (neighbour, coefficient) pairs and a diagonal.
    // Solved for the rise over the inlet temperature (T - T_inlet): fluid
    // comes in at rise 0, so the right side is the sources alone, and where
    // no heat reaches the rise is exactly 0.
    let rows: Vec<(f64, [(usize, f64); 6], f64)> = (0..total)
        .into_par_iter()
        .map(|i| {
            if kc[i] == 0.0 && !cfluid[i] {
                return (1.0, [(i, 0.0); 6], 0.0);
            }
            let (mut d, mut off) = (0.0, [(i, 0.0); 6]);
            let mut net_out = 0.0;
            for a in 0..3 {
                for side in 0..2 {
                    let Some((j, c, flux)) = face(i, a, side) else { continue };
                    net_out += flux;
                    d += c + flux.max(0.0);
                    off[2 * a + side] = (j, -c + flux.min(0.0));
                }
            }
            // A port's edge node that swallows flow passes it out of the
            // domain at its own temperature; one that gives flow takes it in
            // at the inlet temperature (rise 0): on every edge where fluid
            // comes in, whichever port and body. (Elsewhere the faces' net
            // outflow is the projection's round-off: no port.)
            let net_out = if source[i] != 0.0 { net_out } else { 0.0 };
            d += (-net_out).max(0.0);
            (d.max(1e-300), off, qv[i])
        })
        .collect();
    // A x; a coefficient of 0 skipped (no value crosses where none joins:
    // 0 x inf is NaN) only where the product is not finite, as BlockMg's
    // V-cycle does.
    let apply = |x: &[f64], y: &mut [f64]| {
        y.par_iter_mut().with_min_len(GRAIN).enumerate().for_each(|(i, y)| {
            let (d, off, _) = &rows[i];
            *y = d * x[i] + off.iter().map(|(j, c)| c * x[*j]).sum::<f64>();
            if !y.is_finite() {
                *y = d * x[i] + off.iter().filter(|(_, c)| *c != 0.0).map(|(j, c)| c * x[*j]).sum::<f64>();
            }
        });
    };
    let b: Vec<f64> = rows.iter().map(|r| r.2).collect();
    // Each body the heat can cross (conduction or flow between its cells)
    // that is heated needs a way out for it: a cell that passes flow out of
    // the domain. Without one it has no steady state (its temperature grows
    // without end), and a solve would converge on nothing.
    {
        let mut parent: Vec<usize> = (0..total).collect();
        let mut sink = vec![false; total];
        for i in 0..total {
            if kc[i] == 0.0 && !cfluid[i] {
                continue;
            }
            let mut net_out = 0.0;
            for a in 0..3 {
                for side in 0..2 {
                    let Some((j, c, flux)) = face(i, a, side) else { continue };
                    net_out += flux;
                    if c > 0.0 || flux != 0.0 {
                        let (x, y) = (find(&mut parent, i), find(&mut parent, j));
                        parent[x] = y;
                    }
                }
            }
            sink[i] = source[i] < 0.0 && net_out < 0.0;
        }
        let root: Vec<usize> = (0..total).map(|l| find(&mut parent, l)).collect();
        let (mut heating, mut out) = (vec![0.0; total], vec![false; total]);
        for l in 0..total {
            heating[root[l]] += qv[l];
            out[root[l]] |= sink[l];
        }
        for (name, region, _) in &ht.sources {
            let r = inside_at(region, ctx, &cpts);
            if let Some(l) = (0..total).find(|&l| r[l] && solid[l] && heating[root[l]] > 0.0 && !out[root[l]]) {
                let cells = root.iter().filter(|r| **r == root[l]).count();
                return Err(format!(
                    "heat source '{name}' heats a body that nothing cools: its {cells} cells of solid and fluid (the first at {:?}) \
                     pass no flow out through a port and conduct to nothing that does, so no steady temperature exists. Give the \
                     heat a way out: a flow through a port past it, or solid joining it to cooled parts",
                    cpts[l].map(|v| (v * 1e4).round() / 1e4)
                ));
            }
        }
    }
    // A row with no coefficient for another cell (outside the heat, or
    // joined to nothing) is held: its rise is its right side over its
    // diagonal. The rest split into blocks, the rows their coefficients
    // join (the matrix's connected components; held rows join nothing),
    // each solved as its own system: its own Krylov scalars, residual and
    // stopping test, and multigrid aggregates of its own cells, so one
    // block's solve error cannot reach another (a passage a port keeps
    // apart from the one upstream stays at the inlet temperature exactly).
    // (The first step of a block-triangular solve: KLU, Dulmage-Mendelsohn.)
    let held: Vec<bool> = rows.iter().map(|r| r.1.iter().all(|c| c.1 == 0.0)).collect();
    let block: Vec<u32> = {
        let mut parent: Vec<usize> = (0..total).collect();
        for i in (0..total).filter(|&i| !held[i]) {
            for &(j, c) in &rows[i].1 {
                if c != 0.0 && !held[j] {
                    let (x, y) = (find(&mut parent, i), find(&mut parent, j));
                    parent[x] = y;
                }
            }
        }
        let mut id = vec![u32::MAX; total];
        let mut next = 0;
        (0..total)
            .map(|l| {
                if held[l] {
                    return u32::MAX;
                }
                let r = find(&mut parent, l);
                if id[r] == u32::MAX {
                    id[r] = next;
                    next += 1;
                }
                id[r]
            })
            .collect()
    };
    let blocks = block.iter().filter(|k| **k != u32::MAX).max().map_or(0, |k| *k as usize + 1);
    // Preconditioner: multigrid on the operator's symmetric part, a graph
    // Laplacian with the face conductances plus the diffusion upwinding
    // adds (|F| / 2), its aggregates each one block's; then a DILU sweep of
    // the operator itself on what the cycle left (`Dilu`). The cycle holds
    // advection only as a conductance, with no direction: alone, on a
    // passage hundreds of cells long at a high cell Peclet number, BiCGSTAB
    // ran away on it (a water duct 800 cells long at 1 m/s: its first solve
    // ended at 1.5e6 times the residual it began from), where the sweep
    // carries the temperature down the passage: with it the duct settles in
    // 18 iterations over its 11 corrections. The cycle carries conduction
    // across a large solid, where the sweep alone does not: a 100^3
    // aluminium block took 586 iterations with the sweep alone, 1,828 with
    // the cycle alone, and 29 with both.
    let cf: [Vec<f32>; 3] = std::array::from_fn(|a| {
        (0..total)
            .map(|i| {
                let q = ijk(i, n);
                if q[a] == 0 || held[i] {
                    return 0.0;
                }
                let mut m = q;
                m[a] -= 1;
                let j = lin(m);
                // The coefficient row i holds for its lower neighbour along a,
                // and row j for its upper one: symmetric part.
                let cij = -rows[i].1[2 * a].1;
                let cji = -rows[j].1[2 * a + 1].1;
                (0.5 * (cij + cji)).max(0.0) as f32
            })
            .collect()
    });
    let ground: Vec<f64> = (0..total).map(|l| if held[l] { rows[l].0.max(1e-300) } else { 1e-12 }).collect();
    let mg = BlockMg::new(n, cf, ground, block.clone());
    let dilu = Dilu::new(&rows, &held);
    let precond = |r: &[f64]| {
        let mut z = mg.vcycle(r);
        let mut left = vec![0.0; total];
        apply(&z, &mut left);
        zip_mut(&mut left, r, |a, r| *a = r - *a);
        zip_mut(&mut z, &dilu.solve(&left), |z, d| *z += d);
        z
    };
    // The equation is homogeneous in the rise (the limited face values are
    // too), so each block is solved for its rise over its own largest
    // source rounded to a power of 2: exact, so a block's arithmetic is the
    // same at any power, and no residual's square or Krylov product over-
    // or underflows however large or small its sources, or another block's.
    let scale: Vec<f64> = seg_fold(total, &block, blocks, |i| b[i].abs(), max_nan, 0.0)
        .into_iter()
        .map(|m| if m > 0.0 && m.is_finite() { 2f64.powi(m.log2().round().clamp(-1000.0, 1000.0) as i32) } else { 1.0 })
        .collect();
    let scale_of = |i: usize| if block[i] == u32::MAX { 1.0 } else { scale[block[i] as usize] };
    let b: Vec<f64> = (0..total).map(|i| b[i] / scale_of(i)).collect();
    // Each block's sources, the scale of its residuals.
    let sources = seg_norm(&b, &block, blocks);
    // Each block's residual norm, |rhs - A t| over its rows.
    let residual = |rhs: &[f64], t: &[f64]| {
        let mut r = vec![0.0; total];
        apply(t, &mut r);
        r.par_iter_mut().with_min_len(GRAIN).zip(rhs).for_each(|(r, b)| *r = b - *r);
        seg_norm(&r, &block, blocks)
    };
    // Solve to `target` (each block's residual norm); whether each reached it
    // (a norm not finite reaches nothing).
    let solve = |rhs: &[f64], t: &mut [f64], target: &[f64]| {
        let (it, res) = bicgstab(&apply, &precond, rhs, t, &block, target, HEAT_ITERATIONS);
        (it, res.iter().zip(target).all(|(r, t)| r.is_finite() && r <= t))
    };
    let mut t: Vec<f64> = (0..total).map(|l| if held[l] { b[l] / rows[l].0 } else { 0.0 }).collect();
    // Within the corrections, each solve to HEAT_REL of where it starts
    // (OpenFOAM's relTol), with no floor: the residual a correction starts
    // from is what its last solve left plus what the correction changed, so
    // a solve that stops at the answer's tolerance leaves the next start at
    // that tolerance over one less the corrections' contraction, never
    // under it (`a_solve_leaves_its_corrections_room`). Near round-off a
    // solve stops where its true residual stops falling (`bicgstab`).
    let within = |start: &[f64]| start.iter().map(|r| HEAT_REL * r).collect::<Vec<f64>>();
    // Whether a solve left a block where it was while its residual `start`
    // is above `tol` of its sources: its next correction would solve the
    // same system from the same temperatures (a block's solve is its own,
    // and one that ends further off than it began returns where it began,
    // `bicgstab`), so it can never settle, and the corrections end there.
    let stuck = |before: &[f64], t: &[f64], start: &[f64]| {
        let moved = seg_fold(total, &block, blocks, |i| if t[i] == before[i] { 0.0 } else { 1.0 }, f64::max, 0.0);
        start.iter().zip(&sources).zip(&moved).any(|((r, s), m)| *m == 0.0 && !(*r == 0.0 || r / s <= tol))
    };
    let start = residual(&b, &t);
    let before = t.clone();
    let (mut iters, mut solved) = solve(&b, &mut t, &within(&start));
    let mut ended = stuck(&before, &t, &start);
    // Advection to second order where the temperature changes smoothly:
    // the matrix takes each face's upwind value, and the right side the
    // difference to the limited face value (`upwind_face`) at the last
    // solution, solved again until the temperatures settle (deferred
    // correction). Each face's correction leaves one cell and enters the
    // other, so energy still balances.
    let corrected = |t: &[f64]| {
        let mut bc = b.clone();
        for a in 0..3 {
            for lo in 0..total {
                let Some(hi) = g.nb(lo, a, true) else { continue };
                let flux = rcp * u[a][lo] * h * h;
                if flux == 0.0 {
                    continue;
                }
                // Upwind cell, the one behind it, and downwind.
                let (up, down, behind) = if flux > 0.0 { (lo, hi, g.nb(lo, a, false)) } else { (hi, lo, g.nb(hi, a, true)) };
                // (behind in this block only: a held cell, or another block's
                // across a wall, joins nothing here)
                let prev = behind.filter(|&k| !held[k] && block[k] == block[up]).map_or(t[up], |k| t[k]);
                let corr = flux * (upwind_face(prev, t[up], t[down]) - t[up]);
                if !held[lo] {
                    bc[lo] -= corr;
                }
                if !held[hi] {
                    bc[hi] += corr;
                }
            }
        }
        bc
    };
    // Settled when the whole equation, second-order corrections included,
    // holds at the temperatures to `tol` of each block's sources: the
    // residual each correction's solve starts from (OpenFOAM's outer
    // convergence test, residualControl, on the full equation).
    // (relative to each block's sources, the largest; NaN where any is, so
    // that a norm not finite never passes)
    let relative = |r: &[f64]| r.iter().zip(&sources).map(|(r, s)| if *r == 0.0 { 0.0 } else { r / s }).fold(0.0, max_nan);
    let (mut settled, mut corrections) = (false, 0);
    // The answer is accepted on that residual at the temperatures returned,
    // whatever a solve reached. The corrections end there, at a residual not
    // finite, or at a solve that leaves a block short of it where it was
    // (`stuck`: no step left to take).
    loop {
        let bc = corrected(&t);
        let start = residual(&bc, &t);
        let left = relative(&start);
        if left <= tol {
            settled = true;
            break;
        }
        if ended || !left.is_finite() || corrections == HEAT_CORRECTIONS {
            break;
        }
        let before = t.clone();
        let (it, ok) = solve(&bc, &mut t, &within(&start));
        iters += it;
        corrections += 1;
        solved &= ok;
        ended = stuck(&before, &t, &start);
    }
    let t: Vec<f64> = (0..total).map(|i| t[i] * scale_of(i) + ht.inlet_temperature).collect();
    // Judged on the temperatures returned, and every value reported taken
    // from them: adding the inlet temperature rounds a small rise, so the
    // residual is taken again from them.
    let back: Vec<f64> = (0..total).map(|i| if held[i] { 0.0 } else { (t[i] - ht.inlet_temperature) / scale_of(i) }).collect();
    let residual_left = relative(&residual(&corrected(&back), &back));
    let settled = settled && residual_left <= tol;
    // Report.
    let mut hr = HeatReport { power_in, iterations: iters, corrections, residual: residual_left, solved, settled, ..Default::default() };
    hr.max_solid = (0..total).filter(|&l| solid[l]).map(|l| (t[l], cpts[l])).fold((f64::NEG_INFINITY, [0.0; 3]), |a, b| if b.0 > a.0 { b } else { a });
    for (name, region, _) in &ht.sources {
        let r = inside_at(region, ctx, &cpts);
        let cells: Vec<usize> = (0..total).filter(|&l| r[l] && solid[l]).collect();
        hr.sources.push((name.clone(), cells.iter().map(|&l| t[l]).sum::<f64>() / cells.len().max(1) as f64));
    }
    // The energy balance, from the equation's own terms, relative to the
    // inlet temperature: summed over the cells, each face between two of
    // them cancels (the limited advection's corrections too), fluid comes in
    // at the inlet temperature, and what is left is the sources against
    // what the cells that swallow flow pass out at their own temperatures.
    let (mut out, mut cap) = (0.0, 0.0);
    for i in 0..total {
        if held[i] {
            continue;
        }
        let mut net_out = 0.0;
        for a in 0..3 {
            for side in 0..2 {
                if let Some((_, _, flux)) = face(i, a, side) {
                    net_out += flux;
                }
            }
        }
        let sink = if source[i] != 0.0 { (-net_out).max(0.0) } else { 0.0 };
        out += sink * (t[i] - ht.inlet_temperature);
        cap += sink;
    }
    hr.power_out = out;
    hr.outlet_temperature = ht.inlet_temperature + if cap > 0.0 { out / cap } else { 0.0 };
    // Accepted on what is returned: a temperature or a reported value that
    // is not finite (not representable) is the answer's failure.
    hr.representable = (0..total).all(|l| kc[l] == 0.0 || t[l].is_finite())
        && [hr.power_in, hr.power_out, hr.outlet_temperature, hr.max_solid.0]
            .iter()
            .chain(hr.sources.iter().map(|s| &s.1))
            .all(|v| v.is_finite() || *v == f64::NEG_INFINITY && !solid.contains(&true));
    hr.settled &= hr.representable;
    let t = t.iter().enumerate().map(|(l, v)| if kc[l] > 0.0 { *v } else { f64::NAN }).collect();
    Ok((t, hr))
}

/// The root of `x`'s set in a union-find forest (halving its path).
fn find(p: &mut [usize], mut x: usize) -> usize {
    while p[x] != x {
        p[x] = p[p[x]];
        x = p[x];
    }
    x
}
