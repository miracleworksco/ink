//! Deterministic PRNG, bounded parallel task runner, surface sampling, ray grids, and distance stats.

use crate::math::{cross3, dot3, norm3, scale3, sub3};
use crate::step_io::LoadedStep;

/// Simple deterministic PRNG (SplitMix64) so verification is 100% reproducible for a given seed.
pub(super) struct Rng {
    state: u64,
}

impl Rng {
    pub(super) fn new(seed: u64) -> Self {
        Self { state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15) }
    }

    pub(super) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(super) fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
}

/// Memory one `ink` subprocess is budgeted (Build C's largest, an `ink mesh`, peaks near 0.5 GB).
const INK_PROCESS_BYTES: u64 = 2 << 30;

/// Concurrent `ink` subprocesses: one a core, as far as the memory free holds
/// `INK_PROCESS_BYTES` for each (6 where it cannot be read), and at least 1.
pub(super) fn default_worker_budget() -> usize {
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let by_memory = free_memory_bytes().map_or(6, |b| (b / INK_PROCESS_BYTES) as usize);
    cores.min(by_memory).max(1)
}

/// Memory this process may still take: the system's available memory, less where its cgroup
/// (a `systemd-run -p MemoryMax=` scope, a container) holds it to less. `None` off Linux.
fn free_memory_bytes() -> Option<u64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = meminfo.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?.trim().trim_end_matches("kB").trim().parse::<u64>().ok()?;
    let mut free = kb * 1024;
    // cgroup v2: `0::/path` names this process's group; its limit less what it holds now.
    let group = std::fs::read_to_string("/proc/self/cgroup").ok().and_then(|c| c.lines().find_map(|l| l.strip_prefix("0::").map(str::to_string)));
    if let Some(g) = group {
        let dir = std::path::Path::new("/sys/fs/cgroup").join(g.trim_start_matches('/'));
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok().and_then(|s| s.trim().parse::<u64>().ok());
        if let (Some(max), Some(cur)) = (read("memory.max"), read("memory.current")) {
            free = free.min(max.saturating_sub(cur));
        }
    }
    Some(free)
}

pub(super) fn build_grid_rays(bmin: [f64; 3], bmax: [f64; 3]) -> Vec<([f64; 3], [f64; 3])> {
    let size = [(bmax[0] - bmin[0]).max(1.0), (bmax[1] - bmin[1]).max(1.0), (bmax[2] - bmin[2]).max(1.0)];
    let pad = (size[0].max(size[1]).max(size[2]) * 0.25).max(5.0);
    let n = 6usize;
    let mut rays: Vec<([f64; 3], [f64; 3])> = Vec::with_capacity(6 * n * n);
    for axis in 0..3 {
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        for iu in 0..n {
            let fu = (iu as f64 + 0.5) / (n as f64);
            let pu = bmin[u] + fu * (bmax[u] - bmin[u]);
            for iv in 0..n {
                let fv = (iv as f64 + 0.5) / (n as f64);
                let pv = bmin[v] + fv * (bmax[v] - bmin[v]);
                let mut o_lo = [0.0; 3];
                o_lo[axis] = bmin[axis] - pad;
                o_lo[u] = pu;
                o_lo[v] = pv;
                let mut d_pos = [0.0; 3];
                d_pos[axis] = 1.0;
                rays.push((o_lo, d_pos));

                let mut o_hi = [0.0; 3];
                o_hi[axis] = bmax[axis] + pad;
                o_hi[u] = pu;
                o_hi[v] = pv;
                let mut d_neg = [0.0; 3];
                d_neg[axis] = -1.0;
                rays.push((o_hi, d_neg));
            }
        }
    }
    rays
}

fn tri_area_cdf(tris: &[[[f64; 3]; 3]]) -> (Vec<f64>, f64) {
    let mut cdf = Vec::with_capacity(tris.len());
    let mut acc = 0.0;
    for tri in tris {
        acc += 0.5 * norm3(cross3(sub3(tri[1], tri[0]), sub3(tri[2], tri[0])));
        cdf.push(acc);
    }
    (cdf, acc)
}

