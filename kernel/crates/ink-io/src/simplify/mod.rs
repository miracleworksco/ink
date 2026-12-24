//! Closed-mesh simplification to a distance tolerance by half-edge collapses
//! (vertices are a subset of the input's), tried in quadric-error order
//! (Garland and Heckbert 1997). A collapse is kept only if:
//! - the link condition holds and both far vertices keep >= 3 neighbours
//!   (topology, shells and holes unchanged);
//! - no triangle flips or becomes a sliver;
//! - every removed input vertex stays within `tol` of the output triangle it
//!   is tracked to (an upper bound on its distance to the output);
//! - given a field (negative inside), it changes sign within `tol` along the
//!   normal at each new centroid and edge midpoint, so no triangle strays from
//!   the surface between input vertices (thin triangles, concave corners).
//!
//! Creases survive because moving off one takes its vertices out of `tol`.
//! Open-edge, non-fan and `keep` vertices never move.
//!
//! Given `Seams` (where a paint steps), a vertex between two paints moves only
//! along their seam, onto a neighbour on it, and stays within `tol` of the
//! output's seam; each new triangle at a seam reads its own side's paint at its
//! centroid.

mod blocks;
mod collapse;
mod deviation;
mod planes;
#[cfg(test)]
mod tests;

pub use deviation::{Deviation, deviation, deviation_local};

use ink_core::V3;
use ink_core::sign::inside;
use ink_core::v3::{dot, mid, norm, normal, sub};
use ink_kernel::mesh::Mesh;
use rayon::prelude::*;
use std::sync::Arc;

const NONE: u32 = u32::MAX;
const DEAD: [u32; 3] = [NONE; 3];
/// ~0.0025 deg: triangles sharing a flat plane.
const COS_FLAT: f64 = 1.0 - 1e-9;
/// ~25.8 deg: flat-face collar triangles, as opposed to walls, chamfers, and flares.
const COS_COLLAR: f64 = 0.9;

pub struct Simplified {
    pub mesh: Mesh,
    /// Per input vertex, an upper bound (<= tol) on its distance to the output.
    pub moved: Vec<f64>,
    /// The input vertex each output vertex is, and the input triangle each output triangle was.
    pub verts_from: Vec<u32>,
    pub tris_from: Vec<u32>,
}

/// Where a paint steps: each input triangle's paint region (a seam is an edge
/// between two), each vertex's seam (`NONE` off one), and whether points read
/// the paint on a region's side of a seam vertex's seam: `reads(&[(point, seam, region)])`.
pub struct Seams<'a> {
    pub region: &'a [u32],
    pub seam: &'a [u32],
    pub reads: Reads<'a>,
}

pub type Reads<'a> = &'a (dyn Fn(&[(V3, u32, u32)]) -> Vec<bool> + Sync);

/// Negative inside, positive outside.
pub type Field<'a> = &'a (dyn Fn(&[V3]) -> Vec<f64> + Sync);

/// `along_x` caps every edge's x extent (a strip bent along x later); `keep`
/// vertices (where a body's colour changes) neither move nor are collapsed onto.
pub fn simplify(m: &Mesh, tol: f64, field: Option<Field>, along_x: Option<f64>, keep: &[bool], seams: Option<&Seams>) -> Simplified {
    simplify_in(m, tol, field, along_x, keep, seams, None)
}

