//! One view drawn: triangles rasterised with studio shading, coincident surfaces resolved by fields, sections
//! hatched, then occlusion, outlines and translucent layers, downsampled from SSAA.

use super::marks::{mark, outline, ssao};
use super::{Camera, EMPTY, FILL, LEFT_OUT, Material, OVERHANG, Object, Options, ROUNDING, Solid, Surface, View, box_corners, corner_normals, extent, screen};
use ink_core::V3;
use ink_core::v3::{add, dot, norm, normal, scale as times, unit};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

struct Studio {
    key: V3,
    fill: V3,
    half: V3,
    upv: V3,
    eye: V3,
}

impl Studio {
    fn new(eye: V3, right: V3, upv: V3) -> Self {
        let dir = |e: f64, u: f64, r: f64| unit(add(add(times(eye, e), times(upv, u)), times(right, r)));
        let key = dir(0.56, 0.62, -0.55);
        let fill = dir(0.35, -0.65, 0.67);
        let half = unit(add(key, eye));
        Self { key, fill, half, upv, eye }
    }

    /// Floor lift keeps very dark albedos (black PETG, anodized parts) readable.
    fn shade(&self, n: V3, [r, g, b, metallic, roughness]: Material) -> [f32; 3] {
        let col = [r, g, b];
        let peak = (col[0].max(col[1]).max(col[2]) as f64).clamp(0.0, 1.0);
        let lift = 0.22 * (1.0 - (peak / 0.46).min(1.0)).powi(2);
        let ndotl = dot(n, self.key).max(0.0);
        let ndotf = dot(n, self.fill).max(0.0);
        let ndotv = dot(n, self.eye).clamp(0.0, 1.0);
        let hemi = 0.5 + 0.5 * dot(n, self.upv);
        // Broaden the studio highlight with roughness. Keep the original lobe for the default finish.
        let nh = dot(n, self.half).max(0.0);
        let spec = if ndotl <= 0.0 {
            0.0
        } else if roughness == 0.4 {
            0.18 * nh.powi(40)
        } else {
            let width = (roughness as f64).max(0.08) / 0.4;
            0.18 * nh.powf(40.0 / width.powi(2)) / width
        };
        let metal = metallic as f64;
        let rim = 0.16 * (1.0 - ndotv).powi(3);
        const KEY: [f64; 3] = [0.68, 0.67, 0.65];
        const FILL: [f64; 3] = [0.22, 0.24, 0.28];
        const SKY: [f64; 3] = [0.28, 0.29, 0.30];
        const GND: [f64; 3] = [0.16, 0.18, 0.22];
        const RIM: [f64; 3] = [0.95, 0.98, 1.04];
        std::array::from_fn(|c| {
            let a = (col[c] as f64).clamp(0.0, 1.0) + lift;
            let diff = ndotl * KEY[c] + ndotf * FILL[c] + GND[c] + hemi * (SKY[c] - GND[c]);
            // Metals tint the reflected light and return less diffuse light.
            let highlight = spec * (1.0 + metal * (4.0 * a - 1.0));
            ((a * diff * (1.0 - 0.25 * metal) + highlight + rim * RIM[c]).clamp(0.0, 1.0) * 255.0) as f32
        })
    }
}

/// A triangle as its fragments are shaded: where they are, the normals they blend, which way it faces the
/// camera, and its colour.
#[derive(Clone, Copy)]
struct Lit {
    v: [V3; 3],
    outward_corner: [V3; 3],
    outward_face: V3,
    flip: f64,
    face: V3,
    sectioned: bool,
    material: Material,
}

impl Lit {
    /// The normal toward the camera and the colour at weights `w`; downward faces above the bed vivid where
    /// `overhang` is `(cos_angle, bed_z)`.
    fn shade(&self, studio: &Studio, overhang: Option<(f64, f64)>, eye: V3, [w0, w1, w2]: [f64; 3]) -> (V3, [f32; 3]) {
        let (oc, v) = (self.outward_corner, self.v);
        let outward = unit(add(add(times(oc[0], w0), times(oc[1], w1)), times(oc[2], w2)));
        let outward = if outward == [0.0; 3] { self.outward_face } else { outward };
        let shaded = times(outward, self.flip);
        let mut color = studio.shade(shaded, self.material);
        if let Some((cos_angle, bed_z)) = overhang
            && !self.sectioned
            && -outward[2] > cos_angle
        {
            let at_z = w0 * v[0][2] + w1 * v[1][2] + w2 * v[2][2];
            if at_z > bed_z {
                let lit = (0.72 + 0.28 * dot(shaded, eye).abs()) as f32;
                for c in 0..3 {
                    color[c] = color[c] * 0.2 + OVERHANG[c] * lit * 0.8;
                }
            }
        }
        (shaded, color)
    }
}