fn sample_tri_barycentric(tri: [[f64; 3]; 3], rng: &mut Rng) -> [f64; 3] {
    let u = rng.next_f64();
    let v = rng.next_f64();
    let su = u.sqrt();
    let w0 = 1.0 - su;
    let w1 = su * (1.0 - v);
    let w2 = su * v;
    [w0 * tri[0][0] + w1 * tri[1][0] + w2 * tri[2][0], w0 * tri[0][1] + w1 * tri[1][1] + w2 * tri[2][1], w0 * tri[0][2] + w1 * tri[1][2] + w2 * tri[2][2]]
}

pub(super) fn sample_step_faces(step: &LoadedStep, total_samples: usize, per_face_min: usize, rng: &mut Rng) -> (Vec<[f64; 3]>, Vec<[f64; 3]>, Vec<usize>, Vec<usize>) {
    let active_faces: Vec<usize> = step.face_meshes.iter().enumerate().filter(|(_, fm)| !fm.tris.is_empty()).map(|(i, _)| i).collect();
    if active_faces.is_empty() {
        return (vec![], vec![], vec![], vec![]);
    }
    let total_area: f64 = active_faces.iter().map(|&i| step.face_meshes[i].area_mm2.max(1e-6)).sum();
    let base_total = active_faces.len() * per_face_min;
    let extra = total_samples.saturating_sub(base_total);

    let (mut pts, mut nrms, mut sids, mut fids) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());

    for &fmi in &active_faces {
        let fm = &step.face_meshes[fmi];
        let prop = ((fm.area_mm2.max(1e-6) / total_area) * (extra as f64)).round() as usize;
        let count = per_face_min + prop;

        let (cdf, acc) = tri_area_cdf(&fm.tris);
        if acc <= 1e-18 {
            continue;
        }
        for _ in 0..count {
            let pick = rng.next_f64() * acc;
            let ti = cdf.partition_point(|&v| v < pick).min(fm.tris.len() - 1);
            pts.push(sample_tri_barycentric(fm.tris[ti], rng));
            nrms.push(fm.normals[ti]);
            sids.push(fm.solid_idx);
            fids.push(fm.face_idx);
        }
    }
    (pts, nrms, sids, fids)
}

/// STEP->Ink samples: points, their faces' unit normals, and their solid and face indices.
pub(super) type FaceSamples = (Vec<[f64; 3]>, Vec<[f64; 3]>, Vec<usize>, Vec<usize>);

