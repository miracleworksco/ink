//! Radii and fillets (`R…`) and corner chamfers (`C…` or `depth × angle°`) read from a view's
//! exact arcs and lines, grouped by size and called out collision-free.

use super::super::callouts::{Callout, Clear};
use super::super::{Composer, Placed, Precision, Uncalled, edge_dist};
use crate::features::{Hole, RoundKind, grouped, same_size};
use crate::geom::*;
use crate::text::number;

/// One circular arc feature after merging split pieces on the same circle.
#[derive(Clone, Debug)]
struct ArcFeature {
    c: P,
    r: f64,
    /// Representative piece `(a0, a1)` (widest unbroken sweep) used to anchor the leader.
    a0: f64,
    a1: f64,
    total_sweep: f64,
    /// Step depth when this open-sided circular register steps down from a flat face to a concentric bore mouth.
    depth: Option<f64>,
}

impl ArcFeature {
    /// A circular register wider than the stock breaks out at the sides.
    /// Keep the radius leader, adding depth only when every visible piece
    /// steps down from one flat face to the mouth of the same concentric bore.
    fn register_depth(&self, v: &Placed, tracer: &crate::trace::Tracer, ext: f64) -> Option<f64> {
        let center_tol = 4e-6 * ext;
        let depth_tol = 1e-5 * ext;
        let cam = v.view.cam;
        // Consider any concentric bore (through or blind) opening on the near face.
        let floors: Vec<f64> = v
            .view
            .rounds
            .iter()
            .filter_map(|rd| match rd.kind {
                RoundKind::Hole { from, near: true, .. } if rd.r < self.r - center_tol && dist(rd.c, self.c) <= center_tol => Some(from),
                _ => None,
            })
            .collect();
        if floors.is_empty() {
            return None;
        }
        let check_floor = |floor: f64| -> Option<f64> {
            let mut depth = None;
            for edge in &v.view.curves {
                let Prim::Arc { c, r, a0, a1 } = edge.prim else { continue };
                if !edge.visible || dist(c, self.c) > center_tol || (r - self.r).abs() > center_tol {
                    continue;
                }
                for fraction in [0.25, 0.5, 0.75] {
                    let face = |radius| {
                        let hits = tracer.cast(polar(c, radius, a0 + fraction * (a1 - a0)));
                        let hit = hits.first()?;
                        (ink_core::v3::dot(hit.n.map(f64::from), cam.d) < -1.0 + 1e-7).then_some(hit.t)
                    };
                    let step = floor - face(r + 1e-3 * r)?;
                    if step <= depth_tol || (face(r - 1e-3 * r)? - floor).abs() > depth_tol || depth.is_some_and(|d: f64| (step - d).abs() > depth_tol) {
                        return None;
                    }
                    depth = Some(step);
                }
            }
            depth
        };
        floors.into_iter().find_map(check_floor)
    }

    fn z_band(&self) -> (f64, f64) {
        let (lo, hi) = (Prim::Arc { c: self.c, r: self.r, a0: self.a0, a1: self.a1 }).bbox();
        (lo[1], hi[1])
    }
}

