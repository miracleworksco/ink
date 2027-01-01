//! The features' notes on the sheet: the clocking of bolt circles, and the callouts of holes,
//! slots and pockets, each led out of its view by the shortest leader that finds room.

use super::callouts::{Callout, Clear};
use super::{Composer, Placed, edge_dist};
use crate::features::{CutoutProfile, Hole, Pocket, Slot};
use crate::geom::*;

/// The lengths a feature's leader is tried at, shortest first.
const REACH: [f64; 12] = [8.0, 11.0, 15.0, 20.0, 26.0, 33.0, 41.0, 50.0, 62.0, 76.0, 92.0, 110.0];

/// Coarse-to-medium angle offsets (degrees from `aim`), balanced around the nearest exit.
const COARSE_ANGLES: [f64; 18] = [0.0, 20.0, -20.0, 40.0, -40.0, 60.0, -60.0, 80.0, -80.0, 100.0, -100.0, 120.0, -120.0, 140.0, -140.0, 160.0, -160.0, 180.0];

/// The way out of a view's box (`rect`) from sheet point `p` by its nearest edge, leaning up.
pub(super) fn aim_out((lo, hi): (P, P), p: P) -> P {
    let out = [(p[0] - lo[0], [-1.0, -0.6]), (hi[0] - p[0], [1.0, -0.6]), (p[1] - lo[1], [0.6, -1.0]), (hi[1] - p[1], [0.6, 1.0])];
    unit(out.iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1)
}

/// Select diverse boundary candidates from a multi-instance feature group: the closest instance
/// to each of the four view edges plus up to four nearest any edge, deduplicated and ordered
/// nearest-to-edge first. Keeps large vent grids fast while letting leaders exit the cleanest side.
pub(super) fn boundary_candidates<T>(items: &[T], rect: (P, P), pos: impl Fn(&T) -> P) -> Vec<usize> {
    if items.len() <= 8 {
        let mut idx: Vec<usize> = (0..items.len()).collect();
        idx.sort_by(|&a, &b| edge_dist(rect, pos(&items[a])).total_cmp(&edge_dist(rect, pos(&items[b]))));
        return idx;
    }
    let (lo, hi) = rect;
    let mut picked: Vec<usize> = Vec::with_capacity(8);
    let mut add_min = |score: &dyn Fn(P) -> f64| {
        if let Some(i) = (0..items.len()).min_by(|&a, &b| score(pos(&items[a])).total_cmp(&score(pos(&items[b]))))
            && !picked.contains(&i)
        {
            picked.push(i);
        }
    };
    add_min(&|p| p[0] - lo[0]);
    add_min(&|p| hi[0] - p[0]);
    add_min(&|p| p[1] - lo[1]);
    add_min(&|p| hi[1] - p[1]);
    let mut by_edge: Vec<usize> = (0..items.len()).collect();
    by_edge.sort_by(|&a, &b| edge_dist(rect, pos(&items[a])).total_cmp(&edge_dist(rect, pos(&items[b]))));
    for i in by_edge {
        if picked.len() >= 8 {
            break;
        }
        if !picked.contains(&i) {
            picked.push(i);
        }
    }
    picked.sort_by(|&a, &b| edge_dist(rect, pos(&items[a])).total_cmp(&edge_dist(rect, pos(&items[b]))));
    picked
}

// A leader to a nested or intersecting rim is easy to trace to the wrong
// centre, even when both centres already have ordinate dimensions.
// A tilted cut needs the projected coordinates of its actual entry rim.
fn needs_centre(name: &str, hole: &Hole, holes: &[(String, Hole)]) -> bool {
    hole.wall.is_some()
        && hole.grid.is_none()
        && hole.bolt_circle.is_none()
        && (hole.axis.is_some()
            || holes.iter().any(|(other, h)| {
                other == name
                    && h.wall != hole.wall
                    && hole.at.iter().any(|p| {
                        h.at.iter().any(|q| {
                            let d = dist(*p, *q);
                            d > 1e-5 && d < 0.5 * (hole.max_diameter() + h.max_diameter())
                        })
                    })
            }))
}

pub(super) fn has_leader_coordinates(holes: &[(String, Hole)]) -> bool {
    holes.iter().any(|(name, hole)| needs_centre(name, hole, holes))
}