/// About `count` points along every face's boundary on the STEP tessellation (so each B-rep
/// edge from both its faces), evenly spaced by length (at least one a face), each set `inset`
/// into its face. A feature Ink has along an edge the STEP lacks (a 0.1 mm chamfer reads
/// 0.071 mm off at the STEP's corner, and 0.064 mm 0.01 mm in from it) is seen by no sample of
/// the faces' areas that misses that strip. Set in, its face's normal is the one its side probes
/// read along, clear of where Ink's field jumps at the edge (a `repeat-polar` wedge's wall the
/// STEP's plane stands a micron off). Also the spacing (mm).
pub(super) fn sample_step_edges(step: &LoadedStep, count: usize, inset: f64) -> (FaceSamples, f64) {
    use std::collections::HashMap;
    let key = |p: [f64; 3]| p.map(|v| (v + 0.0).to_bits());
    // Each face's boundary: the edges of its triangles that no other of its triangles shares.
    let mut faces: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
    let mut total = 0.0;
    for (fmi, fm) in step.face_meshes.iter().enumerate() {
        let mut uses: HashMap<([u64; 3], [u64; 3]), (usize, usize, u32)> = HashMap::new();
        for (ti, t) in fm.tris.iter().enumerate() {
            for e in 0..3 {
                let (a, b) = (key(t[e]), key(t[(e + 1) % 3]));
                let k = if a <= b { (a, b) } else { (b, a) };
                uses.entry(k).or_insert((ti, e, 0)).2 += 1;
            }
        }
        let mut edges: Vec<(usize, usize)> = uses.into_values().filter(|u| u.2 == 1).map(|u| (u.0, u.1)).collect();
        edges.sort_unstable();
        total += edges.iter().map(|&(ti, e)| norm3(sub3(fm.tris[ti][(e + 1) % 3], fm.tris[ti][e]))).sum::<f64>();
        if !edges.is_empty() {
            faces.push((fmi, edges));
        }
    }
    let mut out: FaceSamples = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    if faces.is_empty() || count == 0 || !(total > 0.0) {
        return (out, 0.0);
    }
    let spacing = total / count as f64;
    for (fmi, edges) in faces {
        let fm = &step.face_meshes[fmi];
        let mut push = |ti: usize, e: usize, f: f64| {
            let t = fm.tris[ti];
            let (a, b, c) = (t[e], t[(e + 1) % 3], t[(e + 2) % 3]);
            let ab = sub3(b, a);
            let along = scale3(ab, f);
            let p = [a[0] + along[0], a[1] + along[1], a[2] + along[2]];
            // Into the triangle, square to its edge.
            let ac = sub3(c, a);
            let l2 = dot3(ab, ab).max(1e-300);
            let w = sub3(ac, scale3(ab, dot3(ac, ab) / l2));
            let h = norm3(w);
            let into = if h > 2.0 * inset { scale3(w, inset / h) } else { scale3(sub3(c, p), 0.5) };
            out.0.push([p[0] + into[0], p[1] + into[1], p[2] + into[2]]);
            out.1.push(fm.normals[ti]);
            out.2.push(fm.solid_idx);
            out.3.push(fm.face_idx);
        };
        // Half a spacing into the face's boundary, then a spacing apart along it.
        let mut spots: Vec<(usize, usize, f64)> = Vec::new();
        let mut next = 0.5 * spacing;
        let mut run = 0.0;
        let mut longest = (0usize, 0usize, 0.0f64);
        for &(ti, e) in &edges {
            let l = norm3(sub3(fm.tris[ti][(e + 1) % 3], fm.tris[ti][e]));
            if l > longest.2 {
                longest = (ti, e, l);
            }
            while next <= run + l {
                spots.push((ti, e, ((next - run) / l).clamp(0.0, 1.0)));
                next += spacing;
            }
            run += l;
        }
        if spots.is_empty() {
            spots.push((longest.0, longest.1, 0.5));
        }
        for (ti, e, f) in spots {
            push(ti, e, f);
        }
    }
    (out, spacing)
}

/// A box (`lo`, `hi`).
pub(super) type Bx = ([f64; 3], [f64; 3]);

/// The convex polygon of triangle `t` inside box `b` (Sutherland-Hodgman on its six planes).
fn clip_to_box(t: [[f64; 3]; 3], b: &Bx) -> Vec<[f64; 3]> {
    let mut poly: Vec<[f64; 3]> = t.to_vec();
    for k in 0..3 {
        for (bound, keep_below) in [(b.1[k], true), (b.0[k], false)] {
            if poly.is_empty() {
                return poly;
            }
            let inside = |p: &[f64; 3]| if keep_below { p[k] <= bound } else { p[k] >= bound };
            let mut next = Vec::with_capacity(poly.len() + 2);
            for i in 0..poly.len() {
                let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
                let (pin, qin) = (inside(&p), inside(&q));
                if pin {
                    next.push(p);
                }
                if pin != qin {
                    let f = (bound - p[k]) / (q[k] - p[k]);
                    let mut x = [p[0] + f * (q[0] - p[0]), p[1] + f * (q[1] - p[1]), p[2] + f * (q[2] - p[2])];
                    x[k] = bound;
                    next.push(x);
                }
            }
            poly = next;
        }
    }
    poly
}

