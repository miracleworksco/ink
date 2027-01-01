//! The edges of a view, found where the crossings of neighbouring rays stop being one surface
//! seen twice: a crossing gained or lost (a silhouette, a hole's limb), a jump in depth (a
//! step), a turn of the normal the surface's own slope does not explain (a crease), or another
//! part in front. Each is located by casting rays between the two, where it is predicted to be
//! (the faces' tangent planes, the field's slope) and else halfway, until two that differ by it
//! are a hundred-millionth of the model apart, so an edge's points lie on the exact edge, not on
//! a pixel grid. An edge is visible where the changed crossing is the nearest on its side, hidden
//! otherwise.

mod search;
mod tangent;

use crate::trace::{Crossing, Hits, Tracer};
use ink_core::v3::{dot, unit};
use rayon::prelude::*;
use search::{Guess, locate_first_only, locate_in};

/// The least turn that separates two faces, in radians.
pub(crate) const CREASE: f64 = 8f64.to_radians();

/// What counts as an edge between two rays.
#[derive(Clone, Copy, Debug)]
pub struct Tol {
    /// A jump in depth a surface's slope does not explain, mm.
    pub depth: f64,
    /// The cosine of the least turn of the normal that is a crease.
    pub crease: f64,
    /// How far apart two rays are when bisection ends, mm.
    pub stop: f64,
    /// The model's extent, mm (for scale-invariant curvature thresholds).
    pub ext: f64,
}

impl Tol {
    pub fn for_extent(ext: f64) -> Tol {
        Tol { depth: 2e-6 * ext, crease: CREASE.cos(), stop: 1e-8 * ext, ext: ext.max(1e-9) }
    }
}

/// A point of an edge.
#[derive(Clone, Copy, Debug)]
pub struct EdgePoint {
    pub p: [f64; 2],
    pub visible: bool,
    pub depth: f64,
    pub part: u16,
}

fn n64(n: [f32; 3]) -> [f64; 3] {
    n.map(f64::from)
}

/// A run of edge points in order.
#[derive(Clone, Debug)]
pub struct Chain {
    pub pts: Vec<[f64; 2]>,
    pub closed: bool,
    pub visible: bool,
    pub part: u16,
}

/// A view scanned: its grid of rays, what each sees, its edges as chains, its visible smooth
/// tangent-edge chains (where a fillet meets a face smoothly), and dominant tilted planar faces.
pub struct Scan {
    pub origin: [f64; 2],
    /// Model millimetres between ray columns and rows.
    pub pitch: [f64; 2],
    pub nx: usize,
    pub ny: usize,
    /// The part seen at each ray (`NONE` where nothing is), row by row from the bottom.
    pub seen: Vec<u16>,
    pub chains: Vec<Chain>,
    /// Visible smooth-curvature-transition chains (fillet / bend tangent edges).
    pub tangent_chains: Vec<Chain>,
    /// Dominant non-axis-aligned planar face outward unit normals and their grid hit counts.
    pub tilted_faces: Vec<([f64; 3], usize)>,
}

pub const NONE: u16 = u16::MAX;

