//! One view drawn: triangles rasterised with studio shading, coincident surfaces resolved by fields, sections
//! hatched, then occlusion, outlines and translucent layers, downsampled from SSAA.

use super::marks::{mark, outline, ssao};
use super::{Camera, EMPTY, FILL, LEFT_OUT, Material, OVERHANG, Object, Options, ROUNDING, Solid, Surface, View, box_corners, corner_normals, extent, screen};
use ink_core::V3;
use ink_core::v3::{add, dot, norm, normal, scale as times, unit};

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
    let mut img_hi = vec![245u8; hi * hi * 3];
    let mut zbuf = vec![f64::NEG_INFINITY; hi * hi];
    let mut nbuf = vec![[0.0; 3]; hi * hi];
    let mut fbuf = vec![[0.0; 3]; hi * hi];
    let mut ibuf = vec![EMPTY; hi * hi];
    let mut cut = vec![false; hi * hi];
    let rounding = ROUNDING * objects.iter().flat_map(|o| &o.mesh.verts).fold(0.0, |m: f64, v| m.max(v[0].abs()).max(v[1].abs()).max(v[2].abs()));
    let on_plane = 0.01 / scale;
    struct Fragment {
        pixel: usize,
        depth: f64,
        color: [f32; 3],
        transmission: f32,
    }
    // Store triangle indices until visibility is known, then shade in bounded batches.
    const BATCH: usize = 65_536;
    struct Hit {
        pixel: usize,
        depth: f64,
        tri: u32,
        transmission: f32,
        w: [f64; 3],
    }
    let mut fragments = Vec::new();
    let mut obj_top = vec![EMPTY; hi * hi];
    for (o, ob) in objects.iter().enumerate() {
        let (m, colors, transmission) = (ob.mesh, ob.colors, ob.transmission);
        let earlier: Vec<Solid> = objects[..o].iter().filter_map(|e| e.solid).collect();
        let reach = ob.solid.map_or(0.0, |s| s.reach);
        let within = |p: &V3, s: &Solid| (0..3).all(|a| p[a] >= s.lo[a] - reach && p[a] <= s.hi[a] + reach);
        let mut front: Vec<Hit> = Vec::new();
        let mut behind: Vec<Hit> = Vec::new();
        let corners: Vec<[V3; 3]> = match ob.normals.len() == 3 * m.tris.len() {
            true => ob.normals.chunks(3).map(|c| std::array::from_fn(|k| c[k].map(|x| x as f64))).collect(),
            false => corner_normals(m),
        };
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
            // Corner normals on the face's side: shading flips toward the camera; overhang uses the unflipped outward normal.
            let outward_corner = corners[f].map(|c| {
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
        let mut shade = |hits: &[Hit], zbuf: &mut [f64]| {
            for batch in hits.chunks(BATCH) {
                let materials = if let Surface::Field { inward, sample } = ob.surface {
                    let points: Vec<V3> = batch
                        .iter()
                        .map(|f| {
                            let p = tri_at(f.tri, f.w);
                            let v = m.tris[f.tri as usize].map(|i| m.verts[i as usize]);
                            add(p, times(unit(normal(v)), -inward))
                        })
                        .collect();
                    Some(sample(&points))
                } else {
                    None
                };
                for (i, f) in batch.iter().enumerate() {
                    let k = f.pixel;
                    if f.depth <= zbuf[k] {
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
                    if let Some(values) = &materials {
                        lit.material = values[i];
                    }
                    let (shaded, color) = lit.shade(&studio, opts.overhang_cos, eye, f.w);
                    if f.transmission > 0.0 {
                        fragments.push(Fragment { pixel: k, depth: f.depth, color, transmission: f.transmission });
                    } else {
                        zbuf[k] = f.depth;
                        (nbuf[k], fbuf[k], ibuf[k], cut[k]) = (shaded, lit.face, o as u32, lit.sectioned);
                        for c in 0..3 {
                            img_hi[k * 3 + c] = color[c] as u8;
                        }
                    }
                }
            }
        };
        let mut translucent = Vec::new();
        for (f, t) in m.tris.iter().enumerate() {
            let v = t.map(|i| m.verts[i as usize]);
            if norm(normal(v)) == 0.0 {
                continue;
            }
            let at = ob.paint.get(f).unwrap_or(t);
            let tr = at.map(|i| transmission.get(i as usize).copied().unwrap_or(0.0) as f64);
            let px = v.map(|p| [half_hi + (dot(p, right) - cx) * scale_hi, half_hi - (dot(p, upv) - cy) * scale_hi, dot(p, eye)]);
            let bx0 = px.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min).floor().max(0.0) as usize;
            let bx1 = (px.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max).ceil() as usize).min(hi - 1);
            let by0 = px.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min).floor().max(0.0) as usize;
            let by1 = (px.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max).ceil() as usize).min(hi - 1);
            let area = (px[1][0] - px[0][0]) * (px[2][1] - px[0][1]) - (px[2][0] - px[0][0]) * (px[1][1] - px[0][1]);
            if area.abs() < 1e-12 {
                continue;
            }
            // Top-left rule: a shared edge belongs to one triangle, or transparent seams blend twice.
            let owns = |mut a: [f64; 3], mut b: [f64; 3]| {
                if area < 0.0 {
                    std::mem::swap(&mut a, &mut b);
                }
                b[1] < a[1] || b[1] == a[1] && b[0] > a[0]
            };
            for yy in by0..=by1 {
                for xx in bx0..=bx1 {
                    let (sx, sy) = (xx as f64 + 0.5, yy as f64 + 0.5);
                    // Use the sample as the common origin. Reversing a shared edge then negates
                    // exactly the same two products, so neither side can round a sample into a crack.
                    let e = |a: [f64; 3], b: [f64; 3]| (a[0] - sx) * (b[1] - sy) - (a[1] - sy) * (b[0] - sx);
                    let (w0, w1, w2) = (e(px[1], px[2]) / area, e(px[2], px[0]) / area, e(px[0], px[1]) / area);
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 || w0 == 0.0 && !owns(px[1], px[2]) || w1 == 0.0 && !owns(px[2], px[0]) || w2 == 0.0 && !owns(px[0], px[1]) {
                        continue;
                    }
                    let depth = w0 * px[0][2] + w1 * px[1][2] + w2 * px[2][2];
                    let k = yy * hi + xx;
                    if depth > zbuf[k] {
                        let transmission = (w0 * tr[0] + w1 * tr[1] + w2 * tr[2]).clamp(0.0, 1.0);
                        let frag = Hit { pixel: k, depth, tri: f as u32, w: [w0, w1, w2], transmission: transmission as f32 };
                        if transmission == 0.0 {
                            let slot = obj_top[k];
                            if slot == EMPTY {
                                obj_top[k] = front.len() as u32;
                                front.push(frag);
                            } else if depth > front[slot as usize].depth {
                                let displaced = std::mem::replace(&mut front[slot as usize], frag);
                                if !earlier.is_empty() {
                                    behind.push(displaced);
                                }
                            } else if !earlier.is_empty() {
                                behind.push(frag);
                            }
                        } else if transmission < 1.0 {
                            translucent.push(frag);
                            if translucent.len() == BATCH {
                                shade(&translucent, &mut zbuf);
                                translucent.clear();
                            }
                        }
                    }
                }
            }
        }
        shade(&translucent, &mut zbuf);
        for f in &front {
            obj_top[f.pixel] = EMPTY;
        }
        let check_batch = |batch: &[Hit], zbuf: &[f64]| -> Vec<bool> {
            let mut hidden = vec![false; batch.len()];
            if earlier.is_empty() {
                return hidden;
            }
            // Compute world positions only for depth-eligible entries that lie inside some earlier AABB.
            let cand: Vec<(usize, V3)> = batch
                .iter()
                .enumerate()
                .filter_map(|(i, f)| {
                    if f.depth <= zbuf[f.pixel] {
                        return None;
                    }
                    let p = tri_at(f.tri, f.w);
                    earlier.iter().any(|s| within(&p, s)).then_some((i, p))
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
            let mut cells: std::collections::HashMap<[i64; 3], (V3, V3, Vec<usize>)> = std::collections::HashMap::new();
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
                for (si, s) in earlier.iter().enumerate() {
                    if (0..3).any(|a| chi[a] < s.lo[a] - reach || clo[a] > s.hi[a] + reach) {
                        continue;
                    }
                    if s.clear.is_some_and(|c| c(plo, phi, margin)) {
                        continue;
                    }
                    for &ci in &idxs {
                        if within(&cand[ci].1, s) {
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
            let mut left = vec![0.0; pts.len()];
            if let Some(own) = ob.solid {
                for step in 0..4 {
                    let gs = (own.field)(&pts);
                    if step == 3 {
                        left = gs.iter().map(|g| (g[0] / norm([g[1], g[2], g[3]])).abs()).map(|d| if d.is_finite() { d } else { 0.0 }).collect();
                    } else {
                        pts = pts.iter().zip(gs).map(|(p, g)| onto(*p, g)).collect();
                    }
                }
            }
            let mut pos_in_asked = vec![usize::MAX; cand.len()];
            for (j, &ci) in asked.iter().enumerate() {
                pos_in_asked[ci] = j;
            }
            for (si, s) in earlier.iter().enumerate() {
                if per_solid[si].is_empty() {
                    continue;
                }
                let (idx, inside): (Vec<usize>, Vec<V3>) = per_solid[si]
                    .iter()
                    .filter_map(|&ci| {
                        let j = pos_in_asked[ci];
                        within(&pts[j], s).then_some((j, pts[j]))
                    })
                    .unzip();
                if inside.is_empty() {
                    continue;
                }
                for (j, g) in idx.into_iter().zip((s.field)(&inside)) {
                    hidden[cand[asked[j]].0] |= g[0] <= (left[j] + rounding) * norm([g[1], g[2], g[3]]);
                }
            }
            hidden
        };
        let mut visible = |hits: &mut Vec<Hit>, zbuf: &mut [f64]| {
            let mut hidden = check_batch(hits, zbuf).into_iter();
            let total = hits.len();
            hits.retain(|_| !hidden.next().unwrap());
            shade(hits, zbuf);
            hits.len() < total
        };
        if visible(&mut front, &mut zbuf) && !behind.is_empty() {
            behind.retain(|f| f.depth > zbuf[f.pixel]);
            if !behind.is_empty() {
                visible(&mut behind, &mut zbuf);
            }
        }
    }
    let pitch = (panel / 64).max(4) * ssaa;
    for k in 0..hi * hi {
        if cut[k] && (k % hi + k / hi) % pitch < ssaa {
            mark(&mut img_hi[k * 3..k * 3 + 3], 0.55);
        }
    }
    ssao(&mut img_hi, &zbuf, &nbuf, &ibuf, hi, ssaa, scale_hi, right, upv, eye);
    outline(&mut img_hi, &zbuf, &nbuf, &fbuf, &ibuf, hi, ssaa, eye, [times(right, 1.0 / scale_hi), times(upv, -1.0 / scale_hi)]);
    // Translucent layers over the opaque result, farthest first, regardless of object order.
    fragments.sort_unstable_by(|a, b| a.pixel.cmp(&b.pixel).then_with(|| a.depth.total_cmp(&b.depth)));
    for f in fragments {
        if f.depth > zbuf[f.pixel] {
            for c in 0..3 {
                let behind = img_hi[f.pixel * 3 + c] as f32;
                img_hi[f.pixel * 3 + c] = (f.color[c] * (1.0 - f.transmission) + behind * f.transmission) as u8;
            }
        }
    }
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
    for y in 0..ph {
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
            let dst = (y * pw + x) * 3;
            for c in 0..3 {
                img[dst + c] = ((sum[c] + half) / area) as u8;
            }
        }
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
        assert!(render(&[front]).chunks_exact(3).any(|rgb| rgb == LEFT_OUT));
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