fn polygon_area(poly: &[[f64; 3]]) -> f64 {
    let mut acc = [0.0; 3];
    for i in 1..poly.len().saturating_sub(1) {
        let c = cross3(sub3(poly[i], poly[0]), sub3(poly[i + 1], poly[0]));
        acc = [acc[0] + c[0], acc[1] + c[1], acc[2] + c[2]];
    }
    0.5 * norm3(acc)
}

/// The span of `v` the convex polygon `uv` covers on the line `u = x`, or `None` where the line
/// misses it.
fn column_span(uv: &[[f64; 2]], x: f64) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for i in 0..uv.len() {
        let (a, b) = (uv[i], uv[(i + 1) % uv.len()]);
        if (a[0] - x) * (b[0] - x) > 0.0 {
            continue;
        }
        let ends = if a[0] == b[0] { [a[1], b[1]] } else { [a[1] + (x - a[0]) / (b[0] - a[0]) * (b[1] - a[1]); 2] };
        (lo, hi) = (lo.min(ends[0].min(ends[1])), hi.max(ends[0].max(ends[1])));
    }
    (lo <= hi).then_some((lo, hi))
}

/// The most samples `sample_step_faces_in` keeps for a budget, and the most lattice lines and
/// points it reads to find them: a million (eight times the budget where that is more), and
/// eight times as many. The lattice takes about the budget; a sample in every fragment takes as
/// many as there are (a real part's curved faces, tessellated to the readback chord, are tens
/// of thousands, each read: Build C's largest took over 60 000). Past the cap the rest is left
/// unread and said to be (`FacesRead::whole`).
fn sample_caps(budget: usize) -> (usize, usize) {
    let samples = (8 * budget).max(1_000_000);
    (samples, 8 * samples)
}

/// What `sample_step_faces_in` read.
pub(super) struct FacesRead {
    pub(super) samples: FaceSamples,
    /// For each sample, the middle of the piece of its face it was read in: the way into the
    /// face from a sample on its edge.
    pub(super) centres: Vec<[f64; 3]>,
    /// How far apart they are (mm).
    pub(super) spacing: f64,
    /// Where all the faces read are planes, and all of them were read, how near a sample every
    /// point of them is (mm).
    pub(super) reach: Option<f64>,
    /// Every piece of every face in the boxes was read: the caps of `sample_caps` were not met.
    pub(super) whole: bool,
}

/// The STEP's faces (`faces`) within `boxes`, sampled on a square lattice in each plane face's
/// plane and on a grid along each of a curved face's triangles: about `budget` points in all, no
/// closer than `min_spacing`, and at least one in every piece of a triangle a box holds. Also the
/// spacing, and where all the faces read are planes the reach (mm): every disc of them the reach
/// across holds a sample, so a hole Ink has through one of them and the STEP lacks is sampled
/// more than the tolerance inside its mouth once it is `2 * (tol + reach)` across.
///
/// The lattice is read line by line inside each piece, never over its bounding rectangle (a
/// long thin diagonal sliver's is a million times its area), and the samples kept and the lines
/// read are capped (`sample_caps`): past either the rest is left unread and `whole` is false.
pub(super) fn sample_step_faces_in(faces: &[crate::step_io::FaceMesh], boxes: &[Bx], budget: usize, min_spacing: f64) -> FacesRead {
    sample_faces_capped(faces, boxes, budget, min_spacing, sample_caps(budget))
}