/// Collect dominant flat non-axis-aligned outward face normals from the scan grid.
fn collect_tilted_faces(firsts: &[Option<Crossing>], nx: usize, ny: usize) -> Vec<([f64; 3], usize)> {
    let axis_cos = 2f64.to_radians().cos();
    let flat_cos = 0.25f64.to_radians().cos();
    let cluster_cos = 1f64.to_radians().cos();
    // (sum_x, sum_y, sum_z, count)
    let mut clusters: Vec<([f64; 3], usize)> = Vec::new();
    let step = if nx.max(ny) > 300 { 2 } else { 1 };
    for j in (1..ny.saturating_sub(1)).step_by(step) {
        for i in (1..nx.saturating_sub(1)).step_by(step) {
            let Some(c) = firsts[j * nx + i] else { continue };
            if c.cut {
                continue;
            }
            let n = n64(c.n);
            if n[0].abs().max(n[1].abs()).max(n[2].abs()) >= axis_cos {
                continue;
            }
            // Must agree with at least two 4-neighbours on the same part (rejects cones/fillets/cylinders).
            let mut same = 0usize;
            for (ni, nj) in [(i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)] {
                if let Some(nb) = firsts[nj * nx + ni]
                    && nb.part == c.part
                    && !nb.cut
                    && dot(n, n64(nb.n)) >= flat_cos
                {
                    same += 1;
                }
            }
            if same < 2 {
                continue;
            }
            if let Some(cl) = clusters.iter_mut().find(|(s, _)| dot(unit(*s), n) >= cluster_cos) {
                cl.0[0] += n[0];
                cl.0[1] += n[1];
                cl.0[2] += n[2];
                cl.1 += 1;
            } else if clusters.len() < 32 {
                clusters.push((n, 1));
            }
        }
    }
    let min_hits = if step == 2 { 8 } else { 16 };
    let mut out: Vec<([f64; 3], usize)> = clusters.into_iter().filter(|(_, cnt)| *cnt >= min_hits).map(|(s, cnt)| (unit(s), cnt * step * step)).collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.1));
    out
}

impl Scan {
    pub fn node(&self, i: usize, j: usize) -> [f64; 2] {
        [self.origin[0] + i as f64 * self.pitch[0], self.origin[1] + j as f64 * self.pitch[1]]
    }

    /// Rays at most `h` apart over the window, their edges located and chained. `hidden` keeps the edges
    /// behind what is seen.
    pub fn new(tracer: &Tracer, window: ([f64; 2], [f64; 2]), h: f64, tol: &Tol, hidden: bool) -> Scan {
        Scan::traced(tracer, window, h, tol, hidden, true, Guess::NEW, false)
    }

    /// As `new`, also detecting visible smooth-curvature-transition (fillet tangent) edges.
    pub fn with_tangents(tracer: &Tracer, window: ([f64; 2], [f64; 2]), h: f64, tol: &Tol, hidden: bool) -> Scan {
        Scan::traced(tracer, window, h, tol, hidden, true, Guess::NEW, true)
    }