fn simplify_in(m: &Mesh, tol: f64, field: Option<Field>, along_x: Option<f64>, keep: &[bool], seams: Option<&Seams>, cache: Option<&mut Option<blocks::RetryCache>>) -> Simplified {
    if !(tol > 0.0) {
        let (verts_from, tris_from) = ((0..m.verts.len() as u32).collect(), (0..m.tris.len() as u32).collect());
        return Simplified { mesh: m.clone(), moved: vec![0.0; m.verts.len()], verts_from, tris_from };
    }
    let mut s = State::new(&m.verts, m.verts.clone(), m.tris.clone());
    s.fixed.iter_mut().zip(keep).for_each(|(f, k)| *f |= k);
    if let Some(seams) = seams {
        (s.region, s.seam, s.reads) = (seams.region.to_vec(), seams.seam.to_vec(), Some(seams.reads));
    }
    s.along_x = along_x.unwrap_or(f64::INFINITY);
    s.snap_planar_rims(tol, field);
    s.init_quadrics();
    let grid = s.grid();
    if let Some(slot) = cache {
        // Reuse the Pass-1 spatial grid on retries so a tiny snapped-vertex shift does not
        // perturb block boundaries, and check planes per-vertex (matching plane equations).
        let same_planes = slot.as_ref().is_some_and(|c| c.planes.as_ref() == s.planes.as_ref());
        if slot.is_none() || !same_planes {
            let use_grid = slot.as_ref().map_or(grid, |c| c.grid);
            *slot = Some(blocks::RetryCache {
                planes: Arc::clone(&s.planes),
                grid: use_grid,
                pos: s.pos.clone(),
                fixed: s.fixed.clone(),
                quad: s.quad.clone(),
                vert_planes: s.vert_planes.clone(),
                pass0: Default::default(),
                tris_after0: Vec::new(),
                pass1: Default::default(),
            });
        }
        let c = slot.as_mut().unwrap();
        let use_grid = c.grid;
        let mut dirty_v: Vec<bool> = (0..s.pos.len())
            .into_par_iter()
            .map(|v| c.fixed[v] != s.fixed[v] || c.pos[v] != s.pos[v] || c.quad[v].0 != s.quad[v].0 || c.vert_planes[v] != s.vert_planes[v])
            .collect();
        c.pos.clone_from(&s.pos);
        c.fixed.clone_from(&s.fixed);
        c.quad.clone_from(&s.quad);
        c.vert_planes.clone_from(&s.vert_planes);
        s.by_blocks(tol, field, use_grid, 0.0, Some((&mut c.pass0, None, &mut dirty_v)));
        let after0_now = s.tris.clone();
        let prev_after0 = if c.tris_after0.is_empty() { None } else { Some(c.tris_after0.as_slice()) };
        s.by_blocks(tol, field, use_grid, 0.5, Some((&mut c.pass1, prev_after0, &mut dirty_v)));
        c.tris_after0 = after0_now;
    } else {
        s.by_blocks(tol, field, grid, 0.0, None);
        s.by_blocks(tol, field, grid, 0.5, None);
    }
    s.grain = GRAIN;
    s.run(tol, field);
    s.finish()
}

/// `simplify`, re-run (up to 3 times) keeping input vertices around any output
/// self-crossings, which volume meshers refuse. The input must not cross itself.
pub fn simplify_uncrossed(m: &Mesh, tol: f64, field: Option<Field>, along_x: Option<f64>, keep: &[bool], seams: Option<&Seams>) -> Simplified {
    simplify_uncrossed_checking(m, tol, field, along_x, keep, seams, |_| Vec::new())
}