/// `sample_step_faces_in` keeping at most `max_samples`, reading at most `max_work` lattice
/// lines and points.
fn sample_faces_capped(faces: &[crate::step_io::FaceMesh], boxes: &[Bx], budget: usize, min_spacing: f64, (max_samples, max_work): (usize, usize)) -> FacesRead {
    let mut pieces: Vec<(usize, usize, Vec<[f64; 3]>)> = Vec::new();
    let mut area = 0.0;
    for (fmi, fm) in faces.iter().enumerate() {
        for (ti, &t) in fm.tris.iter().enumerate() {
            let (lo, hi) =
                t.iter().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(lo, hi), p| (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k]))));
            for b in boxes {
                if (0..3).any(|k| hi[k] < b.0[k] || lo[k] > b.1[k]) {
                    continue;
                }
                let poly = clip_to_box(t, b);
                if poly.len() >= 3 {
                    area += polygon_area(&poly);
                    pieces.push((fmi, ti, poly));
                }
            }
        }
    }
    let mut out: FaceSamples = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    if pieces.is_empty() {
        return FacesRead { samples: out, centres: Vec::new(), spacing: 0.0, reach: None, whole: true };
    }
    let spacing = (area / budget.max(1) as f64).sqrt().max(min_spacing);
    // Each plane face's normal, found once: a face of many fragments is not read again for each.
    let plane_normals: Vec<Option<[f64; 3]>> = faces.iter().map(|fm| if fm.stype == "plane" { plane_normal(fm) } else { None }).collect();
    let mut centres = Vec::new();
    let mut work = 0usize;
    let mut whole = true;
    let mut plane_only = true;
    for (fmi, ti, poly) in pieces {
        if out.0.len() >= max_samples || work >= max_work {
            whole = false;
            break;
        }
        let fm = &faces[fmi];
        let t = fm.tris[ti];
        // One lattice a plane: every triangle of a plane face (one plane) reads the same points,
        // so any disc of the face `spacing / sqrt 2` across holds one. A curved face's triangle
        // reads a grid of its own, no coarser than `spacing`, along its longest edge (a long
        // cylinder's sliver gets a row of them, not one).
        let plane = fm.stype == "plane";
        let n = plane_normals[fmi].unwrap_or_else(|| cross3(sub3(t[1], t[0]), sub3(t[2], t[0])));
        if !(norm3(n) > 0.0) {
            continue;
        }
        plane_only &= plane;
        let n = scale3(n, 1.0 / norm3(n));
        let u = if plane {
            let a = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            let w = cross3(a, n);
            scale3(w, 1.0 / norm3(w))
        } else {
            let e = (0..poly.len()).map(|i| sub3(poly[(i + 1) % poly.len()], poly[i])).max_by(|a, b| norm3(*a).total_cmp(&norm3(*b))).unwrap_or([1.0, 0.0, 0.0]);
            let w = sub3(e, scale3(n, dot3(e, n)));
            if !(norm3(w) > 0.0) {
                continue;
            }
            scale3(w, 1.0 / norm3(w))
        };
        let v = cross3(n, u);
        let origin = scale3(n, dot3(t[0], n));
        let uv: Vec<[f64; 2]> = poly.iter().map(|p| [dot3(*p, u), dot3(*p, v)]).collect();
        let (lo, hi) = uv.iter().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(lo, hi), p| ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])]));
        let turn: f64 = (0..uv.len()).map(|i| uv[i][0] * uv[(i + 1) % uv.len()][1] - uv[(i + 1) % uv.len()][0] * uv[i][1]).sum::<f64>().signum();
        // Inside where every edge has it on the side the polygon turns to.
        let inside = |q: [f64; 2]| {
            (0..uv.len()).all(|i| {
                let (a, b) = (uv[i], uv[(i + 1) % uv.len()]);
                turn * ((b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0])) >= -1e-12
            })
        };
        let at = |q: [f64; 2]| [origin[0] + q[0] * u[0] + q[1] * v[0], origin[1] + q[0] * u[1] + q[1] * v[1], origin[2] + q[0] * u[2] + q[1] * v[2]];
        let start = out.0.len();
        // The lattice's lines of constant `u` across the piece (`columns`) and the `nv` points
        // along each (`v_at`, `dv` apart). A point of a line may be inside only within the
        // polygon's span on that line and a step either side (`inside` settles each), or
        // anywhere on a line that only grazes a corner.
        type Lines = (Box<dyn Fn(i64) -> f64>, f64, i64, Box<dyn Iterator<Item = f64>>);
        let (v_at, dv, nv, columns): Lines = if plane {
            let (k0, k1) = ((lo[0] / spacing).ceil() as i64, (hi[0] / spacing).floor() as i64);
            let (l0, l1) = ((lo[1] / spacing).ceil() as i64, (hi[1] / spacing).floor() as i64);
            (Box::new(move |j| (l0 + j) as f64 * spacing), spacing, l1 - l0 + 1, Box::new((k0..=k1).map(move |k| k as f64 * spacing)))
        } else {
            // Cell centres, cells no wider than `spacing` either way.
            let cells = |a: f64, b: f64| ((b - a) / spacing).ceil().max(1.0) as i64;
            let (nu, nv) = (cells(lo[0], hi[0]), cells(lo[1], hi[1]));
            let (du, dv) = ((hi[0] - lo[0]) / nu as f64, (hi[1] - lo[1]) / nv as f64);
            (Box::new(move |j| lo[1] + (j as f64 + 0.5) * dv), dv, nv, Box::new((0..nu).map(move |i| lo[0] + (i as f64 + 0.5) * du)))
        };
        let v0 = v_at(0);
        'lines: for x in columns {
            let (from, to) = match column_span(&uv, x) {
                Some((a, b)) if dv > 0.0 => ((((a - v0) / dv).floor() as i64 - 1).max(0), (((b - v0) / dv).ceil() as i64 + 1).min(nv - 1)),
                _ => (0, nv - 1),
            };
            work += 1;
            for j in from..=to {
                work += 1;
                if out.0.len() >= max_samples || work >= max_work {
                    whole = false;
                    break 'lines;
                }
                let q = [x, v_at(j)];
                if inside(q) {
                    out.0.push(at(q));
                }
            }
        }
        let c = uv.iter().fold([0.0; 2], |c, p| [c[0] + p[0], c[1] + p[1]]);
        let centre = at([c[0] / uv.len() as f64, c[1] / uv.len() as f64]);
        if out.0.len() == start && whole {
            out.0.push(centre);
        }
        let added = out.0.len() - start;
        centres.extend(std::iter::repeat_n(centre, added));
        out.1.extend(std::iter::repeat_n(fm.normals[ti], added));
        out.2.extend(std::iter::repeat_n(fm.solid_idx, added));
        out.3.extend(std::iter::repeat_n(fm.face_idx, added));
        if !whole {
            break;
        }
    }
    // How near every point of the faces read (away from their edges) a sample is: bounded where
    // all are planes, and all were read.
    let reach = (plane_only && whole).then_some(spacing * std::f64::consts::FRAC_1_SQRT_2);
    FacesRead { samples: out, centres, spacing, reach, whole }
}