/// Extract visible non-circle arcs from a view, merging split segments on the same circle.
/// `threads` are its holes called by a thread named for the frame at their mouths (centre and
/// width): a thread modelled as a helix is seen down its axis as arcs of its own crests and
/// roots, which its callout speaks for and no radius does.
fn extract_arcs(v: &Placed, ext: f64, threads: &[(P, f64, f64)], thread_edge: impl Fn(P, P, f64) -> bool) -> Vec<ArcFeature> {
    let tol = 1e-3 * ext;
    let mut raw: Vec<(P, f64, f64, f64)> = Vec::new();
    for curve in &v.view.curves {
        if !curve.visible {
            continue;
        }
        let Prim::Arc { c, r, a0, a1 } = curve.prim else { continue };
        let sweep = a1 - a0;
        if r < 0.25 || r * v.scale < 0.6 || sweep < 18.0_f64.to_radians() || sweep > 340.0_f64.to_radians() {
            continue;
        }
        if r * sweep * v.scale < 0.8 {
            continue;
        }
        // Skip arcs that belong to a full circle already in `rounds` or `curves`.
        if v.view.rounds.iter().any(|rd| dist(rd.c, c) <= tol && (rd.r - r).abs() <= tol) {
            continue;
        }
        if v.view.curves.iter().any(|k| matches!(k.prim, Prim::Circle { c: oc, r: or } if dist(oc, c) <= tol && (or - r).abs() <= tol)) {
            continue;
        }
        // Skip semicircular end arcs of detected obround slots and corner arcs of rounded pockets
        // (already called out by their slot / pocket feature notes).
        let slot_tol = (3.0 * v.view.h).max(tol);
        if v.view.slots.iter().any(|s| (dist(s.c1, c) <= slot_tol || dist(s.c2, c) <= slot_tol) && (s.r - r).abs() <= slot_tol) {
            continue;
        }
        // A pocket's corner arcs, a groove's island's, or a D-flat / double-D / keyed cutout's arcs.
        if v.view.pockets.iter().any(|p| {
            if let Some(prof) = p.profile {
                let r_bore = 0.5 * prof.dia();
                if dist(p.centre, c) <= slot_tol && (r_bore - r).abs() <= slot_tol {
                    return true;
                }
                if let crate::features::CutoutProfile::Keyed { overall_height, .. } = prof {
                    let d_key = overall_height - r_bore;
                    if dist(p.centre, c) <= d_key + slot_tol && r <= 0.35 * r_bore {
                        return true;
                    }
                }
                return false;
            }
            let vp = perp(p.u);
            p.walls().into_iter().enumerate().any(|(k, (hx, hy))| {
                if (k == 0 && (p.corner_r <= 0.05 || (p.corner_r - r).abs() > slot_tol)) || r > hx.min(hy) + slot_tol {
                    return false;
                }
                [-1.0_f64, 1.0].into_iter().any(|sx| {
                    [-1.0_f64, 1.0].into_iter().any(|sy| {
                        let ac = add(p.centre, add(mul(p.u, sx * (hx - r)), mul(vp, sy * (hy - r))));
                        dist(ac, c) <= slot_tol
                    })
                })
            })
        }) {
            continue;
        }
        // A concentric lug has material inside its outside arc. A thread
        // root has material on the outside, immediately beyond its radius.
        let sample = |offset| polar(c, r + offset, 0.5 * (a0 + a1));
        if threads.iter().any(|&(at, width, depth)| dist(at, c) <= tol && r <= width && thread_edge(sample(-tol), sample(tol), depth)) {
            continue;
        }
        raw.push((c, r, a0, a1));
    }

    // Merge split pieces lying on the same circle `(c, r)`.
    let mut merged: Vec<ArcFeature> = Vec::new();
    for (c, r, a0, a1) in raw {
        let sweep = a1 - a0;
        if let Some(existing) = merged.iter_mut().find(|m| dist(m.c, c) <= tol && (m.r - r).abs() <= tol) {
            existing.total_sweep += sweep;
            if sweep > existing.a1 - existing.a0 {
                existing.a0 = a0;
                existing.a1 = a1;
            }
        } else {
            merged.push(ArcFeature { c, r, a0, a1, total_sweep: sweep, depth: None });
        }
    }
    // Drop split full circles (total sweep ~ 360 deg).
    merged.retain(|a| a.total_sweep < 345.0_f64.to_radians());
    merged
}

/// A pair of radii nearly spanning a lug can look like a semicircle on
/// paper. Identify a short, visible straight joining their tangent ends.
fn crown_flat(v: &Placed, group: &[ArcFeature]) -> Option<f64> {
    let [left, right] = group else { return None };
    let tangent =
        |arc: &ArcFeature, p: P, way: P| [arc.a0, arc.a1].into_iter().any(|a| same_size(dist(p, polar(arc.c, arc.r, a)), 0.0)) && same_size(dot(sub(p, arc.c), way).abs(), 0.0);
    v.view.curves.iter().find_map(|edge| {
        let Prim::Line { a, b } = edge.prim else { return None };
        let length = dist(a, b);
        if !edge.visible || length < 0.005 || length >= left.r || number(length, 2) != number(dist(left.c, right.c), 2) {
            return None;
        }
        let way = unit(sub(b, a));
        [(a, b), (b, a)].iter().any(|&(p, q)| tangent(left, p, way) && tangent(right, q, way)).then_some(length)
    })
}