impl Composer {
    /// A callout led out from the best candidate instance in a feature group: shortest leader
    /// first, preferring routes that cross zero dimension/extension lines (`Clear::All`), then
    /// routes that cross zero leaders/holes (`Clear::Strict`, including a fine 1-degree search),
    /// and only then relaxing to `Clear::TextOnly` or a detour.
    pub(super) fn lead_out_many(&mut self, candidates: &[(P, impl Fn(P) -> Option<P>)], lines: &[String]) -> Result<(), String> {
        let lines: Vec<String> = lines.iter().map(|l| super::fitted(&self.precision.fits, l)).collect();
        let note = Callout::new(&lines);
        let mut try_angle = |reach, angle, clear| {
            candidates.iter().any(|(aim, tip)| {
                let way = turned(*aim, angle);
                tip(way).is_some_and(|p| self.callout_along(p, way, reach, note, clear))
            })
        };
        // Cap the first pass at 50 mm so a short route crossing an extension line beats a
        // giant cross-sheet leader. Then search narrow gaps between ordinates one degree apart.
        for (reaches, clear) in [(&REACH[..8], Clear::All), (&REACH[..], Clear::Strict)] {
            for &reach in reaches {
                if COARSE_ANGLES.iter().any(|&angle| try_angle(reach, angle, clear)) {
                    return Ok(());
                }
            }
        }
        for reach in REACH {
            for k in 0..180 {
                if [1.0, -1.0].into_iter().any(|sign| try_angle(reach, sign * k as f64, Clear::Strict)) {
                    return Ok(());
                }
            }
        }
        // Relax leader/rim clearance, but even a fixed-tip detour needs a real landing.
        let (aim, tip) = &candidates[0];
        let mut fallback = None;
        for reach in REACH {
            for k in 0..360 * 4 {
                let way = turned(*aim, k as f64 / 4.0);
                let Some(p) = tip(way) else { continue };
                fallback.get_or_insert((p, way));
                if self.callout_along(p, way, reach, note, Clear::TextOnly) {
                    return Ok(());
                }
            }
        }
        let (p, way) = fallback.ok_or("no rim for feature leader")?;
        self.callout(p, way, note)
    }