/// As `simplify_uncrossed`, also pinning around output triangles flagged by
/// `extra_bad` (such as world-placed STL float32 folds). If retries still leave
/// `extra_bad` triangles while the unsimplified input has none, return `m`.
pub fn simplify_uncrossed_checking(
    m: &Mesh,
    tol: f64,
    field: Option<Field>,
    along_x: Option<f64>,
    keep: &[bool],
    seams: Option<&Seams>,
    extra_bad: impl Fn(&Mesh) -> Vec<u32>,
) -> Simplified {
    let mut keep: Vec<bool> = (0..m.verts.len()).map(|v| keep.get(v).copied().unwrap_or(false)).collect();
    let mut cache: Option<blocks::RetryCache> = None;
    let mut out = simplify_in(m, tol, field, along_x, &keep, seams, Some(&mut cache));
    let mut cleared = false;
    for _ in 0..3 {
        let o = &out.mesh;
        let side = 2.0 * (2.0 * o.area() / o.tris.len().max(1) as f64).sqrt();
        let mut bad = ink_kernel::mesh::crossing(&o.verts, &o.tris, side.max(tol));
        bad.extend(ink_kernel::mesh::folded_triangles(&o.verts, &o.tris, ink_kernel::mesh::Coordinates::Binary));
        // Paint can put a cut very close to another face. A collapse
        // clear in f64 can pierce or fold it once STL or GLB stores f32 positions.
        let rounded: Vec<V3> = o.verts.iter().map(|p| p.map(|x| x as f32 as f64)).collect();
        if rounded.iter().flatten().all(|x| x.is_finite()) && rounded != o.verts {
            bad.extend(ink_kernel::mesh::crossing(&rounded, &o.tris, side.max(tol)));
            bad.extend(ink_kernel::mesh::folded_triangles(&o.verts, &o.tris, ink_kernel::mesh::Coordinates::Stl));
        }
        bad.extend(extra_bad(o));
        bad.sort_unstable();
        bad.dedup();
        if bad.is_empty() {
            cleared = true;
            break;
        }
        let boxes: Vec<(V3, V3)> = bad
            .iter()
            .map(|&t| {
                let p = o.tris[t as usize].map(|i| o.verts[i as usize]);
                (std::array::from_fn(|a| p[0][a].min(p[1][a]).min(p[2][a]) - tol), std::array::from_fn(|a| p[0][a].max(p[1][a]).max(p[2][a]) + tol))
            })
            .collect();
        let added = std::sync::atomic::AtomicBool::new(false);
        keep.par_iter_mut().zip(&m.verts).for_each(|(k, v)| {
            if !*k && boxes.iter().any(|(lo, hi)| (0..3).all(|a| (lo[a]..=hi[a]).contains(&v[a]))) {
                *k = true;
                added.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        // If every vertex near the crossings is already fixed, re-running simplify
        // would produce the exact same mesh.
        if !added.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        out = simplify_in(m, tol, field, along_x, &keep, seams, Some(&mut cache));
    }
    if !cleared && !extra_bad(&out.mesh).is_empty() && extra_bad(m).is_empty() {
        let (verts_from, tris_from) = ((0..m.verts.len() as u32).collect(), (0..m.tris.len() as u32).collect());
        return Simplified { mesh: m.clone(), moved: vec![0.0; m.verts.len()], verts_from, tris_from };
    }
    out
}

const GRAIN: usize = 128;

/// p^T A p + 2 b.p + c, as [a00 a01 a02 a11 a12 a22 b0 b1 b2 c].
#[derive(Clone, Copy, Default)]
struct Quadric([f64; 10]);

impl Quadric {
    fn plane(n: V3, d: f64, w: f64) -> Quadric {
        Quadric([w * n[0] * n[0], w * n[0] * n[1], w * n[0] * n[2], w * n[1] * n[1], w * n[1] * n[2], w * n[2] * n[2], w * d * n[0], w * d * n[1], w * d * n[2], w * d * d])
    }

    fn add(&mut self, o: &Quadric) {
        for k in 0..10 {
            self.0[k] += o.0[k];
        }
    }

    fn eval(&self, p: V3) -> f64 {
        let q = &self.0;
        let [x, y, z] = p;
        q[0] * x * x + q[3] * y * y + q[5] * z * z + 2.0 * (q[1] * x * y + q[2] * x * z + q[4] * y * z) + 2.0 * (q[6] * x + q[7] * y + q[8] * z) + q[9]
    }
}

/// |n| > 1e-8 of the longest edge squared: a sliver's normal means nothing.
pub fn has_area(t: [V3; 3], n: V3) -> bool {
    let l2 = max_edge2(t);
    dot(n, n) > 1e-16 * l2 * l2
}

fn max_edge2(t: [V3; 3]) -> f64 {
    (0..3).map(|k| dot(sub(t[(k + 1) % 3], t[k]), sub(t[(k + 1) % 3], t[k]))).fold(0.0, f64::max)
}

fn centroid(p: [V3; 3]) -> V3 {
    std::array::from_fn(|a| (p[0][a] + p[1][a] + p[2][a]) / 3.0)
}

fn segment_dist2(p: V3, [a, b]: [V3; 2]) -> f64 {
    let (ab, ap) = (sub(b, a), sub(p, a));
    let l = dot(ab, ab);
    let s = if l > 0.0 { (dot(ap, ab) / l).clamp(0.0, 1.0) } else { 0.0 };
    let q = sub(ap, ab.map(|c| c * s));
    dot(q, q)
}

fn probe(m: V3, n: V3, tol: f64) -> [V3; 2] {
    let s = tol / norm(n);
    [std::array::from_fn(|a| m[a] - s * n[a]), std::array::from_fn(|a| m[a] + s * n[a])]
}

fn ids(slot: &[u32; 3]) -> impl Iterator<Item = u32> + '_ {
    slot.iter().copied().take_while(|&p| p != NONE)
}

struct Near {
    a: V3,
    ab: V3,
    ac: V3,
    bc: V3,
    /// ab.ab, ab.ac, ac.ac, bc.bc, and 1 / (ab.ab ac.ac - (ab.ac)^2).
    d: [f64; 5],
}

impl Near {
    fn new([a, b, c]: [V3; 3]) -> Near {
        let (ab, ac, bc) = (sub(b, a), sub(c, a), sub(c, b));
        let (aa, ax, cc) = (dot(ab, ab), dot(ab, ac), dot(ac, ac));
        Near { a, ab, ac, bc, d: [aa, ax, cc, dot(bc, bc), 1.0 / (aa * cc - ax * ax)] }
    }

    /// A sliver (no inverse) gives NaN, out of tolerance.
    fn dist2(&self, p: V3) -> f64 {
        let ap = sub(p, self.a);
        let (e, f) = (dot(ap, self.ab), dot(ap, self.ac));
        let [aa, ax, cc, bb, inv] = self.d;
        let v = (cc * e - ax * f) * inv;
        let w = (aa * f - ax * e) * inv;
        if v >= 0.0 && w >= 0.0 && v + w <= 1.0 {
            let q = [ap[0] - v * self.ab[0] - w * self.ac[0], ap[1] - v * self.ab[1] - w * self.ac[1], ap[2] - v * self.ab[2] - w * self.ac[2]];
            return dot(q, q);
        }
        let seg = |o: V3, d: V3, dd: f64| {
            let t = (dot(o, d) / dd).clamp(0.0, 1.0);
            let q = [o[0] - t * d[0], o[1] - t * d[1], o[2] - t * d[2]];
            dot(q, q)
        };
        let bp = sub(ap, self.ab);
        seg(ap, self.ab, aa).min(seg(ap, self.ac, cc)).min(seg(bp, self.bc, bb))
    }
}

/// Whether the field passes every probe pair in each list: inside behind, outside in front.
fn passes_flat(field: Field, pts: &[V3], counts: &[usize]) -> Vec<bool> {
    if pts.is_empty() {
        return vec![true; counts.len()];
    }
    let f = field(pts);
    let mut at = 0;
    counts
        .iter()
        .map(|&n| {
            let ok = (0..n).all(|k| inside(f[at + 2 * k]) && !inside(f[at + 2 * k + 1]));
            at += 2 * n;
            ok
        })
        .collect()
}

/// Collapse u onto v; `checked` once tracked vertices and field have been checked.
#[derive(Clone, Copy)]
struct Candidate {
    cost: f64,
    u: u32,
    v: u32,
    checked: bool,
}

/// The cheapest valid-shape collapse; or, once one was refused, every one that
/// keeps tracked vertices within tol, in cost order, with its field probes and
/// any paint-seam side probes to batch-verify before evaluating the field.
enum Proposal {
    Shape(Option<Candidate>),
    Checked(Vec<(Candidate, Vec<[V3; 2]>, Vec<(V3, u32, u32)>)>),
}

impl Candidate {
    /// Cost, then a vertex hash (a bijection, so keys stay distinct): vertex
    /// numbers follow space, so ties broken by number leave few local minima.
    fn key(&self) -> u64 {
        let mut h = self.u.wrapping_mul(0x9E37_79B1);
        h ^= h >> 15;
        h = h.wrapping_mul(0x85EB_CA77);
        h ^= h >> 13;
        ((self.cost as f32).to_bits() as u64) << 32 | h as u64
    }
}

#[derive(Default)]
struct Plan {
    u: u32,
    v: u32,
    /// Triangle index, replacement (or DEAD), and its normal for fold checks and probes.
    rewrite: Vec<(u32, [u32; 3], V3)>,
    assign: Vec<(u32, u32, f64)>,
}

struct State<'a> {
    orig: &'a [V3],
    /// `orig`, but with rim vertices snapped onto adjacent flat planes.
    pos: Vec<V3>,
    tris: Vec<[u32; 3]>,
    quad: Vec<Quadric>,
    fixed: Vec<bool>,
    /// Vertices whose every collapse the field refused.
    stays: Vec<bool>,
    vt: Vec<Vec<u32>>,
    /// Removed vertices tracked to each triangle: a list through `next`.
    head: Vec<u32>,
    next: Vec<u32>,
    owner: Vec<u32>,
    moved: Vec<f64>,
    /// Detected flat planes, `n.p + d = 0`.
    planes: Arc<[(V3, f64)]>,
    /// Planes each vertex must stay on (`NONE`-terminated).
    vert_planes: Vec<[u32; 3]>,
    plane_eps: f64,
    tol: f64,
    along_x: f64,
    grain: usize,
    /// Each triangle's paint region (empty: one), each vertex's seam (`Seams`).
    region: Vec<u32>,
    seam: Vec<u32>,
    reads: Option<Reads<'a>>,
}

impl<'a> State<'a> {
    fn new(orig: &'a [V3], pos: Vec<V3>, tris: Vec<[u32; 3]>) -> State<'a> {
        Self::new_in(orig, pos, tris, true)
    }

    pub(super) fn new_seq(orig: &'a [V3], pos: Vec<V3>, tris: Vec<[u32; 3]>) -> State<'a> {
        Self::new_in(orig, pos, tris, false)
    }

    fn new_in(orig: &'a [V3], pos: Vec<V3>, tris: Vec<[u32; 3]>, parallel: bool) -> State<'a> {
        let nv = pos.len();
        let mut deg = vec![0u32; nv];
        for t in &tris {
            for &i in t {
                deg[i as usize] += 1;
            }
        }
        let mut vt: Vec<Vec<u32>> = deg.into_iter().map(|d| Vec::with_capacity(d as usize)).collect();
        for (ti, t) in tris.iter().enumerate() {
            for &i in t {
                vt[i as usize].push(ti as u32);
            }
        }
        let fixed = if parallel {
            (0..nv).into_par_iter().map(|u| !closed_fan(&tris, &vt[u], u as u32)).collect()
        } else {
            (0..nv).map(|u| !closed_fan(&tris, &vt[u], u as u32)).collect()
        };
        let nt = tris.len();
        State {
            orig,
            pos,
            tris,
            quad: vec![Quadric::default(); nv],
            fixed,
            stays: vec![false; nv],
            vt,
            head: vec![NONE; nt],
            next: vec![NONE; nv],
            owner: vec![NONE; nv],
            moved: vec![0.0; nv],
            planes: Arc::from([]),
            vert_planes: vec![[NONE; 3]; nv],
            plane_eps: 0.0,
            tol: 0.0,
            along_x: f64::INFINITY,
            grain: usize::MAX,
            region: Vec::new(),
            seam: vec![NONE; nv],
            reads: None,
        }
    }

    fn init_quadrics(&mut self) {
        self.quad.fill(Quadric::default());
        for t in &self.tris {
            let p = self.tri(*t);
            let n = normal(p);
            let l = norm(n);
            if l > 0.0 {
                let nn = n.map(|c| c / l);
                let q = Quadric::plane(nn, -dot(nn, p[0]), 0.5 * l);
                for &i in t {
                    self.quad[i as usize].add(&q);
                }
            }
        }
    }

    fn tri(&self, [a, b, c]: [u32; 3]) -> [V3; 3] {
        [self.pos[a as usize], self.pos[b as usize], self.pos[c as usize]]
    }

    /// The removed vertices tracked to triangle t.
    fn tracked(&self, t: u32) -> impl Iterator<Item = u32> + '_ {
        std::iter::successors(Some(self.head[t as usize]).filter(|&w| w != NONE), |&w| Some(self.next[w as usize]).filter(|&w| w != NONE))
    }

    fn finish(self) -> Simplified {
        let nv = self.pos.len();
        let mut index = vec![NONE; nv];
        let (mut verts, mut verts_from) = (Vec::new(), Vec::new());
        let (tris_from, tris): (Vec<u32>, Vec<[u32; 3]>) = self
            .tris
            .iter()
            .enumerate()
            .filter(|t| *t.1 != DEAD)
            .map(|(k, t)| {
                let t = t.map(|w| {
                    if index[w as usize] == NONE {
                        index[w as usize] = verts.len() as u32;
                        verts.push(self.pos[w as usize]);
                        verts_from.push(w);
                    }
                    index[w as usize]
                });
                (k as u32, t)
            })
            .unzip();
        Simplified { mesh: Mesh { verts, tris }, moved: self.moved, verts_from, tris_from }
    }
}

/// The two vertices after `c` in triangle `tri`, in its winding.
fn fan_step(tri: [u32; 3], c: u32) -> (u32, u32) {
    if tri[0] == c {
        (tri[1], tri[2])
    } else if tri[1] == c {
        (tri[2], tri[0])
    } else {
        (tri[0], tri[1])
    }
}

/// Each edge of u's triangles shared by exactly two, opposite ways, in one fan.
fn closed_fan(tris: &[[u32; 3]], tu: &[u32], u: u32) -> bool {
    let len = tu.len();
    if len < 3 {
        return false;
    }
    if len <= 16 {
        let mut step = [(0u32, 0u32); 16];
        for (idx, &t) in tu.iter().enumerate() {
            let pair = fan_step(tris[t as usize], u);
            if step[..idx].iter().any(|s| s.0 == pair.0) {
                return false;
            }
            step[idx] = pair;
        }
        return one_cycle(&step[..len]);
    }
    let step: Vec<(u32, u32)> = tu.iter().map(|&t| fan_step(tris[t as usize], u)).collect();
    let mut from: Vec<u32> = step.iter().map(|s| s.0).collect();
    from.sort_unstable();
    !from.windows(2).any(|w| w[0] == w[1]) && one_cycle(&step)
}

/// Whether the steps, each starting at a distinct vertex, chain into one cycle through all of them.
fn one_cycle(step: &[(u32, u32)]) -> bool {
    let (start, mut at, mut n) = (step[0].0, step[0].1, 1);
    while at != start {
        match step.iter().find(|s| s.0 == at) {
            Some(s) if n < step.len() => {
                at = s.1;
                n += 1;
            }
            _ => return false,
        }
    }
    n == step.len()
}