#[derive(Clone, Copy)]
struct TriScreen {
    tri: u32,
    bx0: u16,
    bx1: u16,
    by0: u16,
    by1: u16,
    owns: u8,
    area: f64,
}

struct PreparedObj<'a> {
    v_proj: Vec<[f64; 3]>,
    earlier: Vec<Solid<'a>>,
    reach: f64,
    fallback_corners: Option<Vec<[V3; 3]>>,
    tris: Vec<TriScreen>,
    bins: Vec<Vec<u32>>,
}

struct Fragment {
    pixel: usize,
    depth: f64,
    color: [f32; 3],
    transmission: f32,
}

#[derive(Clone, Copy)]
struct Hit {
    pixel: usize,
    depth: f64,
    tri: u32,
    transmission: f32,
    w: [f64; 3],
}

#[inline(always)]
fn edge_owns(mut a: [f64; 3], mut b: [f64; 3], area: f64) -> bool {
    if area < 0.0 {
        std::mem::swap(&mut a, &mut b);
    }
    b[1] < a[1] || b[1] == a[1] && b[0] > a[0]
}

pub(super) fn draw_with_ssaa(objects: &[Object], cam: &Camera, panel: usize, origin: [usize; 2], opts: Options, ssaa: usize) -> (Vec<u8>, View) {
    let eye = cam.eye;
    let hi = panel * ssaa;
    let (right, upv) = screen(eye, cam.up);
    let (x0, x1, y0, y1) = extent(objects.iter().flat_map(|o| &o.mesh.verts), right, upv);
    let scale_hi = hi as f64 * FILL / (x1 - x0).max(y1 - y0).max(1e-9);
    let scale = scale_hi / ssaa as f64;
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let half_hi = hi as f64 / 2.0;
    let studio = Studio::new(eye, right, upv);
    let rounding = ROUNDING * objects.iter().flat_map(|o| &o.mesh.verts).fold(0.0, |m: f64, v| m.max(v[0].abs()).max(v[1].abs()).max(v[2].abs()));
    let on_plane = 0.01 / scale;

    const STRIP: usize = 64;
    let n_strips = hi.div_ceil(STRIP);
    let hi_f = hi as f64;
    let hi_last = hi - 1;
    let parallel = hi >= 256;

    // Pre-project vertices, filter overlapping earlier solids by AABB, and bin triangles into horizontal strips.
    let prep_obj = |(o, ob): (usize, &Object)| -> PreparedObj {
        let m = ob.mesh;
        let reach = ob.solid.map_or(0.0, |s| s.reach);
        let (ob_lo, ob_hi) =
            m.verts.iter().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(lo, hi), p| (std::array::from_fn(|a| lo[a].min(p[a])), std::array::from_fn(|a| hi[a].max(p[a]))));
        let earlier: Vec<Solid> = objects[..o].iter().filter_map(|e| e.solid).filter(|s| (0..3).all(|a| ob_hi[a] >= s.lo[a] - reach && ob_lo[a] <= s.hi[a] + reach)).collect();
        let proj = |p: &V3| [half_hi + (dot(*p, right) - cx) * scale_hi, half_hi - (dot(*p, upv) - cy) * scale_hi, dot(*p, eye)];
        let v_proj: Vec<[f64; 3]> = if parallel && m.verts.len() >= 4096 { m.verts.par_iter().map(proj).collect() } else { m.verts.iter().map(proj).collect() };
        let fallback_corners = (ob.normals.len() != 3 * m.tris.len()).then(|| corner_normals(m));
        let make_tri = |(f, t): (usize, &[u32; 3])| -> Option<TriScreen> {
            let px = t.map(|i| v_proj[i as usize]);
            let area = (px[1][0] - px[0][0]) * (px[2][1] - px[0][1]) - (px[2][0] - px[0][0]) * (px[1][1] - px[0][1]);
            if area.abs() < 1e-12 {
                return None;
            }
            let min_x = px[0][0].min(px[1][0]).min(px[2][0]);
            let max_x = px[0][0].max(px[1][0]).max(px[2][0]);
            let min_y = px[0][1].min(px[1][1]).min(px[2][1]);
            let max_y = px[0][1].max(px[1][1]).max(px[2][1]);
            if max_x < 0.0 || min_x >= hi_f || max_y < 0.0 || min_y >= hi_f {
                return None;
            }
            let bx0 = min_x.floor().max(0.0) as usize;
            let bx1 = (max_x.ceil() as usize).min(hi_last);
            let by0 = min_y.floor().max(0.0) as usize;
            let by1 = (max_y.ceil() as usize).min(hi_last);
            if bx0 > bx1 || by0 > by1 {
                return None;
            }
            let owns = (u8::from(edge_owns(px[1], px[2], area))) | (u8::from(edge_owns(px[2], px[0], area)) << 1) | (u8::from(edge_owns(px[0], px[1], area)) << 2);
            Some(TriScreen { tri: f as u32, bx0: bx0 as u16, bx1: bx1 as u16, by0: by0 as u16, by1: by1 as u16, owns, area })
        };
        let tris: Vec<TriScreen> =
            if parallel && m.tris.len() >= 8192 { m.tris.par_iter().enumerate().filter_map(make_tri).collect() } else { m.tris.iter().enumerate().filter_map(make_tri).collect() };
        let mut bins = vec![Vec::new(); n_strips];
        for (ti, ts) in tris.iter().enumerate() {
            let s0 = ts.by0 as usize / STRIP;
            let s1 = ts.by1 as usize / STRIP;
            for bin in &mut bins[s0..=s1] {
                bin.push(ti as u32);
            }
        }
        PreparedObj { v_proj, earlier, reach, fallback_corners, tris, bins }
    };
    let prepared: Vec<PreparedObj> =
        if parallel && objects.len() > 1 { objects.par_iter().enumerate().map(prep_obj).collect() } else { objects.iter().enumerate().map(prep_obj).collect() };

    let mut img_hi = vec![245u8; hi * hi * 3];
    let mut zbuf = vec![f64::NEG_INFINITY; hi * hi];
    let mut nbuf = vec![[0.0; 3]; hi * hi];
    let mut fbuf = vec![[0.0; 3]; hi * hi];
    let mut ibuf = vec![EMPTY; hi * hi];

    let pitch = (panel / 64).max(4) * ssaa;
    const BATCH: usize = 65_536;

    // Process horizontal strips in parallel: each strip owns its disjoint G-buffer slice and
    // a small L2-resident `obj_top` and `cut_s` buffer.
    let render_strip = |s: usize, img_s: &mut [u8], zbuf_s: &mut [f64], nbuf_s: &mut [V3], fbuf_s: &mut [V3], ibuf_s: &mut [u32]| -> Vec<Fragment> {
        let y_start = s * STRIP;
        let rows = (y_start + STRIP).min(hi) - y_start;
        let y_end = y_start + rows;
        let strip_len = rows * hi;
        let mut cut_s = vec![false; strip_len];
        let mut obj_top = vec![EMPTY; strip_len];
        let mut fragments_s = Vec::new();
        let mut front: Vec<Hit> = Vec::new();
        let mut behind: Vec<Hit> = Vec::new();
        let mut translucent: Vec<Hit> = Vec::new();

        for (o, (ob, prep)) in objects.iter().zip(&prepared).enumerate() {
            let bin = &prep.bins[s];
            if bin.is_empty() {
                continue;
            }
            let (m, colors, transmission) = (ob.mesh, ob.colors, ob.transmission);
            let earlier = &prep.earlier;
            let reach = prep.reach;
            let within = |p: &V3, solid: &Solid| (0..3).all(|a| p[a] >= solid.lo[a] - reach && p[a] <= solid.hi[a] + reach);
            let tri_at = |tri: u32, [w0, w1, w2]: [f64; 3]| -> V3 {
                let v = m.tris[tri as usize].map(|i| m.verts[i as usize]);
                std::array::from_fn(|a| w0 * v[0][a] + w1 * v[1][a] + w2 * v[2][a])
            };
            let tri_lit = |tri: u32| -> Lit {
                let f = tri as usize;
                let t = &m.tris[f];
                let v = t.map(|i| m.verts[i as usize]);
                let at = ob.paint.get(f).unwrap_or(t);
                let n = normal(v);
                let outward_face = times(n, 1.0 / norm(n));
                let raw_corners = match &prep.fallback_corners {
                    Some(cs) => cs[f],
                    None => {
                        let base = 3 * f;
                        [ob.normals[base].map(|x| x as f64), ob.normals[base + 1].map(|x| x as f64), ob.normals[base + 2].map(|x| x as f64)]
                    }
                };
                // Corner normals on the face's side: shading flips toward the camera; overhang uses the unflipped outward normal.
                let outward_corner = raw_corners.map(|c| {
                    if c == [0.0; 3] {
                        outward_face
                    } else if dot(c, outward_face) < 0.0 {
                        times(c, -1.0)
                    } else {
                        c
                    }
                });
                let flip = if dot(n, eye) < 0.0 { -1.0 } else { 1.0 };
                let u = times(outward_face, flip);
                let sectioned = opts.section.is_some_and(|(a, at)| u[a].abs() > 0.999 && v.iter().all(|p| (p[a] - at).abs() <= on_plane));
                let material = match ob.surface {
                    Surface::Corners => {
                        let [r, g, b] = std::array::from_fn(|k| (colors[at[0] as usize][k] + colors[at[1] as usize][k] + colors[at[2] as usize][k]) / 3.0);
                        [r, g, b, 0.0, 0.4]
                    }
                    Surface::Uniform(value) => value,
                    Surface::Field { .. } => [0.0; 5], // filled per hit
                };
                Lit { v, outward_corner, outward_face, flip, face: u, sectioned, material }
            };
            let mut cached_lit: Option<(u32, Lit)> = None;
            let mut shade = |hits: &[Hit], zbuf_s: &mut [f64]| {
                for batch in hits.chunks(BATCH) {
                    if let Surface::Field { inward, sample } = ob.surface {
                        let mut live_idx: Vec<usize> = Vec::with_capacity(batch.len());
                        let mut points: Vec<V3> = Vec::with_capacity(batch.len());
                        let mut norm_cache: Option<(u32, V3)> = None;
                        for (i, f) in batch.iter().enumerate() {
                            if f.depth <= zbuf_s[f.pixel] {
                                continue;
                            }
                            let p = tri_at(f.tri, f.w);
                            let fnrm = match norm_cache {
                                Some((id, n)) if id == f.tri => n,
                                _ => {
                                    let v = m.tris[f.tri as usize].map(|vi| m.verts[vi as usize]);
                                    let n = unit(normal(v));
                                    norm_cache = Some((f.tri, n));
                                    n
                                }
                            };
                            live_idx.push(i);
                            points.push(add(p, times(fnrm, -inward)));
                        }
                        if points.is_empty() {
                            continue;
                        }
                        let values = sample(&points);
                        for (i, mat) in live_idx.into_iter().zip(values) {
                            let f = &batch[i];
                            let k = f.pixel;
                            if f.depth <= zbuf_s[k] {
                                continue;
                            }
                            let mut lit = match cached_lit {
                                Some((id, lit)) if id == f.tri => lit,
                                _ => {
                                    let lit = tri_lit(f.tri);
                                    cached_lit = Some((f.tri, lit));
                                    lit
                                }
                            };
                            lit.material = mat;
                            let (shaded, color) = lit.shade(&studio, opts.overhang_cos, eye, f.w);
                            if f.transmission > 0.0 {
                                fragments_s.push(Fragment { pixel: k, depth: f.depth, color, transmission: f.transmission });
                            } else {
                                zbuf_s[k] = f.depth;
                                (nbuf_s[k], fbuf_s[k], ibuf_s[k], cut_s[k]) = (shaded, lit.face, o as u32, lit.sectioned);
                                for c in 0..3 {
                                    img_s[k * 3 + c] = color[c] as u8;
                                }
                            }
                        }
                    } else {
                        for f in batch {
                            let k = f.pixel;
                            if f.depth <= zbuf_s[k] {
                                continue;
                            }
                            let lit = match cached_lit {
                                Some((id, lit)) if id == f.tri => lit,
                                _ => {
                                    let lit = tri_lit(f.tri);
                                    cached_lit = Some((f.tri, lit));
                                    lit
                                }
                            };
                            let (shaded, color) = lit.shade(&studio, opts.overhang_cos, eye, f.w);
                            if f.transmission > 0.0 {
                                fragments_s.push(Fragment { pixel: k, depth: f.depth, color, transmission: f.transmission });
                            } else {
                                zbuf_s[k] = f.depth;
                                (nbuf_s[k], fbuf_s[k], ibuf_s[k], cut_s[k]) = (shaded, lit.face, o as u32, lit.sectioned);
                                for c in 0..3 {
                                    img_s[k * 3 + c] = color[c] as u8;
                                }
                            }
                        }
                    }
                }
            };

            front.clear();
            behind.clear();
            translucent.clear();
            let has_tr = !transmission.is_empty();
            let has_earlier = !earlier.is_empty();

            for &ti in bin {
                let ts = prep.tris[ti as usize];
                let f = ts.tri as usize;
                let t = &m.tris[f];
                let p0 = prep.v_proj[t[0] as usize];
                let p1 = prep.v_proj[t[1] as usize];
                let p2 = prep.v_proj[t[2] as usize];
                let area = ts.area;
                let owns0 = (ts.owns & 1) != 0;
                let owns1 = (ts.owns & 2) != 0;
                let owns2 = (ts.owns & 4) != 0;
                let tr = if has_tr {
                    let at = ob.paint.get(f).unwrap_or(t);
                    at.map(|i| transmission.get(i as usize).copied().unwrap_or(0.0) as f64)
                } else {
                    [0.0; 3]
                };
                let ry0 = (ts.by0 as usize).max(y_start);
                let ry1 = (ts.by1 as usize).min(y_end - 1);
                let rx0 = ts.bx0 as usize;
                let rx1 = ts.bx1 as usize;
                let pos_area = area > 0.0;

                for yy in ry0..=ry1 {
                    let sy = yy as f64 + 0.5;
                    let row = (yy - y_start) * hi;
                    let (p0y, p1y, p2y) = (p0[1] - sy, p1[1] - sy, p2[1] - sy);
                    for xx in rx0..=rx1 {
                        let sx = xx as f64 + 0.5;
                        let (p0x, p1x, p2x) = (p0[0] - sx, p1[0] - sx, p2[0] - sx);
                        // Sample as common origin: reversing a shared edge negates the exact same two products.
                        let (e0, e1, e2);
                        if pos_area {
                            e0 = p1x * p2y - p1y * p2x;
                            if e0 < 0.0 || (e0 == 0.0 && !owns0) {
                                continue;
                            }
                            e1 = p2x * p0y - p2y * p0x;
                            if e1 < 0.0 || (e1 == 0.0 && !owns1) {
                                continue;
                            }
                            e2 = p0x * p1y - p0y * p1x;
                            if e2 < 0.0 || (e2 == 0.0 && !owns2) {
                                continue;
                            }
                        } else {
                            e0 = p1x * p2y - p1y * p2x;
                            if e0 > 0.0 || (e0 == 0.0 && !owns0) {
                                continue;
                            }
                            e1 = p2x * p0y - p2y * p0x;
                            if e1 > 0.0 || (e1 == 0.0 && !owns1) {
                                continue;
                            }
                            e2 = p0x * p1y - p0y * p1x;
                            if e2 > 0.0 || (e2 == 0.0 && !owns2) {
                                continue;
                            }
                        }
                        let (w0, w1, w2) = (e0 / area, e1 / area, e2 / area);
                        let depth = w0 * p0[2] + w1 * p1[2] + w2 * p2[2];
                        let k = row + xx;
                        if depth <= zbuf_s[k] {
                            continue;
                        }
                        let tr_v = if has_tr { (w0 * tr[0] + w1 * tr[1] + w2 * tr[2]).clamp(0.0, 1.0) } else { 0.0 };
                        let frag = Hit { pixel: k, depth, tri: ts.tri, w: [w0, w1, w2], transmission: tr_v as f32 };
                        if tr_v == 0.0 {
                            let slot = obj_top[k];
                            if slot == EMPTY {
                                obj_top[k] = front.len() as u32;
                                front.push(frag);
                            } else if depth > front[slot as usize].depth {
                                let displaced = std::mem::replace(&mut front[slot as usize], frag);
                                if has_earlier {
                                    behind.push(displaced);
                                }
                            } else if has_earlier {
                                behind.push(frag);
                            }
                        } else if tr_v < 1.0 {
                            translucent.push(frag);
                            if translucent.len() == BATCH {
                                shade(&translucent, zbuf_s);
                                translucent.clear();
                            }
                        }
                    }
                }
            }
            if !translucent.is_empty() {
                shade(&translucent, zbuf_s);
                translucent.clear();
            }
            for f in &front {
                obj_top[f.pixel] = EMPTY;
            }
            if front.is_empty() {
                continue;
            }
            if !has_earlier {
                shade(&front, zbuf_s);
                continue;
            }
            let check_batch = |batch: &[Hit], zbuf_s: &[f64]| -> Vec<bool> {
                let mut hidden = vec![false; batch.len()];
                // Compute world positions only for depth-eligible entries that lie inside some earlier AABB.
                let cand: Vec<(usize, V3)> = batch
                    .iter()
                    .enumerate()
                    .filter_map(|(i, f)| {
                        if f.depth <= zbuf_s[f.pixel] {
                            return None;
                        }
                        let p = tri_at(f.tri, f.w);
                        earlier.iter().any(|solid| within(&p, solid)).then_some((i, p))
                    })
                    .collect();
                if cand.is_empty() {
                    return hidden;
                }
                // Spatial block pre-filter: group candidates into cells and drop any (cell, earlier solid)
                // pair where interval bounds prove `s(q) > (2*reach + rounding) * |grad s(q)|` everywhere
                // within `2*reach` of the cell. Eliminates empty-interior AABB overlap (e.g. parts inside an enclosure).
                let pad = 2.0 * reach;
                let margin = pad + rounding;
                let step = (4.0 * reach).max(2.0);
                let mut cells: FxHashMap<[i64; 3], (V3, V3, Vec<usize>)> = FxHashMap::default();
                for (ci, &(_, p)) in cand.iter().enumerate() {
                    let key = std::array::from_fn(|a| (p[a] / step).floor() as i64);
                    let e = cells.entry(key).or_insert_with(|| (p, p, Vec::new()));
                    for a in 0..3 {
                        e.0[a] = e.0[a].min(p[a]);
                        e.1[a] = e.1[a].max(p[a]);
                    }
                    e.2.push(ci);
                }
                let mut per_solid: Vec<Vec<usize>> = vec![Vec::new(); earlier.len()];
                let mut asked_mask = vec![false; cand.len()];
                for (clo, chi, idxs) in cells.into_values() {
                    let plo = clo.map(|x| x - pad);
                    let phi = chi.map(|x| x + pad);
                    for (si, solid) in earlier.iter().enumerate() {
                        if (0..3).any(|a| chi[a] < solid.lo[a] - reach || clo[a] > solid.hi[a] + reach) {
                            continue;
                        }
                        if solid.clear.is_some_and(|c| c(plo, phi, margin)) {
                            continue;
                        }
                        for &ci in &idxs {
                            if within(&cand[ci].1, solid) {
                                per_solid[si].push(ci);
                                asked_mask[ci] = true;
                            }
                        }
                    }
                }
                let asked: Vec<usize> = (0..cand.len()).filter(|&ci| asked_mask[ci]).collect();
                if asked.is_empty() {
                    return hidden;
                }
                let mut pts: Vec<V3> = asked.iter().map(|&ci| cand[ci].1).collect();
                // Newton steps onto its own surface (one per face meeting at a box corner); the residual is charged to the test.
                // Stop iterating points that have already converged to surface precision.
                let mut left = vec![0.0; pts.len()];
                if let Some(own) = ob.solid {
                    let eps = 1e-13 * reach.max(1.0);
                    let mut active: Vec<usize> = (0..pts.len()).collect();
                    for step in 0..4 {
                        if active.is_empty() {
                            break;
                        }
                        let gs = if active.len() == pts.len() {
                            (own.field)(&pts)
                        } else {
                            let sub: Vec<V3> = active.iter().map(|&j| pts[j]).collect();
                            (own.field)(&sub)
                        };
                        if step == 3 {
                            for (&j, g) in active.iter().zip(gs) {
                                let d = (g[0] / norm([g[1], g[2], g[3]])).abs();
                                left[j] = if d.is_finite() { d } else { 0.0 };
                            }
                        } else {
                            let mut next = Vec::new();
                            for (&j, g) in active.iter().zip(gs) {
                                let gn = norm([g[1], g[2], g[3]]);
                                let d = (g[0] / gn).abs();
                                if d.is_finite() && d <= eps {
                                    left[j] = d;
                                } else {
                                    pts[j] = onto(pts[j], g);
                                    next.push(j);
                                }
                            }
                            active = next;
                        }
                    }
                }
                let mut pos_in_asked = vec![usize::MAX; cand.len()];
                for (j, &ci) in asked.iter().enumerate() {
                    pos_in_asked[ci] = j;
                }
                for (si, solid) in earlier.iter().enumerate() {
                    if per_solid[si].is_empty() {
                        continue;
                    }
                    let (idx, inside): (Vec<usize>, Vec<V3>) = per_solid[si]
                        .iter()
                        .filter_map(|&ci| {
                            let j = pos_in_asked[ci];
                            within(&pts[j], solid).then_some((j, pts[j]))
                        })
                        .unzip();
                    if inside.is_empty() {
                        continue;
                    }
                    for (j, g) in idx.into_iter().zip((solid.field)(&inside)) {
                        hidden[cand[asked[j]].0] |= g[0] <= (left[j] + rounding) * norm([g[1], g[2], g[3]]);
                    }
                }
                hidden
            };
            let mut visible = |hits: &mut Vec<Hit>, zbuf_s: &mut [f64]| {
                let mut hidden = check_batch(hits, zbuf_s).into_iter();
                let total = hits.len();
                hits.retain(|_| !hidden.next().unwrap());
                shade(hits, zbuf_s);
                hits.len() < total
            };
            if visible(&mut front, zbuf_s) && !behind.is_empty() {
                behind.retain(|f| f.depth > zbuf_s[f.pixel]);
                if !behind.is_empty() {
                    visible(&mut behind, zbuf_s);
                }
            }
        }
        // Apply section hatch directly inside this strip.
        for ly in 0..rows {
            let y = y_start + ly;
            let row = ly * hi;
            for x in 0..hi {
                let k = row + x;
                if cut_s[k] && (x + y) % pitch < ssaa {
                    mark(&mut img_s[k * 3..k * 3 + 3], 0.55);
                }
            }
        }
        fragments_s
    };

    let strip_px = STRIP * hi;
    let strip_frags: Vec<Vec<Fragment>> = if parallel {
        img_hi
            .par_chunks_mut(strip_px * 3)
            .zip(zbuf.par_chunks_mut(strip_px))
            .zip(nbuf.par_chunks_mut(strip_px))
            .zip(fbuf.par_chunks_mut(strip_px))
            .zip(ibuf.par_chunks_mut(strip_px))
            .enumerate()
            .map(|(s, ((((img_s, zbuf_s), nbuf_s), fbuf_s), ibuf_s))| render_strip(s, img_s, zbuf_s, nbuf_s, fbuf_s, ibuf_s))
            .collect()
    } else {
        img_hi
            .chunks_mut(strip_px * 3)
            .zip(zbuf.chunks_mut(strip_px))
            .zip(nbuf.chunks_mut(strip_px))
            .zip(fbuf.chunks_mut(strip_px))
            .zip(ibuf.chunks_mut(strip_px))
            .enumerate()
            .map(|(s, ((((img_s, zbuf_s), nbuf_s), fbuf_s), ibuf_s))| render_strip(s, img_s, zbuf_s, nbuf_s, fbuf_s, ibuf_s))
            .collect()
    };

    ssao(&mut img_hi, &zbuf, &nbuf, &ibuf, hi, ssaa, scale_hi, right, upv, eye);
    outline(&mut img_hi, &zbuf, &nbuf, &fbuf, &ibuf, hi, ssaa, eye, [times(right, 1.0 / scale_hi), times(upv, -1.0 / scale_hi)]);

    // Translucent layers over the opaque result, farthest first, regardless of object order.
    let composite = |(mut frags, (img_s, zbuf_s)): (Vec<Fragment>, (&mut [u8], &[f64]))| {
        if frags.is_empty() {
            return;
        }
        frags.sort_unstable_by(|a, b| a.pixel.cmp(&b.pixel).then_with(|| a.depth.total_cmp(&b.depth)));
        for f in frags {
            if f.depth > zbuf_s[f.pixel] {
                for c in 0..3 {
                    let behind = img_s[f.pixel * 3 + c] as f32;
                    img_s[f.pixel * 3 + c] = (f.color[c] * (1.0 - f.transmission) + behind * f.transmission) as u8;
                }
            }
        }
    };
    if parallel {
        strip_frags.into_par_iter().zip(img_hi.par_chunks_mut(strip_px * 3).zip(zbuf.par_chunks(strip_px))).for_each(composite);
    } else {
        strip_frags.into_iter().zip(img_hi.chunks_mut(strip_px * 3).zip(zbuf.chunks(strip_px))).for_each(composite);
    }

    if !opts.left_out.is_empty() {
        let half = panel as f64 / 2.0;
        let mut boxes = Vec::with_capacity(opts.left_out.len());
        for &(lo, high) in opts.left_out {
            let corners = box_corners(lo, high);
            let (sx0, sx1, sy0, sy1) = extent(&corners, right, upv);
            let bounds = [half + (sx0 - cx) * scale, half + (sx1 - cx) * scale, half - (sy1 - cy) * scale, half - (sy0 - cy) * scale];
            if bounds.iter().all(|v| v.is_finite()) {
                // The box can still contain a visible feature up to its nearest corner.
                let depth = corners.into_iter().map(|p| dot(p, eye)).fold(f64::NEG_INFINITY, f64::max);
                boxes.push(Diagnostic { bounds: bounds.map(|v| v.round() as i64), depth });
            }
        }
        draw_diagnostics(&mut img_hi, &zbuf, panel, ssaa, boxes);
    }
    let img = downsample(img_hi, panel, panel, ssaa);
    (img, View { name: cam.name.clone(), eye, right, up: upv, mm_per_px: 1.0 / scale, origin })
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Diagnostic {
    bounds: [i64; 4],
    depth: f64,
}