/// A plane face's normal (unnormalised), from its largest triangle.
fn plane_normal(fm: &crate::step_io::FaceMesh) -> Option<[f64; 3]> {
    fm.tris.iter().map(|t| cross3(sub3(t[1], t[0]), sub3(t[2], t[0]))).max_by(|a, b| norm3(*a).total_cmp(&norm3(*b))).filter(|n| norm3(*n) > 0.0)
}

/// Area sampling can miss an entire small shell. STL repeats vertex coordinates
/// instead of storing indices. Join triangles at identical vertices (no distance
/// tolerance), then probe a vertex of each shell along Ink's field gradient.
pub(super) fn shell_probes(tris: &[[[f64; 3]; 3]]) -> Vec<[f64; 3]> {
    use ink_kernel::mesh::find;
    use std::collections::HashMap;

    let mut first = HashMap::new();
    let mut parent: Vec<u32> = (0..tris.len() as u32).collect();
    for (i, tri) in tris.iter().enumerate() {
        for point in tri {
            let key = point.map(|v| if v == 0.0 { 0 } else { v.to_bits() });
            let j = *first.entry(key).or_insert(i as u32);
            let root = find(&mut parent, j);
            parent[root as usize] = i as u32;
        }
    }
    parent.iter().enumerate().filter_map(|(i, &p)| (i == p as usize).then_some(tris[i][0])).collect()
}