/// Group arcs by equal radius and register depth, the most prominent groups first (largest count * radius),
/// ties to the larger radius.
fn group_arcs(arcs: Vec<ArcFeature>, precision: &Precision) -> Vec<Vec<ArcFeature>> {
    let mut groups = grouped(arcs, |g, arc| same_size(g.r, arc.r) && precision.same_opt(g.depth, arc.depth));
    let score = |g: &[ArcFeature]| g.len() as f64 * g[0].r;
    groups.sort_by(|a, b| score(b).total_cmp(&score(a)).then(b[0].r.total_cmp(&a[0].r)));
    groups
}

/// Group chamfers alike, the most prominent groups first (largest count * size).
fn group_chamfers(chamfers: Vec<ChamferFeature>) -> Vec<Vec<ChamferFeature>> {
    let mut groups = grouped(chamfers, ChamferFeature::alike);
    groups.sort_by(|a, b| (b.len() as f64 * b[0].size).total_cmp(&(a.len() as f64 * a[0].size)));
    groups
}

/// The band of heights a group of features spans, each feature's its `band`.
fn z_band_of<T>(group: &[T], band: fn(&T) -> (f64, f64)) -> (f64, f64) {
    group.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |b, f| {
        let (lo, hi) = band(f);
        (b.0.min(lo), b.1.max(hi))
    })
}

/// One detected corner chamfer.
#[derive(Clone, Debug)]
pub(super) struct ChamferFeature {
    pub(super) a: P,
    pub(super) b: P,
    /// Virtual sharp corner cut off by the bevel.
    corner: P,
    /// Size for 45° (`C<size>`), or major leg for non-45° (`<size> × <angle>°`).
    size: f64,
    /// `None` for 45°, `Some(deg)` for non-45° (`deg` in `(0, 45)`).
    angle_deg: Option<f64>,
}

impl ChamferFeature {
    fn alike(&self, other: &ChamferFeature) -> bool {
        if !same_size(self.size, other.size) {
            return false;
        }
        match (self.angle_deg, other.angle_deg) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() <= 0.5 || number(a, 1) == number(b, 1),
            _ => false,
        }
    }

    fn label(group: &[ChamferFeature], single_revolved: bool) -> String {
        let mean_size = group.iter().map(|c| c.size).sum::<f64>() / group.len() as f64;
        let base = match group[0].angle_deg {
            None => format!("C{}", number(mean_size, 2)),
            Some(_) => {
                let mean_ang = group.iter().filter_map(|c| c.angle_deg).sum::<f64>() / group.len() as f64;
                format!("{} \u{d7} {}\u{b0}", number(mean_size, 2), number(mean_ang, 1))
            }
        };
        if group.len() > 1 && !single_revolved { format!("{}\u{d7} {base}", group.len()) } else { base }
    }

    fn z_band(&self) -> (f64, f64) {
        (self.a[1].min(self.b[1]), self.a[1].max(self.b[1]))
    }
}