fn outer_boxes(mut boxes: Vec<Diagnostic>) -> Vec<Diagnostic> {
    use std::cmp::Reverse;
    // Containers sort before their contents. Sweep left to right, retiring boxes we have passed.
    boxes.sort_unstable_by_key(|b| {
        let [left, right, top, bottom] = b.bounds;
        (left, Reverse(right), top, Reverse(bottom))
    });
    let mut active = Vec::<Diagnostic>::new();
    let mut result = Vec::new();
    for b in boxes {
        let [left, right, top, bottom] = b.bounds;
        active.retain(|a| {
            if a.bounds[1] < left {
                result.push(*a);
                false
            } else {
                true
            }
        });
        if let Some(a) = active.iter_mut().find(|a| a.bounds[1] >= right && a.bounds[2] <= top && a.bounds[3] >= bottom) {
            if a.bounds == b.bounds {
                a.depth = a.depth.max(b.depth);
            }
        } else {
            active.push(b);
        }
    }
    result.extend(active);
    result
}

fn draw_diagnostics(img: &mut [u8], zbuf: &[f64], panel: usize, ssaa: usize, boxes: Vec<Diagnostic>) {
    for Diagnostic { bounds: [left, right, top, bottom], depth } in outer_boxes(boxes) {
        for (d, color) in [(3, [40, 0, 40]), (2, LEFT_OUT), (1, LEFT_OUT)] {
            let (x0, x1, y0, y1) = (left.saturating_sub(d), right.saturating_add(d), top.saturating_sub(d), bottom.saturating_add(d));
            let end = panel as i64 - 1;
            let mut put = |x: i64, y: i64| {
                if !(0..=end).contains(&x) || !(0..=end).contains(&y) {
                    return;
                }
                for sy in 0..ssaa {
                    let row = (y as usize * ssaa + sy) * panel * ssaa;
                    for sx in 0..ssaa {
                        let k = row + x as usize * ssaa + sx;
                        if depth >= zbuf[k] {
                            img[k * 3..][..3].copy_from_slice(&color);
                        }
                    }
                }
            };
            for x in x0.max(0)..=x1.min(end) {
                put(x, y0);
                put(x, y1);
            }
            for y in y0.max(0)..=y1.min(end) {
                put(x0, y);
                put(x1, y);
            }
        }
    }
}