    /// As `new`; `windowed` traces the rays between two that differ only where they do.
    fn traced(tracer: &Tracer, window: ([f64; 2], [f64; 2]), h: f64, tol: &Tol, hidden: bool, windowed: bool, guess: Guess, tangents: bool) -> Scan {
        // Fit both ends of an edge-on sheet even when its thickness is less than one
        // paper pitch. Refine only the narrow axis, leaving long views linear in length.
        let pitch = [0, 1].map(|k| {
            let span = window.1[k] - window.0[k];
            if span > 0.0 { h.min(span / crate::fit::MIN_LINE as f64) } else { h }
        });
        // Off round numbers, so no ray runs along a face.
        let origin = [window.0[0] - 1.637_21 * pitch[0], window.0[1] - 1.419_37 * pitch[1]];
        let [nx, ny] = [0, 1].map(|k| ((window.1[k] - origin[k]) / pitch[k]).ceil() as usize + 2);
        let node = |i: usize, j: usize| [origin[0] + i as f64 * pitch[0], origin[1] + j as f64 * pitch[1]];
        const TILE_BAND: usize = 8;
        let timing = std::env::var_os("INK_DRAW_TIMING").is_some();
        let clock = std::time::Instant::now();
        if tracer.first_only() && !hidden {
            let mut firsts: Vec<Option<Crossing>> = vec![None; nx * ny];
            // Process tile-aligned 8-row bands in 8x8 tile blocks so each tile's lazy column and
            // narrowed tapes are initialized by a single thread (eliminating OnceLock contention)
            // and stay L1-resident across all 64 rays.
            firsts.par_chunks_mut(nx * TILE_BAND).enumerate().for_each(|(band, slice)| {
                let j0 = band * TILE_BAND;
                let rows = slice.len() / nx;
                let margin = 0.25 * h;
                let cam = &tracer.cam;
                let mut prev: Option<(Crossing, [f64; 2])> = None;
                let mut ti = 0;
                while ti < nx {
                    let i1 = (ti + TILE_BAND).min(nx);
                    for dj in 0..rows {
                        let row_off = dj * nx;
                        for i in ti..i1 {
                            let p = node(i, j0 + dj);
                            let hit = match prev {
                                Some((pc, pp)) if !pc.cut => {
                                    let by = cam.point([p[0] - pp[0], p[1] - pp[1]], 0.0);
                                    let n = n64(pc.n);
                                    let nd = dot(n, cam.d);
                                    if nd.abs() > 0.1 {
                                        let t_pred = pc.t - dot(n, by) / nd;
                                        let h = [(pc.part, t_pred, margin)];
                                        tracer.seen_hinted(p, std::slice::from_ref(&pc.part), &h, None, f64::INFINITY)
                                    } else {
                                        tracer.seen_preferring(p, std::slice::from_ref(&pc.part), f64::INFINITY)
                                    }
                                }
                                Some((pc, _)) => tracer.seen_preferring(p, std::slice::from_ref(&pc.part), f64::INFINITY),
                                None => tracer.seen(p, f64::INFINITY),
                            };
                            prev = hit.map(|c| (c, p));
                            slice[row_off + i] = hit;
                        }
                    }
                    ti = i1;
                }
            });
            let t_cast = clock.elapsed();
            let seen = firsts.iter().map(|h| h.map_or(NONE, |c| c.part)).collect();
            let tilted_faces = collect_tilted_faces(&firsts, nx, ny);
            // Collect only the grid pairs that actually differ before locating edges, and
            // schedule them in fine chunks so expensive localized features (e.g. small dense
            // fans) load-balance evenly across all cores.
            let mut cands: Vec<(bool, usize)> = Vec::new();
            for j in 0..ny {
                let row = j * nx;
                for i in 0..nx - 1 {
                    let (fa, fb) = (firsts[row + i], firsts[row + i + 1]);
                    if (fa.is_some() || fb.is_some()) && search::has_diff_first_only(&tracer.cam, fa, node(i, j), fb, node(i + 1, j), tol) {
                        cands.push((false, j * (nx - 1) + i));
                    }
                }
            }
            for j in 0..ny - 1 {
                let row = j * nx;
                let next = row + nx;
                for i in 0..nx {
                    let (fa, fb) = (firsts[row + i], firsts[next + i]);
                    if (fa.is_some() || fb.is_some()) && search::has_diff_first_only(&tracer.cam, fa, node(i, j), fb, node(i, j + 1), tol) {
                        cands.push((true, j * nx + i));
                    }
                }
            }
            let resolved: Vec<(bool, usize, Option<EdgePoint>)> = cands
                .into_par_iter()
                .with_max_len(8)
                .map(|(is_up, k)| {
                    let (a, b) = if is_up {
                        let (i, j) = (k % nx, k / nx);
                        ((i, j), (i, j + 1))
                    } else {
                        let (i, j) = (k % (nx - 1), k / (nx - 1));
                        ((i, j), (i + 1, j))
                    };
                    let (fa, fb) = (firsts[a.1 * nx + a.0], firsts[b.1 * nx + b.0]);
                    (is_up, k, locate_first_only(tracer, node(a.0, a.1), fa, node(b.0, b.1), fb, tol, guess))
                })
                .collect();
            let mut across = vec![None; (nx - 1) * ny];
            let mut up = vec![None; nx * (ny - 1)];
            for (is_up, k, e) in resolved {
                if is_up {
                    up[k] = e;
                } else {
                    across[k] = e;
                }
            }
            let t_locate = clock.elapsed();
            let (chains, tangent_chains) = rayon::join(
                || chain(nx, ny, &across, &up, tol.depth.max(1e-12)),
                || if tangents { tangent::chains(tracer, &firsts, |k| across[k].is_some(), |k| up[k].is_some(), (node, h, nx, ny), tol) } else { Vec::new() },
            );
            if timing {
                eprintln!("  scan {}x{}: cast {t_cast:.2?}, locate {:.2?}, chain+tangent {:.2?}", nx, ny, t_locate - t_cast, clock.elapsed() - t_locate);
            }
            return Scan { origin, pitch, nx, ny, seen, chains, tangent_chains, tilted_faces };
        }
        let mut hits: Vec<Hits> = vec![Hits::default(); nx * ny];
        hits.par_chunks_mut(nx * TILE_BAND).enumerate().for_each(|(band, slice)| {
            let j0 = band * TILE_BAND;
            let rows = slice.len() / nx;
            let mut ti = 0;
            while ti < nx {
                let i1 = (ti + TILE_BAND).min(nx);
                for dj in 0..rows {
                    let row_off = dj * nx;
                    for i in ti..i1 {
                        slice[row_off + i] = tracer.cast(node(i, j0 + dj));
                    }
                }
                ti = i1;
            }
        });
        let t_cast = clock.elapsed();
        let firsts: Vec<Option<Crossing>> = hits.iter().map(|h| h.first().copied()).collect();
        let seen = firsts.iter().map(|h| h.map_or(NONE, |c| c.part)).collect();
        let tilted_faces = collect_tilted_faces(&firsts, nx, ny);
        let find = |a: (usize, usize), b: (usize, usize)| {
            let (ha, hb) = (&hits[a.1 * nx + a.0], &hits[b.1 * nx + b.0]);
            if ha.c.is_empty() && hb.c.is_empty() {
                return [None, None];
            }
            let [seen, behind] = locate_in(tracer, node(a.0, a.1), ha, node(b.0, b.1), hb, tol, hidden, windowed, guess);
            [seen, behind.filter(|_| hidden)]
        };
        // Across: between (i, j) and (i + 1, j). Up: between (i, j) and (i, j + 1).
        let (across, up): (Vec<[Option<EdgePoint>; 2]>, Vec<[Option<EdgePoint>; 2]>) = rayon::join(
            || (0..(nx - 1) * ny).into_par_iter().map(|k| find((k % (nx - 1), k / (nx - 1)), (k % (nx - 1) + 1, k / (nx - 1)))).collect(),
            || (0..nx * (ny - 1)).into_par_iter().map(|k| find((k % nx, k / nx), (k % nx, k / nx + 1))).collect(),
        );
        let t_locate = clock.elapsed();
        let (mut chains, (hidden_chains, tangent_chains)) = rayon::join(
            || {
                let a_vis: Vec<Option<EdgePoint>> = across.iter().map(|e| e[0]).collect();
                let u_vis: Vec<Option<EdgePoint>> = up.iter().map(|e| e[0]).collect();
                chain(nx, ny, &a_vis, &u_vis, tol.depth.max(1e-12))
            },
            || {
                rayon::join(
                    || {
                        if hidden {
                            let a_hid: Vec<Option<EdgePoint>> = across.iter().map(|e| e[1]).collect();
                            let u_hid: Vec<Option<EdgePoint>> = up.iter().map(|e| e[1]).collect();
                            chain(nx, ny, &a_hid, &u_hid, tol.depth.max(1e-12))
                        } else {
                            Vec::new()
                        }
                    },
                    || {
                        if tangents { tangent::chains(tracer, &firsts, |k| across[k][0].is_some(), |k| up[k][0].is_some(), (node, h, nx, ny), tol) } else { Vec::new() }
                    },
                )
            },
        );
        chains.extend(hidden_chains);
        if timing {
            eprintln!("  scan {}x{}: cast {t_cast:.2?}, locate {:.2?}, chain+tangent {:.2?}", nx, ny, t_locate - t_cast, clock.elapsed() - t_locate);
        }

        Scan { origin, pitch, nx, ny, seen, chains, tangent_chains, tilted_faces }
    }
}