    /// The clocking of each clocked bolt circle (`called`), from its cardinal axis to its
    /// reference hole: placed before the hole callouts so their leaders route round the angle.
    pub(super) fn bolt_circle_angles(&mut self, views: &[Placed], called: &[(String, Hole)], ext: f64, s: f64) {
        let mut clocked_done: Vec<(&str, P, f64)> = Vec::new();
        for (name, hole) in called {
            let Some(bc) = hole.bolt_circle else { continue };
            let Some(label) = bc.clock_text() else { continue };
            if clocked_done.iter().any(|&(n, ctr, pcd)| n == name.as_str() && dist(ctr, bc.centre) <= 1e-4 * ext && (pcd - bc.pcd).abs() <= 1e-4 * ext) {
                continue;
            }
            let v = views.iter().find(|v| &v.name == name).unwrap();
            let centre_s = v.at(bc.centre);
            let r_bc = 0.5 * bc.pcd * s;
            // Sheet angles (y down): negate view angles and order so `0 < a1 - a0 < pi`.
            let mut a0 = -bc.ref_axis_angle;
            let mut a1 = -bc.ref_hole_angle;
            let diff = (a1 - a0 + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            if diff < 0.0 {
                a0 = a1;
                a1 = a0 - diff;
            } else {
                a1 = a0 + diff;
            }
            // Distance from `centre_s` to the view's bounding box along the bisector ray, so
            // the preferred arc sits cleanly outside the view silhouette.
            let (vlo, vhi) = v.rect();
            let mid_a = 0.5 * (a0 + a1);
            let u_mid = [mid_a.cos(), mid_a.sin()];
            let mut r_exit = f64::INFINITY;
            for k in 0..2 {
                if u_mid[k].abs() > 1e-6 {
                    let edge = if u_mid[k] > 0.0 { vhi[k] } else { vlo[k] };
                    let t = (edge - centre_s[k]) / u_mid[k];
                    if t > 0.0 {
                        r_exit = r_exit.min(t);
                    }
                }
            }
            let r_out = if r_exit.is_finite() { r_exit.max(r_bc) } else { r_bc };
            let outside =
                [r_out + 6.5, r_out + 11.5, r_out + 17.0, r_out + 23.0].into_iter().any(|r_arc| self.try_angular_dimension(centre_s, a0, a1, r_arc, [r_bc + 3.0; 2], &label, None));
            let placed = outside
                || [r_bc + 6.0, r_bc + 10.5, (0.65 * r_bc).max(5.0)].into_iter().any(|r_arc| self.try_angular_dimension(centre_s, a0, a1, r_arc, [r_bc + 1.5; 2], &label, Some(v)));
            if placed {
                clocked_done.push((name, bc.centre, bc.pcd));
            }
        }
    }

    /// The callouts of a part's holes, slots and pockets, each by the view it is lettered on.
    /// `all_holes` includes holes tabulated in a hole table so leaders for slots, pockets, and
    /// remaining holes stay clear of every hole rim on the sheet.
    pub(super) fn feature_callouts(
        &mut self,
        views: &[Placed],
        holes: &[(String, Hole)],
        all_holes: &[(String, Hole)],
        slots: &[(String, Slot)],
        pockets: &[(String, Pocket)],
        s: f64,
    ) -> Result<(), String> {
        let view = |name: &String| views.iter().find(|v| &v.name == name).unwrap();
        // Every called hole's rim (including hole-tabled holes), for leaders to keep clear of.
        for (name, hole) in all_holes {
            let v = view(name);
            let r = 0.5 * hole.mouth_diameter() * s;
            self.rims.extend(hole.at.iter().map(|p| (v.at(*p), r)));
        }
        // Hole callouts, trying boundary candidates in each group so the shortest clean leader wins.
        for (name, hole) in holes {
            let v = view(name);
            let rect = v.rect();
            let r = 0.5 * hole.mouth_diameter() * s;
            let rim = hole.rim;
            // One leader cannot tell which other identical rims take this cut
            // if the same diameter is also called on a different wall.
            let coords = needs_centre(name, hole, holes);
            let separate = coords
                || hole.at.len() > 1
                    && hole.grid.is_none()
                    && hole.bolt_circle.is_none()
                    && holes.iter().any(|(other, h)| other == name && h.wall != hole.wall && crate::features::same_size(h.mouth_diameter(), hole.mouth_diameter()));
            let picked = if separate { (0..hole.at.len()).collect() } else { boundary_candidates(&hole.at, rect, |p| v.at(*p)) };
            let candidates: Vec<_> = picked
                .into_iter()
                .map(|idx| {
                    let at = v.at(hole.at[idx]);
                    let tip = move |way: P| {
                        if let Some((ru, rv)) = rim {
                            let (su, sv) = ([ru[0], -ru[1]], [rv[0], -rv[1]]);
                            let det = su[0] * sv[1] - su[1] * sv[0];
                            if det.abs() > 1e-9 {
                                let cx = (way[0] * sv[1] - way[1] * sv[0]) / det;
                                let cy = (su[0] * way[1] - su[1] * way[0]) / det;
                                let l = cx.hypot(cy);
                                if l > 1e-9 {
                                    let (ux, uy) = (cx / l, cy / l);
                                    return Some(add(at, mul(add(mul(su, ux), mul(sv, uy)), r)));
                                }
                            }
                        }
                        Some(add(at, mul(way, r)))
                    };
                    (aim_out(rect, at), tip)
                })
                .collect();
            let lines = if separate {
                let mut one = hole.clone();
                one.at.truncate(1);
                one.callout()
            } else {
                hole.callout()
            };
            let mut lines = hole.shop_lines(lines);
            if let Some(span) = &hole.wall {
                if span == Hole::HOLD {
                    lines.push("HOLD - VERIFY WALL".into());
                } else if hole.axis.is_some() {
                    lines.push(format!("{} ALONG AXIS FROM {} SIDE", span, name.to_uppercase()));
                } else {
                    lines.push(format!("{} FROM {}", span, name.to_uppercase()));
                }
            }
            for (i, group) in candidates.chunks(if separate { 1 } else { candidates.len() }).enumerate() {
                if coords {
                    let [x, y] = sub(hole.at[i], v.view.lo);
                    lines.push(format!("(X{} Y{})", super::number(x, 2), super::number(y, 2)));
                }
                self.lead_out_many(group, &lines)?;
                if coords {
                    lines.pop();
                }
            }
        }

        // Slot callouts, aiming out from boundary candidate slots.
        for (name, slot) in slots {
            let v = view(name);
            let rect = v.rect();
            let picked = boundary_candidates(&slot.items, rect, |item| v.at(item.centre()));
            let candidates: Vec<_> = picked
                .into_iter()
                .map(|idx| {
                    let item = &slot.items[idx];
                    let (p1, p2) = (v.at(item.c1), v.at(item.c2));
                    let near_end = if edge_dist(rect, p1) <= edge_dist(rect, p2) { p1 } else { p2 };
                    let rs = item.r * s;
                    // Pick whichever end arc faces `way` so the arrow tip always lands on an actual rim arc.
                    let tip = move |way: P| {
                        let end = if dot(way, sub(p1, p2)) >= 0.0 { p1 } else { p2 };
                        Some(add(end, mul(way, rs)))
                    };
                    (aim_out(rect, near_end), tip)
                })
                .collect();
            self.lead_out_many(&candidates, &slot.callout())?;
        }

        // Interior prismatic pocket and circular-derived panel cutout callouts.
        for (name, pocket) in pockets {
            let v = view(name);
            let rect = v.rect();
            let picked = boundary_candidates(&pocket.items, rect, |item| v.at(item.centre));
            if let Some(prof) = pocket.profile {
                let r_model = 0.5 * prof.dia();
                let r = r_model * s;
                for item in &pocket.items {
                    self.rims.push((v.at(item.centre), r));
                }
                let candidates: Vec<_> = picked
                    .into_iter()
                    .map(|idx| {
                        let item = &pocket.items[idx];
                        let at = v.at(item.centre);
                        // Sheet-space vector toward flat/keyway (y flips between model and sheet).
                        let u_s = [item.u[0], -item.u[1]];
                        let tip = move |way: P| {
                            let along = dot(way, u_s);
                            let reach = match prof {
                                CutoutProfile::DFlat { across_flat, .. } if along > 0.0 => r.min((across_flat - r_model) * s / along),
                                CutoutProfile::DoubleD { across_flats, .. } => r.min(0.5 * across_flats * s / along.abs()),
                                // The nominal circle is air between the key walls. Leave half
                                // an arrowhead's width on paper clear of either corner, too.
                                CutoutProfile::Keyed { key_width, .. } if along > 0.0 && r * cross(way, u_s).abs() <= 0.5 * key_width * s + 0.5 => return None,
                                _ => r,
                            };
                            Some(add(at, mul(way, reach)))
                        };
                        (aim_out(rect, at), tip)
                    })
                    .collect();
                self.lead_out_many(&candidates, &pocket.callout())?;
                continue;
            }
            let mut walls: Vec<(P, P)> = Vec::new();
            for idx in picked {
                let item = &pocket.items[idx];
                let vp = perp(item.u);
                let wall_mids = [
                    add(item.centre, mul(item.u, 0.5 * item.length)),
                    sub(item.centre, mul(item.u, 0.5 * item.length)),
                    add(item.centre, mul(vp, 0.5 * item.width)),
                    sub(item.centre, mul(vp, 0.5 * item.width)),
                ];
                let centre_s = v.at(item.centre);
                walls.extend(wall_mids.into_iter().map(|w| (v.at(w), unit(sub(v.at(w), centre_s)))));
            }
            walls.sort_by(|a, b| edge_dist(rect, a.0).total_cmp(&edge_dist(rect, b.0)));
            let lines: Vec<String> = pocket.callout().iter().map(|l| super::fitted(&self.precision.fits, l)).collect();
            let note = Callout::new(&lines);
            let placed = [Clear::All, Clear::Strict].into_iter().any(|clear| {
                let max_r = if clear == Clear::All { 8 } else { 11 };
                REACH[..max_r].iter().any(|&reach| {
                    walls
                        .iter()
                        .any(|&(tip, normal)| [0.0f64, 30.0, -30.0, 60.0, -60.0].into_iter().any(|angle| self.callout_along(tip, turned(normal, angle), reach, note, clear)))
                })
            });
            if !placed {
                let (tip, normal) = walls[0];
                self.callout(tip, normal, note)?;
            }
        }
        Ok(())
    }
}