pub(super) fn downsample(img_hi: Vec<u8>, pw: usize, ph: usize, ssaa: usize) -> Vec<u8> {
    if ssaa == 1 {
        return img_hi;
    }
    let hi_w = pw * ssaa;
    let area = (ssaa * ssaa) as u32;
    let half = area / 2;
    let mut img = vec![0u8; pw * ph * 3];
    let row_fn = |(y, dst_row): (usize, &mut [u8])| {
        if ssaa == 2 {
            let r0 = (y * 2) * hi_w * 3;
            let r1 = (y * 2 + 1) * hi_w * 3;
            for x in 0..pw {
                let s0 = r0 + x * 6;
                let s1 = r1 + x * 6;
                let d = x * 3;
                for c in 0..3 {
                    let sum = img_hi[s0 + c] as u32 + img_hi[s0 + 3 + c] as u32 + img_hi[s1 + c] as u32 + img_hi[s1 + 3 + c] as u32;
                    dst_row[d + c] = ((sum + 2) >> 2) as u8;
                }
            }
        } else {
            for x in 0..pw {
                let mut sum = [0u32; 3];
                for sy in 0..ssaa {
                    let row = (y * ssaa + sy) * hi_w + x * ssaa;
                    for sx in 0..ssaa {
                        let src = (row + sx) * 3;
                        for c in 0..3 {
                            sum[c] += img_hi[src + c] as u32;
                        }
                    }
                }
                let d = x * 3;
                for c in 0..3 {
                    dst_row[d + c] = ((sum[c] + half) / area) as u8;
                }
            }
        }
    };
    if ph >= 256 {
        img.par_chunks_mut(pw * 3).enumerate().for_each(row_fn);
    } else {
        img.chunks_mut(pw * 3).enumerate().for_each(row_fn);
    }
    img
}