/// Detect visible corner bevels (angled lines joining two perpendicular straight edges).
fn extract_chamfers(v: &Placed, ext: f64) -> Vec<ChamferFeature> {
    let lines: Vec<(P, P)> =
        v.view.curves.iter().filter(|c| c.visible).filter_map(|c| if let Prim::Line { a, b } = c.prim { (dist(a, b) > 1e-6).then_some((a, b)) } else { None }).collect();
    // Allow up to ~2 ray pitches for unsnapped T-junctions while computing exact legs from carrier intersections.
    let tol = (2.0 * v.view.h).max((1e-2 * ext).clamp(0.01, 0.06));
    let view_span = (v.view.hi[0] - v.view.lo[0]).max(v.view.hi[1] - v.view.lo[1]);
    let mut out = Vec::new();

    for (i, &(a, b)) in lines.iter().enumerate() {
        let ab_len = dist(a, b);
        if ab_len * v.scale < 0.8 {
            continue;
        }
        let u = unit(sub(b, a));
        // Must be genuinely angled (between ~10° and ~80° from H/V).
        if u[0].abs() < 0.17 || u[1].abs() < 0.17 {
            continue;
        }
        let ch_carrier = Carrier::Line { p: a, d: u };
        // Find adjacent visible lines meeting `a` and `b` respectively.
        let adj = |end: P| -> Vec<(P, P)> {
            lines
                .iter()
                .enumerate()
                .filter(|&(j, _)| j != i)
                .filter_map(|(_, &(p, q))| {
                    if dist(p, end) <= tol {
                        Some((p, q))
                    } else if dist(q, end) <= tol {
                        Some((q, p))
                    } else {
                        None
                    }
                })
                .collect()
        };
        let adj_a = adj(a);
        let adj_b = adj(b);
        let mut best: Option<ChamferFeature> = None;
        for &(a0, a_other) in &adj_a {
            let d1 = unit(sub(a_other, a0));
            let c1 = Carrier::Line { p: a0, d: d1 };
            let Some(a_ex) = ch_carrier.meet(&c1, a, 0.0) else { continue };
            if dist(a_ex, a) > tol {
                continue;
            }
            for &(b0, b_other) in &adj_b {
                let d2 = unit(sub(b_other, b0));
                // Adjacent edges must be perpendicular (~90°).
                if dot(d1, d2).abs() > 0.05 {
                    continue;
                }
                let c2 = Carrier::Line { p: b0, d: d2 };
                let Some(b_ex) = ch_carrier.meet(&c2, b, 0.0) else { continue };
                if dist(b_ex, b) > tol {
                    continue;
                }
                let Some(corner) = c1.meet(&c2, a_ex, 0.0) else {
                    continue;
                };
                // Virtual corner must lie BEHIND both endpoints along their outgoing edges.
                if dot(sub(corner, a_ex), d1) >= -1e-6 || dot(sub(corner, b_ex), d2) >= -1e-6 {
                    continue;
                }
                let leg1 = dist(a_ex, corner);
                let leg2 = dist(b_ex, corner);
                let (short, long) = if leg1 <= leg2 { (leg1, leg2) } else { (leg2, leg1) };
                if short < 0.25 {
                    continue;
                }
                // Reject large mitered diagonals/triangles: chamfer must be a true corner bevel.
                let e1_full = dist(a_ex, a_other) + leg1;
                let e2_full = dist(b_ex, b_other) + leg2;
                if leg1 > 0.45 * e1_full || leg2 > 0.45 * e2_full || long > 0.25 * view_span {
                    continue;
                }
                let is_45 = (long - short) <= 0.02 * long.max(1.0);
                let feat =
                    ChamferFeature { a: a_ex, b: b_ex, corner, size: if is_45 { 0.5 * (leg1 + leg2) } else { long }, angle_deg: (!is_45).then(|| short.atan2(long).to_degrees()) };
                best = Some(feat);
                break;
            }
            if best.is_some() {
                break;
            }
        }
        if let Some(feat) = best {
            out.push(feat);
        }
    }
    out
}