/// Area-weighted random points on `tris`, each with its triangle's unit normal.
pub(super) fn sample_triangles(tris: &[[[f64; 3]; 3]], count: usize, rng: &mut Rng) -> (Vec<[f64; 3]>, Vec<[f64; 3]>) {
    if tris.is_empty() || count == 0 {
        return (vec![], vec![]);
    }
    let (cdf, acc) = tri_area_cdf(tris);
    if acc <= 1e-18 {
        return (vec![], vec![]);
    }
    let mut out = Vec::with_capacity(count);
    let mut nrms = Vec::with_capacity(count);
    for _ in 0..count {
        let pick = rng.next_f64() * acc;
        let ti = cdf.partition_point(|&v| v < pick).min(tris.len() - 1);
        let tri = tris[ti];
        out.push(sample_tri_barycentric(tri, rng));
        let n = cross3(sub3(tri[1], tri[0]), sub3(tri[2], tri[0]));
        let l = norm3(n);
        nrms.push(if l > 1e-300 { [n[0] / l, n[1] / l, n[2] / l] } else { [0.0; 3] });
    }
    (out, nrms)
}

pub(super) fn dist_stats(dists: &[f64], pts: &[[f64; 3]]) -> (f64, f64, f64, [f64; 3]) {
    if dists.is_empty() {
        return (0.0, 0.0, 0.0, [0.0; 3]);
    }
    let mut max_v = -1.0f64;
    let mut worst_i = 0usize;
    let mut sq_sum = 0.0f64;
    for (i, &d) in dists.iter().enumerate() {
        sq_sum += d * d;
        if d > max_v {
            max_v = d;
            worst_i = i;
        }
    }
    let mut sorted = dists.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let p99_idx = ((sorted.len() as f64) * 0.99).floor() as usize;
    let p99 = sorted[p99_idx.min(sorted.len() - 1)];
    let rms = (sq_sum / (dists.len() as f64)).sqrt();
    (max_v.max(0.0), p99, rms, pts[worst_i])
}