/// Edge points (all seen, or all hidden) joined cell by cell into chains: in each cell of four
/// rays, the points on its sides are paired, nearest in depth first (an edge is continuous in depth;
/// two edges crossing in the picture are apart in it).
fn chain(nx: usize, ny: usize, across: &[Option<EdgePoint>], up: &[Option<EdgePoint>], depth_unit: f64) -> Vec<Chain> {
    let na = across.len();
    let point = |id: usize| if id < na { across[id].unwrap() } else { up[id - na].unwrap() };
    let mut links: Vec<[usize; 2]> = vec![[usize::MAX; 2]; na + up.len()];
    let mut link = |a: usize, b: usize| {
        for (x, y) in [(a, b), (b, a)] {
            let slot = links[x].iter().position(|&l| l == usize::MAX).expect("an edge point is in two cells");
            links[x][slot] = y;
        }
    };
    for j in 0..ny - 1 {
        for i in 0..nx - 1 {
            let sides = [j * (nx - 1) + i, (j + 1) * (nx - 1) + i, na + j * nx + i, na + j * nx + i + 1];
            let has = |id: usize| if id < na { across[id].is_some() } else { up[id - na].is_some() };
            let mut ids = [0usize; 4];
            let mut nids = 0usize;
            for id in sides {
                if has(id) {
                    ids[nids] = id;
                    nids += 1;
                }
            }
            if nids >= 2 {
                let cost = |a: usize, b: usize| {
                    let (p, q) = (point(a), point(b));
                    (p.depth - q.depth).abs() / depth_unit + if p.part == q.part { 0.0 } else { 1e12 }
                };
                match ids[..nids] {
                    [a, b] => link(a, b),
                    [a, b, c] => {
                        let (x, y) = [(a, b), (a, c), (b, c)].into_iter().min_by(|p, q| cost(p.0, p.1).total_cmp(&cost(q.0, q.1))).unwrap();
                        link(x, y);
                    }
                    [a, b, c, d] => {
                        let ways = [[(a, b), (c, d)], [(a, c), (b, d)], [(a, d), (b, c)]];
                        let total = |w: &[(usize, usize); 2]| cost(w[0].0, w[0].1) + cost(w[1].0, w[1].1);
                        let way = ways.iter().min_by(|p, q| total(p).total_cmp(&total(q))).unwrap();
                        link(way[0].0, way[0].1);
                        link(way[1].0, way[1].1);
                    }
                    _ => {}
                }
            }
        }
    }
    let exists = |id: usize| if id < na { across[id].is_some() } else { up[id - na].is_some() };
    let mut used = vec![false; links.len()];
    let mut chains = Vec::new();
    let mut walk = |start: usize, used: &mut Vec<bool>| {
        let (mut ids, mut prev, mut at) = (vec![start], usize::MAX, start);
        used[start] = true;
        loop {
            let next = links[at].iter().copied().find(|&l| l != usize::MAX && l != prev && !used[l]);
            let Some(next) = next else { break };
            used[next] = true;
            ids.push(next);
            (prev, at) = (at, next);
        }
        let closed = ids.len() > 2 && links[at].contains(&start);
        let first = point(start);
        chains.push(Chain { pts: ids.iter().map(|&id| point(id).p).collect(), closed, visible: first.visible, part: first.part });
    };
    // Open chains from their ends, then what is left: loops.
    for pass in 0..2 {
        for id in 0..links.len() {
            if !exists(id) || used[id] {
                continue;
            }
            let degree = links[id].iter().filter(|&&l| l != usize::MAX).count();
            if (pass == 0 && degree == 1) || pass == 1 {
                walk(id, &mut used);
            }
        }
    }
    chains.retain(|c| c.pts.len() >= 2);
    chains
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Model;
    use crate::trace::Camera;

    /// Two scans' edges alike: as many chains and points, each point within a hundred-millionth
    /// of the model of one of the other's, as seen and of the same part.
    fn alike(a: &Scan, b: &Scan, ext: f64, what: &str) {
        let points = |s: &Scan| s.chains.iter().flat_map(|c| c.pts.iter().map(move |p| (*p, c.visible, c.part))).collect::<Vec<_>>();
        let (pa, pb) = (points(a), points(b));
        assert_eq!((pa.len(), a.chains.len()), (pb.len(), b.chains.len()), "{what}");
        for (p, vis, part) in &pa {
            let near = pb.iter().filter(|q| q.1 == *vis && q.2 == *part).map(|q| (q.0[0] - p[0]).hypot(q.0[1] - p[1])).fold(f64::INFINITY, f64::min);
            assert!(near <= 1e-8 * ext, "{what}: {p:?} {near:e}");
        }
    }

    /// A block with two tapped #10-32 holes, one along each of two axes, seen from the front:
    /// behind its face, each thread's flanks make a handful of hidden edges between every two
    /// rays. Once the hidden edge between two rays is found, none of the others is located in
    /// search of a seen one that is not there: the view traces 32,331 rays, where that search
    /// took 96,321 for the same outline and 134 hidden chains.
    #[test]
    fn a_hidden_thread_s_edges_are_not_searched_for_a_seen_one() {
        let tap = "(max (thread-iso 4.826 .79375) (slab-z -11 11))";
        let src = format!("(import \"std\") (body block (shape (subtract (box 30 12 12) (place {tap} (at (rot-y 90) (move 5 0 0))) (place {tap} (at (move -8 0 0))))))");
        let model = Model::of(&src);
        let (ext, cam) = (model.extent(), Camera::FRONT);
        let (lo, hi, _) = cam.window(model.lo, model.hi);
        let h = ext / 60.0;
        let tracer = Tracer::of(&model, cam, ([lo[0] - 3.0 * h, lo[1] - 3.0 * h], [hi[0] + 3.0 * h, hi[1] + 3.0 * h]), 8.0 * h, None, false, None);
        let scan = Scan::new(&tracer, (lo, hi), h, &Tol::for_extent(ext), true);
        let rays = tracer.rays.load(std::sync::atomic::Ordering::Relaxed);
        let chains = |visible: bool| scan.chains.iter().filter(|c| c.visible == visible).count();
        assert_eq!((chains(true), chains(false)), (1, 134));
        assert!(rays < 40_000, "{rays} rays");
    }

    #[test]
    fn a_fillet_switch_is_smooth_beside_a_visible_or_hidden_step() {
        // A rib at a rounded plate's edge. Just outside the plate the rolling
        // ball test switches between air and fill away from either field's zero.
        // A notch steps down at x=16.4. A cover in front makes it a hidden edge.
        let src = r#"(import "std")
            (def rib (fillet-union (extrude-z-chamfer (rounded-rect-2d 40 20 4) -6 0 1)
                                   (move (box 6 20 10) 15 0 3) 3 90 (- x 18)))
            (body block (shape (min (subtract rib (move (box 2 2 4) 17.4 10 -0.06))
                                    (move (box 4 4 1) 16 10 12))))"#;
        let model = Model::of(src);
        let tol = Tol::for_extent(model.extent());
        let cam = Camera::TOP;
        let (lo, hi, _) = cam.window(model.lo, model.hi);
        for hidden in [false, true] {
            let tracer = Tracer::of(&model, cam, (lo, hi), 0.96, (!hidden).then_some(-9.0), !hidden, None);
            let pair = |x| {
                let (a, b) = ([x, 10.17], [x + 0.12, 10.17]);
                let (ha, hb) = (tracer.cast(a), tracer.cast(b));
                let before = tracer.rays.load(std::sync::atomic::Ordering::Relaxed);
                let found = locate_in(&tracer, a, &ha, b, &hb, &tol, hidden, true, Guess::NEW);
                let rays = tracer.rays.load(std::sync::atomic::Ordering::Relaxed) - before;
                // Before using the switch normal, the smooth pair alone took
                // thousands of rays. Neither search should fill its bracket.
                assert!(rays < 64, "{rays} rays");
                found
            };
            assert!(pair(16.13).iter().all(Option::is_none));
            let found = pair(16.37);
            let edge = found[usize::from(hidden)].unwrap();
            assert!((edge.p[0] - 16.4).abs() <= tol.stop, "{edge:?}");
            assert!(found[usize::from(!hidden)].is_none());
        }
    }

    /// A rounded-rect block viewed face-on has exact tangent edges where its R5 corner fillets meet
    /// the flat front face (`x = +-15`), while a sharp box and a plain cylinder have none.
    #[test]
    fn tangent_edges_appear_at_fillet_transitions_and_nowhere_on_sharp_or_uniform_solids() {
        let scan_front = |src: &str| {
            let model = Model::of(src);
            let ext = model.extent();
            let cam = Camera::FRONT;
            let (lo, hi, _) = cam.window(model.lo, model.hi);
            let h = ext / 80.0;
            let tracer = Tracer::of(&model, cam, ([lo[0] - 3.0 * h, lo[1] - 3.0 * h], [hi[0] + 3.0 * h, hi[1] + 3.0 * h]), 8.0 * h, None, true, None);
            Scan::with_tangents(&tracer, (lo, hi), h, &Tol::for_extent(ext), false)
        };
        let rounded = scan_front("(import \"std\") (body b (shape (extrude-z (rounded-rect-2d 40 20 5) 0 10)))");
        assert_eq!(rounded.tangent_chains.len(), 2, "two vertical tangent lines at x = +-15: {:?}", rounded.tangent_chains);
        for c in &rounded.tangent_chains {
            assert!(c.pts.iter().all(|p| (p[0].abs() - 15.0).abs() < 1e-4), "tangent line at x = +-15: {:?}", c.pts);
        }
        let sharp = scan_front("(import \"std\") (body b (shape (box 40 20 10)))");
        assert!(sharp.tangent_chains.is_empty(), "sharp box has no tangent edges: {:?}", sharp.tangent_chains);
        let cyl = scan_front("(import \"std\") (body b (shape (extrude-z (circle-2d 10) 0 20)))");
        assert!(cyl.tangent_chains.is_empty(), "uniform cylinder has no tangent edges: {:?}", cyl.tangent_chains);
    }

    #[test]
    fn smooth_tight_curve_search_matches_halving_without_ray_explosion() {
        // A tight R0.6 mm rounded bar scanned at coarse pitch (0.5 mm) turns > 45 deg per grid
        // step: `split` must halve cleanly rather than looping on an empty cut list and casting
        // dozens of tiny sliver rays along smooth surfaces.
        let src = "(import \"std\") (body rod (shape (extrude-z (rounded-rect-2d 8 1.2 0.6) 0 10)))";
        let model = Model::of(src);
        let ext = model.extent();
        let tol = Tol::for_extent(ext);
        let cam = Camera::iso();
        let (lo, hi, _) = cam.window(model.lo, model.hi);
        let h = 0.5;
        let tracer_pred = Tracer::of(&model, cam, ([lo[0] - 3.0 * h, lo[1] - 3.0 * h], [hi[0] + 3.0 * h, hi[1] + 3.0 * h]), 8.0 * h, None, true, None);
        let scan_pred = Scan::traced(&tracer_pred, (lo, hi), h, &tol, false, true, Guess::NEW, false);
        let rays_pred = tracer_pred.rays.load(std::sync::atomic::Ordering::Relaxed);

        let tracer_halve = Tracer::of(&model, cam, ([lo[0] - 3.0 * h, lo[1] - 3.0 * h], [hi[0] + 3.0 * h, hi[1] + 3.0 * h]), 8.0 * h, None, true, None);
        let scan_halve = Scan::traced(&tracer_halve, (lo, hi), h, &tol, false, true, Guess::HALVE, false);
        let rays_halve = tracer_halve.rays.load(std::sync::atomic::Ordering::Relaxed);

        alike(&scan_pred, &scan_halve, ext, "tight smooth curve iso");
        assert!(rays_pred <= rays_halve, "prediction ({rays_pred} rays) should not exceed halving ({rays_halve} rays)");
    }
}