impl Composer {
    /// Dimension visible fillets/radii (`R...`, `N× R...`) and corner chamfers (`C...`,
    /// `N× C...`, `depth × angle°`) on the orthographic views, deduplicated across views for
    /// revolved features and placed collision-free with exact radial/normal leaders.
    pub(in crate::drawing) fn dimension_radii_and_chamfers(
        &mut self,
        model: &crate::model::Model,
        views: &[Placed],
        called: &[(String, Hole)],
        taps: &[crate::model::Tap],
        uncalled: &[Uncalled],
        helices: &[(String, crate::features::Helix)],
        ext: f64,
    ) {
        let z_tol = (1e-2 * ext).max(0.1);
        let mut front_radii: Vec<(f64, (f64, f64))> = Vec::new();
        let mut front_chamfers: Vec<(f64, Option<f64>, (f64, f64))> = Vec::new();

        // Process in order: top (1), front (0), right (2).
        for vi in [1usize, 0, 2] {
            let v = &views[vi];
            let rect = v.rect();
            let vmid = lerp(rect.0, rect.1, 0.5);
            let edge_dist = |p: P| edge_dist(rect, p);

            // --- Radii / Fillets ---
            // Test material just inside each mouth. A base behind a raised
            // lug must not turn its outer edge into a thread arc.
            let rim = |at: [f64; 3], out: [f64; 3], width: f64| {
                let (p, depth) = v.view.cam.project(std::array::from_fn(|k| at[k] - 1e-3 * ext * out[k]));
                (p, width, depth)
            };
            let mut threads: Vec<_> =
                called.iter().filter(|(name, h)| *name == v.name && h.axis.is_none()).flat_map(|(_, h)| h.taps.iter().map(move |&i| rim(taps[i].at, taps[i].out, h.dia))).collect();
            threads.extend(uncalled.iter().filter(|u| u.view == v.name && ink_core::v3::dot(u.out, v.view.cam.d).abs() >= 1.0 - 1e-9).map(|u| rim(u.at, u.out, u.width)));
            // A rear tap can share a centre with a front lug. At an outside edge
            // the inner ray meets the lug before the outer ray meets the base.
            let mut arcs = extract_arcs(v, ext, &threads, |inner, outer, depth| {
                if !ink_core::sign::inside(ink_core::eval::eval_point(&model.parts[0].tape, &model.ctx, v.view.cam.point(outer, depth))) {
                    return false;
                }
                let pad = 3e-3 * ext;
                let window = (outer.map(|x| x - pad), outer.map(|x| x + pad));
                let tracer = crate::trace::Tracer::of(model, v.view.cam, window, 2.0 * pad, None, true, Some(&[0]));
                let seen = |p| tracer.cast(p).first().map(|hit| hit.t);
                seen(outer).is_some_and(|to| seen(inner).is_none_or(|ti| to <= ti))
            });
            // A half bore's seat between its shoulders is hidden behind them from either end,
            // and its radius is read nowhere else: its arc is dimensioned as a seen one is.
            let on = |arc: &ArcFeature, h: &crate::features::HalfBore| dist(arc.c, h.c) <= 1e-3 * ext && (arc.r - h.r).abs() <= 1e-3 * ext;
            for h in v.view.half_bores.iter().filter(|h| !h.visible) {
                if !arcs.iter().any(|arc| on(arc, h)) {
                    arcs.push(ArcFeature { c: h.c, r: h.r, a0: h.arc.0, a1: h.arc.1, total_sweep: h.arc.1 - h.arc.0, depth: None });
                }
            }
            // A thread's helix is seen down its axis as arcs of its crests, its roots and the
            // drill through them, some fitted about centres beside its axis: all within its
            // major radius, and none nearer the eye than its mouth, as a lug over it would be.
            // Its callout (or the note that it has none) speaks for them, and no radius does.
            let own: Vec<_> = helices.iter().filter(|(name, _)| *name == v.name).map(|(_, h)| h).collect();
            if !own.is_empty() && !arcs.is_empty() {
                let tol = 1e-3 * ext;
                let tracer = crate::trace::Tracer::of(model, v.view.cam, (v.view.lo, v.view.hi), 8.0 * v.view.h, None, true, Some(&[0]));
                arcs.retain(|arc| {
                    let on = |f: f64| polar(arc.c, arc.r, arc.a0 + f * (arc.a1 - arc.a0));
                    !own.iter().any(|h| {
                        let inside = lerp(on(0.5), h.c, tol / dist(on(0.5), h.c).max(tol));
                        [0.0, 0.5, 1.0].into_iter().all(|f| dist(on(f), h.c) <= h.r + tol) && tracer.cast(inside).first().is_none_or(|hit| hit.t >= h.span.0 - tol)
                    })
                });
            }
            if !arcs.is_empty() && v.view.rounds.iter().any(|rd| matches!(rd.kind, RoundKind::Hole { near: true, .. })) {
                let tracer = crate::trace::Tracer::of(model, v.view.cam, (v.view.lo, v.view.hi), ext, None, true, None);
                for arc in &mut arcs {
                    arc.depth = arc.register_depth(v, &tracer, ext);
                }
            }
            let mut placed_radii = 0usize;
            for group in group_arcs(arcs, &self.precision) {
                if placed_radii >= 4 {
                    break;
                }
                let r_mean = group.iter().map(|a| a.r).sum::<f64>() / group.len() as f64;
                let z_band = z_band_of(&group, ArcFeature::z_band);
                // Revolved fillet deduplication: skip in `right` if `front` already dimensioned
                // an identical radius at the exact same Z elevation.
                if vi == 2 && front_radii.iter().any(|&(fr, fz)| same_size(fr, r_mean) && (fz.0 - z_band.0).abs() <= z_tol && (fz.1 - z_band.1).abs() <= z_tol) {
                    continue;
                }
                let depth_suffix = group[0].depth.map(|_| {
                    let d_mean = group.iter().filter_map(|a| a.depth).sum::<f64>() / group.len() as f64;
                    crate::drawing::fitted(&self.precision.fits, &format!(" ↧{}", self.precision.size(d_mean)))
                });
                let base = format!("R{}{}", number(r_mean, 2), depth_suffix.as_deref().unwrap_or(""));
                let label = if group.len() > 1 { format!("{}\u{d7} {base}", group.len()) } else { base };
                let mut labels = vec![label];
                if let Some(flat) = crown_flat(v, &group) {
                    labels.push(format!("(FLAT {})", number(flat, 2)));
                }
                let note = Callout::new(&labels);
                // Prefer arcs whose midpoint is closest to the view boundary so leaders stay short.
                let mut candidates: Vec<&ArcFeature> = group.iter().collect();
                candidates.sort_by(|a, b| {
                    let ma = v.at(polar(a.c, a.r, 0.5 * (a.a0 + a.a1)));
                    let mb = v.at(polar(b.c, b.r, 0.5 * (b.a0 + b.a1)));
                    edge_dist(ma).total_cmp(&edge_dist(mb))
                });
                // Clear of dimension lines, other holes and leaders where it can be; else only of lettering.
                let placed = [Clear::All, Clear::Strict, Clear::TextOnly].into_iter().any(|clear| {
                    candidates.iter().any(|arc| {
                        [0.5, 0.35, 0.65, 0.2, 0.8, 0.12, 0.88].into_iter().any(|frac| {
                            let tip = v.at(polar(arc.c, arc.r, arc.a0 + frac * (arc.a1 - arc.a0)));
                            let cs = v.at(arc.c);
                            if dist(tip, cs) < 1e-6 {
                                return false;
                            }
                            let radial = unit(sub(tip, cs));
                            // Try whichever collinear radial ray moves further from the view center first:
                            // outer convex corners shoot outward (+radial); concave fillets shoot through
                            // their center into air (-radial). Both lie strictly on the arc's radius!
                            let ways = if dist(add(tip, mul(radial, 10.0)), vmid) >= dist(sub(tip, mul(radial, 10.0)), vmid) {
                                [radial, mul(radial, -1.0)]
                            } else {
                                [mul(radial, -1.0), radial]
                            };
                            ways.into_iter().any(|way| [8.0, 11.0, 15.0, 20.0, 26.0, 33.0, 42.0, 52.0].into_iter().any(|reach| self.callout_along(tip, way, reach, note, clear)))
                        })
                    })
                });
                if placed {
                    placed_radii += 1;
                    if vi == 0 {
                        front_radii.push((r_mean, z_band));
                    }
                }
            }

            // --- Chamfers ---
            let chamfers = extract_chamfers(v, ext);
            let mut placed_chamfers = 0usize;
            for group in group_chamfers(chamfers.clone()) {
                if placed_chamfers >= 3 {
                    break;
                }
                let mean_size = group.iter().map(|c| c.size).sum::<f64>() / group.len() as f64;
                let angle_deg = group[0].angle_deg;
                let z_band = z_band_of(&group, ChamferFeature::z_band);
                if vi == 2
                    && front_chamfers.iter().any(|&(fs, fa, fz)| {
                        same_size(fs, mean_size) && fa.is_some() == angle_deg.is_some() && (fz.0 - z_band.0).abs() <= z_tol && (fz.1 - z_band.1).abs() <= z_tol
                    })
                {
                    continue;
                }
                // A symmetric pair of chamfers on a cylindrical boss (seen in front/right) is one
                // continuous 360° chamfer around the boss, so it is called out as `C2`, not `2× C2`.
                let single_revolved = vi != 1 && group.len() == 2 && {
                    let c0 = group[0].corner;
                    let c1 = group[1].corner;
                    let mid_x = 0.5 * (c0[0] + c1[0]);
                    let r_out = 0.5 * (c0[0] - c1[0]).abs();
                    (c0[1] - c1[1]).abs() <= z_tol
                        && views[1].view.rounds.iter().any(|rd| {
                            matches!(rd.kind, RoundKind::Boss { .. } | RoundKind::Cone { hole: false, .. })
                                && (rd.r - r_out).abs() <= 0.1
                                && ((vi == 0 && (rd.c[0] - mid_x).abs() <= 0.1) || (vi == 2 && (rd.c[1] - mid_x).abs() <= 0.1))
                        })
                };
                let label = ChamferFeature::label(&group, single_revolved);
                let note = Callout::new(std::slice::from_ref(&label));
                let mut candidates: Vec<&ChamferFeature> = group.iter().collect();
                candidates.sort_by(|a, b| edge_dist(v.at(lerp(a.a, a.b, 0.5))).total_cmp(&edge_dist(v.at(lerp(b.a, b.b, 0.5)))));
                let placed = [Clear::All, Clear::Strict, Clear::TextOnly].into_iter().any(|clear| {
                    candidates.iter().any(|ch| {
                        let tip = v.at(lerp(ch.a, ch.b, 0.5));
                        let corner = v.at(ch.corner);
                        if dist(tip, corner) < 1e-6 {
                            return false;
                        }
                        let aim = unit(sub(corner, tip));
                        [8.0, 11.0, 15.0, 20.0, 26.0, 33.0, 42.0]
                            .into_iter()
                            .any(|reach| [0.0f64, 20.0, -20.0, 40.0, -40.0].into_iter().any(|turn| self.callout_along(tip, turned(aim, turn), reach, note, clear)))
                    })
                });
                if placed {
                    placed_chamfers += 1;
                    if vi == 0 {
                        front_chamfers.push((mean_size, angle_deg, z_band));
                    }
                }
            }

            // --- General Angles (between non-chamfer, non-slot, non-pocket straight edges) ---
            self.dimension_view_angles(v, &chamfers, ext);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edges::Scan;
    use crate::fit::Curve;
    use crate::trace::Camera;
    use crate::view::View;
    use std::f64::consts::TAU;

    fn dummy_placed(curves: Vec<Curve>, lo: P, hi: P, scale: f64) -> Placed {
        let scan = Scan { origin: lo, pitch: [1.0; 2], nx: 0, ny: 0, seen: Vec::new(), chains: Vec::new(), tangent_chains: Vec::new(), tilted_faces: Vec::new() };
        let view = View {
            cam: Camera::FRONT,
            lo,
            hi,
            cut: None,
            h: 1.0,
            curves,
            tangents: Vec::new(),
            rounds: Vec::new(),
            broken: Vec::new(),
            interrupted: Vec::new(),
            slots: Vec::new(),
            pockets: Vec::new(),
            notches: Vec::new(),
            posts: Vec::new(),
            half_bores: Vec::new(),
            off_axes: Vec::new(),
            scan,
        };
        Placed { name: "front".into(), scale, origin: [100.0, 100.0], view }
    }

    #[test]
    fn split_arcs_on_one_circle_merge_and_like_radii_group() {
        let vis = |prim| Curve { prim, visible: true, part: 0 };
        // Two R6 corners, one split into two 45-degree pieces, plus one full 360-degree split circle (excluded).
        let curves = vec![
            vis(Prim::Arc { c: [10.0, 10.0], r: 6.0, a0: 0.0, a1: std::f64::consts::FRAC_PI_4 }),
            vis(Prim::Arc { c: [10.0, 10.0], r: 6.0, a0: std::f64::consts::FRAC_PI_4, a1: std::f64::consts::FRAC_PI_2 }),
            vis(Prim::Arc { c: [-10.0, 10.0], r: 6.0005, a0: std::f64::consts::FRAC_PI_2, a1: std::f64::consts::PI }),
            // Split full circle (two 180-deg halves): must be dropped, not called out as a radius.
            vis(Prim::Arc { c: [0.0, 0.0], r: 5.0, a0: 0.0, a1: std::f64::consts::PI }),
            vis(Prim::Arc { c: [0.0, 0.0], r: 5.0, a0: std::f64::consts::PI, a1: TAU }),
        ];
        let p = dummy_placed(curves, [-20.0, -20.0], [20.0, 20.0], 1.0);
        let arcs = extract_arcs(&p, 40.0, &[], |_, _, _| false);
        assert_eq!(arcs.len(), 2, "split arc merged, split full circle dropped: {arcs:?}");
        let groups = group_arcs(arcs, &Precision::default());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 2);
    }

    #[test]
    fn chamfers_are_detected_and_giant_diagonals_are_rejected() {
        let vis = |a: P, b: P| Curve { prim: Prim::Line { a, b }, visible: true, part: 0 };
        // 40 x 20 rectangle with two 2x45 deg top chamfers.
        let curves = vec![
            vis([-20.0, 0.0], [20.0, 0.0]),
            vis([20.0, 0.0], [20.0, 18.0]),
            vis([20.0, 18.0], [18.0, 20.0]),
            vis([18.0, 20.0], [-18.0, 20.0]),
            vis([-18.0, 20.0], [-20.0, 18.0]),
            vis([-20.0, 18.0], [-20.0, 0.0]),
        ];
        let p = dummy_placed(curves, [-20.0, 0.0], [20.0, 20.0], 1.0);
        let chs = extract_chamfers(&p, 40.0);
        assert_eq!(chs.len(), 2, "{chs:?}");
        let groups = group_chamfers(chs);
        assert_eq!(groups.len(), 1);
        assert_eq!(ChamferFeature::label(&groups[0], false), "2\u{d7} C2");
        assert_eq!(ChamferFeature::label(&groups[0], true), "C2");

        // A right triangle with a giant 20x20 hypotenuse is NOT a chamfer.
        let tri = vec![vis([0.0, 0.0], [20.0, 0.0]), vis([20.0, 0.0], [0.0, 20.0]), vis([0.0, 20.0], [0.0, 0.0])];
        let pt = dummy_placed(tri, [0.0, 0.0], [20.0, 20.0], 1.0);
        assert!(extract_chamfers(&pt, 20.0).is_empty());

        // Non-45 deg bevel: 4 mm along x by 2.3094 mm along y (~30 deg).
        let dy = 4.0 * 30.0_f64.to_radians().tan();
        let non45 = vec![
            vis([0.0, 0.0], [40.0, 0.0]),
            vis([40.0, 0.0], [40.0, 20.0 - dy]),
            vis([40.0, 20.0 - dy], [36.0, 20.0]),
            vis([36.0, 20.0], [0.0, 20.0]),
            vis([0.0, 20.0], [0.0, 0.0]),
        ];
        let p30 = dummy_placed(non45, [0.0, 0.0], [40.0, 20.0], 1.0);
        let ch30 = extract_chamfers(&p30, 40.0);
        assert_eq!(ch30.len(), 1, "{ch30:?}");
        assert_eq!(ChamferFeature::label(&ch30, false), "4 \u{d7} 30\u{b0}");
    }
}