/// Points on the six faces of the box `lo..hi` grown by `off`, `n` x `n` per face.
pub(super) fn bbox_face_points(lo: [f64; 3], hi: [f64; 3], off: f64, n: usize) -> Vec<[f64; 3]> {
    let (lo, hi) = (lo.map(|v| v - off), hi.map(|v| v + off));
    let mut out = Vec::with_capacity(6 * n * n);
    for k in 0..3 {
        let (u, v) = ((k + 1) % 3, (k + 2) % 3);
        for at in [lo[k], hi[k]] {
            for i in 0..n {
                for j in 0..n {
                    let mut p = [0.0; 3];
                    p[k] = at;
                    p[u] = lo[u] + (hi[u] - lo[u]) * i as f64 / (n - 1) as f64;
                    p[v] = lo[v] + (hi[v] - lo[v]) * j as f64 / (n - 1) as f64;
                    out.push(p);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    fn plane(tris: Vec<[[f64; 3]; 3]>) -> crate::step_io::FaceMesh {
        let normals = vec![[0.0, 0.0, 1.0]; tris.len()];
        crate::step_io::FaceMesh { solid_idx: 0, face_idx: 0, stype: "plane".into(), area_mm2: 0.0, tris, normals }
    }

    /// A sliver `long` by `wide` from the origin, half a radian off the x axis, in the plane z = 0.
    fn sliver(long: f64, wide: f64) -> crate::step_io::FaceMesh {
        let (sn, cs) = 0.5f64.sin_cos();
        let at = |a: f64, b: f64| [a * cs - b * sn, a * sn + b * cs, 0.0];
        plane(vec![[at(0.0, 0.0), at(long, 0.0), at(long, wide)], [at(0.0, 0.0), at(long, wide), at(0.0, wide)]])
    }

    /// A metre of diagonal sliver 10 um wide is 10 mm² of face in a third of a
    /// square metre of bounding rectangle, and that rectangle's whole lattice (10^8 points at
    /// the 0.07 mm a budget of 2000 spaces them, 1.6 GB) was made and then filtered. Its lines
    /// are read only where they cross it: the same points, about the budget of them.
    #[test]
    fn a_diagonal_sliver_is_sampled_along_itself_within_the_budget() {
        let all: Bx = ([-1.0e7; 3], [1.0e7; 3]);
        let read = sample_step_faces_in(&[sliver(1000.0, 0.01)], &[all], 2000, 0.05);
        let n = read.samples.0.len();
        assert!(read.whole && read.reach.is_some() && (1000..=3000).contains(&n), "{n} samples, whole {}", read.whole);
        assert_eq!((read.samples.1.len(), read.samples.2.len(), read.samples.3.len(), read.centres.len()), (n, n, n, n));
        // Each is on the sliver, and on the plane's one lattice.
        let (sn, cs) = 0.5f64.sin_cos();
        let s = read.spacing;
        for p in &read.samples.0 {
            let (a, b) = (p[0] * cs + p[1] * sn, p[1] * cs - p[0] * sn);
            assert!((-1e-9..=1000.0 + 1e-9).contains(&a) && (-1e-9..=0.01 + 1e-9).contains(&b) && p[2] == 0.0, "{p:?}");
            assert!(p[..2].iter().all(|v| ((v / s).round() * s - v).abs() < 1e-9), "{p:?} is off the lattice of {s}");
        }
        // Ten metres of it a micron wide (10^10 points in its rectangle) is read whole too, in
        // moments; held to fewer lattice lines than cross it, it is read in part and says so.
        let started = std::time::Instant::now();
        let long = [sliver(1.0e4, 1e-3)];
        let read = sample_step_faces_in(&long, &[all], 2000, 0.05);
        assert!(read.whole && (1000..=3000).contains(&read.samples.0.len()), "{} samples, whole {}", read.samples.0.len(), read.whole);
        let part = sample_faces_capped(&long, &[all], 2000, 0.05, (16_000, 64_000));
        assert!(!part.whole && part.reach.is_none() && part.samples.0.len() <= 16_000, "{} samples", part.samples.0.len());
        assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
    }

    /// Previously each fragment got its own sample with no upper bound. The
    /// samples kept are capped, and a face read in part says so and claims no reach.
    #[test]
    fn many_tiny_fragments_are_capped_and_said_to_be_read_in_part() {
        let speck = |k: usize| {
            let (x, y) = ((k % 200) as f64, (k / 200) as f64);
            [[x, y, 0.0], [x + 1e-3, y, 0.0], [x, y + 1e-3, 0.0]]
        };
        let all: Bx = ([-1.0; 3], [300.0, 300.0, 1.0]);
        let specks = [plane((0..40_000).map(speck).collect())];
        let many = sample_faces_capped(&specks, &[all], 100, 0.05, (4096, 32_768));
        assert_eq!((many.samples.0.len(), many.whole, many.reach), (4096, false, None));
        // Under the cap, one in every fragment as before.
        let all_read = sample_step_faces_in(&specks, &[all], 100, 0.05);
        assert_eq!((all_read.samples.0.len(), all_read.whole), (40_000, true));
        assert!(all_read.reach.is_some() && sample_caps(100).0 == 1_000_000 && sample_caps(1_000_000).0 == 8_000_000);
    }
}