fn onto(p: V3, g: [f64; 4]) -> V3 {
    let n2 = g[1] * g[1] + g[2] * g[2] + g[3] * g[3];
    let k = g[0] / n2;
    if n2 > 0.0 && k.is_finite() { [p[0] - k * g[1], p[1] - k * g[2], p[2] - k * g[3]] } else { p }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_containment_keeps_the_nearer_duplicate_and_partial_overlaps() {
        let outer = Diagnostic { bounds: [1, 8, 2, 7], depth: 3.0 };
        let inner = Diagnostic { bounds: [1, 6, 3, 5], depth: 2.0 };
        let overlap = Diagnostic { bounds: [6, 9, 3, 5], depth: 2.0 };
        let rear = Diagnostic { depth: 1.0, ..outer };
        assert_eq!(outer_boxes(vec![inner, rear, overlap, outer]), [outer, overlap]);
    }

    #[test]
    fn diagnostic_behind_a_solid_face_leaves_the_render_unchanged() {
        let face = super::super::Mesh { verts: vec![[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0]], tris: vec![[0, 1, 2], [0, 2, 3]] };
        let top = Camera::named("top").unwrap();
        let render = |left_out: &[(V3, V3)]| draw_with_ssaa(&[Object::plain(&face, &[[0.6; 3]; 4])], &top, 64, [0, 0], Options { left_out, ..Options::default() }, 2).0;
        let rear = ([-0.5, -0.5, -2.0], [0.5, 0.5, -1.0]);
        let front = ([-0.5, -0.5, 1.0], [0.5, 0.5, 2.0]);
        assert!(render(&[rear]) == render(&[]));
        assert!(render(&[front]).as_chunks::<3>().0.contains(&LEFT_OUT));
    }

    #[test]
    fn diagnostic_edges_respect_opaque_depth_at_each_sample() {
        let mut img = vec![100; 16 * 16 * 3];
        let mut depth = vec![1.0; 16 * 16];
        // One of four samples on the upper edge is behind the diagnostic.
        let k = 2 * 16 + 6;
        depth[k] = -1.0;
        draw_diagnostics(&mut img, &depth, 8, 2, vec![Diagnostic { bounds: [2, 5, 2, 5], depth: 0.0 }]);
        assert_eq!(img[k * 3..][..3], LEFT_OUT);
        img[k * 3..][..3].fill(100);
        assert!(img.iter().all(|&c| c == 100));
    }
}
