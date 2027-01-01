//! A short free slide can be play between stops. For a shaft or a loaded support, prove a
//! way out of the whole assembly, taking its collars along. Proof asks just this question,
//! without searching every contact face for missing screws.
use super::*;
use crate::spatial::free_directions::{DEFAULT_EXIT_MARGIN_MM, exit_travel, names, union_aabb};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LoadedRetention {
    pub checked: usize,
    pub findings: Vec<Escape>,
    pub not_checked: Vec<String>,
    /// Outside the loaded check. The full retention check examines ordinary parts separately.
    #[serde(default)]
    pub skipped: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Escape {
    pub code: String,
    pub part: String,
    pub direction_label: String,
    pub direction: V3,
    pub travel_mm: f64,
    pub detail: String,
}

/// Sample a section in a bore's frame. A nearby end face or a smaller concentric pin is
/// not a shaft of this bore. Sample inside and outside the journal at two axial stations.
fn journal(scene: &AssemblyScene, frame: &RigidTransform, k: usize, radius: f64, z: f64) -> bool {
    let gap = SEAT_GAP_MM.min(radius * 0.1);
    [-gap, gap].into_iter().all(|dz| {
        (0..16).all(|i| {
            let (s, c) = (std::f64::consts::TAU * i as f64 / 16.0).sin_cos();
            let inside = |r| solid_at(scene, k, frame.apply_point([r * c, r * s, z + dz]));
            inside(radius - gap) && !inside(radius + gap)
        })
    })
}

/// Which fittings are installed on a shaft and which fits could not be judged.
/// A catalog unit can have two half-shells and its own screws. Use their union
/// to measure the installed bore, even when a parameter changed the stock size.
#[derive(Default)]
pub(super) struct Fittings {
    pub bonds: Vec<(usize, usize)>,
    pub uncertain: Vec<(usize, usize)>,
}

pub(super) fn shaft_bonds(scene: &AssemblyScene) -> Fittings {
    use crate::scene::ShaftHold;
    let mut fittings = Fittings::default();
    let mut sections = vec![None; scene.shapes.len()];
    let assemblies = bought_units(scene, true);
    let mut seen = vec![false; scene.parts.len()];
    for p in &scene.parts {
        if let Some(hold) = p.shaft_hold.filter(|_| !seen[p.id]) {
            let unit: Vec<_> = assemblies.iter().find(|ids| ids.contains(&p.id)).map_or_else(|| vec![p], |ids| ids.iter().map(|&i| &scene.parts[i]).collect());
            for m in &unit {
                seen[m.id] = true;
            }
            let contains = |w| unit.iter().any(|m| solid_at(scene, m.id, w));
            for q in &scene.parts {
                if q.id == p.id
                    || q.shaft_hold.is_some()
                    || q.is_fastener()
                    || q.flexible_cable
                    || p.same_unit(q)
                    || !unit.iter().any(|m| m.world_aabb.intersect(&q.world_aabb).is_some())
                {
                    continue;
                }
                let Some((local, radii)) = sections[q.shape_id].get_or_insert_with(|| scene.shapes[q.shape_id].shaft_section(&scene.ctx)) else {
                    continue;
                };
                let r = radii.iter().copied().fold(f64::INFINITY, f64::min);
                let frame = q.pose.compose(local);
                let project = |m: &&crate::scene::PlacedPart| frame.inverse().compose(&m.pose).apply_aabb(&scene.shapes[m.shape_id].local_aabb);
                let b = unit.iter().map(project).fold(Aabb::empty(), |a, b| a.union(&b));
                if b.lo[0] > -r || b.hi[0] < r || b.lo[1] > -r || b.hi[1] < r {
                    continue;
                }
                let gap = SEAT_GAP_MM.min(r * 0.1);
                let mut engaged = false;
                let mut near = false;
                for j in 0..9 {
                    let z = b.lo[2] + (b.hi[2] - b.lo[2]) * (j as f64 + 0.5) / 9.;
                    let count = |radius| ring(&frame, radius, z).filter(|&w| contains(w)).count();
                    if hold == ShaftHold::Ring {
                        // A ring stops a shaft only in a groove. Require ring metal
                        // inside the stock radius, between two real shaft shoulders.
                        let inside = r - gap * 0.5;
                        let depth = (b.hi[2] - b.lo[2]).max(gap);
                        let seats = ring(&frame, inside, z)
                            .filter(|&w| contains(w) && !solid_at(scene, q.id, w) && [-depth, depth].iter().all(|&dz| solid_at(scene, q.id, add(w, frame.apply_vec([0., 0., dz])))))
                            .count();
                        if seats >= 3 {
                            engaged = true;
                            break;
                        }
                        near |= count(inside) > 0;
                    } else {
                        // Compare both contours, including flats. A lone jaw is not a clamp.
                        let mut hits = 0;
                        let mut mismatch = false;
                        for (i, &radius) in radii.iter().enumerate() {
                            let (sn, c) = (std::f64::consts::TAU * i as f64 / radii.len() as f64).sin_cos();
                            let at = |r| frame.apply_point([r * c, r * sn, z]);
                            let (a, b) = (at(radius - gap), at(radius + gap));
                            if !solid_at(scene, q.id, a) || solid_at(scene, q.id, b) {
                                mismatch = true;
                                continue;
                            }
                            mismatch |= contains(a);
                            hits += usize::from(contains(b));
                        }
                        near |= hits >= 2 || mismatch && count(r + gap) > 0 && ring(&frame, r * 0.5, z).any(|w| solid_at(scene, q.id, w));
                        if hold == ShaftHold::Clamp && hits > radii.len() / 2 + 1 && !mismatch {
                            engaged = true;
                            break;
                        }
                    }
                }
                if engaged {
                    fittings.bonds.extend(unit.iter().map(|m| (m.id, q.id)));
                } else if near {
                    // Name the same shell even if the assembly lists its screw first.
                    let shell = unit.iter().min_by_key(|m| (m.is_fastener(), &m.name)).unwrap();
                    fittings.uncertain.push((shell.id, q.id));
                }
            }
        }
        if let Some(spec) = p.bearing {
            // A press fit can be a few microns, below the sweep tolerance. Require both
            // a declared contact and material outside the nominal bore all the way round.
            for q in &scene.parts {
                let r = spec.bore_diameter_mm * 0.5;
                if scene.swept_contact_pair(p.id, q.id).is_some() && journal(scene, &p.pose, q.id, r, 0.) && ring(&p.pose, r + 1e-6, 0.).all(|at| solid_at(scene, q.id, at)) {
                    fittings.bonds.push((p.id, q.id));
                }
            }
        }
    }
    fittings
}

pub(super) fn split_bonds(scene: &AssemblyScene, captures: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut bonds = Vec::new();
    let mut sections = vec![None; scene.shapes.len()];
    let mounts = std::cell::LazyCell::new(|| components(scene.parts.len(), heat_set_bonds(scene).into_iter().chain(scene.holds.iter().map(|&(a, b, _)| (a, b)))));
    for &(s, h) in captures {
        let screw = &scene.parts[s];
        let Some(joint) = scene.screw(s) else { continue };
        let Some(thread) = joint.thread else { continue };
        if !joint.profile.is_headed && !joint.profile.is_countersunk {
            // The tip pushes the work one way and the thread pushes back the
            // other way. Both reactions must end in one body. A nut can bear
            // against its pocket, or an insert can be fixed in its housing.
            let tip = |dz| screw.pose.apply_point([0., 0., joint.profile.z_tip + dz]);
            let push = screw.pose.apply_vec([0., 0., -1.]);
            for q in &scene.parts {
                if q.id == h
                    || q.is_fastener()
                    || q.world_aabb.gap_down(&screw.world_aabb) > SEAT_GAP_MM
                    || !solid_at(scene, q.id, tip(-SEAT_GAP_MM))
                    || solid_at(scene, q.id, tip(SEAT_GAP_MM))
                {
                    continue;
                }
                // A screw can take up running clearance. Look for both stops
                // within one turn, without treating a distant wall as a jaw.
                for jaw in &scene.parts {
                    if jaw.id != q.id
                        && !jaw.is_fastener()
                        && (mounts[h] == mounts[jaw.id] || (scene.parts[h].receiver_kind.is_some() && blocked_at(scene, h, jaw.id, scale(push, -1.), joint.profile.p)))
                        && blocked_at(scene, q.id, jaw.id, push, joint.profile.p)
                    {
                        bonds.extend([(h, jaw.id), (jaw.id, q.id)]);
                    }
                }
            }
            continue;
        }
        // A split bore has an opening, with material on both cheeks. Only a
        // screw engaged across that split makes the bore a clamp.
        let housing = &scene.parts[h];
        for q in &scene.parts {
            if q.id == h || q.is_fastener() || q.flexible_cable || housing.world_aabb.gap_down(&q.world_aabb) > SEAT_GAP_MM {
                continue;
            }
            let Some((local, r)) = *sections[q.shape_id].get_or_insert_with(|| scene.shapes[q.shape_id].round_section(&scene.ctx, SEAT_GAP_MM)) else { continue };
            let frame = q.pose.compose(&local);
            let u = frame.inv_apply_vec(screw.pose.apply_vec([0., 0., 1.]));
            if u[2].abs() > 1e-6 {
                continue;
            }
            let head = frame.inv_apply_point(screw.pose.t);
            let z = -dot(head, u);
            if z <= thread.engaged_z.1 || z >= 0. {
                continue;
            }
            let [x, y, at] = add(head, scale(u, z));
            let Some(side) = unit([x, y, 0.]) else { continue };
            if x.hypot(y) <= r || !journal(scene, &frame, q.id, r, at) {
                continue;
            }
            let cheek = |v| {
                let w = frame.apply_point(add([0., 0., at], scale(v, r + SEAT_GAP_MM)));
                solid_at(scene, h, w) || solid_at(scene, thread.part, w)
            };
            // Both jaws must wrap past the centre. The hinge can have a relief
            // cut behind the bore, so the back centre itself may be air.
            let wraps = |jaw| cheek(jaw) && [1., -1.].into_iter().all(|sign| cheek(scale(add(jaw, scale(side, sign)), std::f64::consts::FRAC_1_SQRT_2)));
            // A backed-off screw can still engage the tapped cheek. Follow the
            // stack from under its head (possibly through washers) to the other jaw.
            let seated = || {
                let mut face = 0.;
                for layer in scene.layers(s).unwrap_or_default() {
                    if face - layer.top > TOUCH_MM || layer.top <= z {
                        return false;
                    }
                    if layer.part == h {
                        return true;
                    }
                    face = layer.bottom;
                }
                false
            };
            if !cheek(side) && wraps(u) && wraps(scale(u, -1.)) && seated() {
                bonds.extend([(h, q.id), (thread.part, q.id)]);
            }
        }
    }
    bonds
}

fn ring(frame: &RigidTransform, r: f64, at: f64) -> impl Iterator<Item = V3> {
    (0..16).map(move |j| {
        let (s, c) = (std::f64::consts::TAU * j as f64 / 16.0).sin_cos();
        frame.apply_point([r * c, r * s, at])
    })
}

/// A guide must run through a moving link. Stationary holes alone are also found
/// around spacers and bolts. Check for a running fit in the actual material.
fn guide(scene: &AssemblyScene, k: usize, bearing: Option<(V3, String)>, open: &mut Vec<String>) -> Result<Option<(V3, String)>, ()> {
    let p = &scene.parts[k];
    let near = || {
        scene
            .parts
            .iter()
            .filter(|q| q.id != k && !q.is_fastener() && q.shaft_hold.is_none() && !q.flexible_cable && !p.same_unit(q) && p.world_aabb.gap_down(&q.world_aabb) <= SEAT_GAP_MM)
    };
    if bearing.is_none() && !near().any(|q| q.is_moving || q.ranged_pose || q.adjustable_angle) {
        return Ok(None);
    }
    let sh = &scene.shapes[p.shape_id];
    let Some((local, r)) = sh.round_section(&scene.ctx, SEAT_GAP_MM) else { return Ok(bearing) };
    let frame = p.pose.compose(&local);
    let b = local.inverse().apply_aabb(&sh.local_aabb);
    let mut bores = 0;
    let mut link = None;
    let mut fitted = Vec::new();
    let mut neighbours = near().filter(|q| q.bearing.is_none()).collect::<Vec<_>>();
    neighbours.sort_by_key(|q| (q.is_moving, &q.name));
    for q in neighbours {
        let a = frame.inverse().apply_aabb(&q.world_aabb);
        let (lo, hi) = (a.lo[2].max(b.lo[2]), a.hi[2].min(b.hi[2]));
        if hi <= lo {
            continue;
        }
        // A clevis can have two ears with a gap in the middle.
        for j in 0..8 {
            let at = lo + (hi - lo) * (j as f64 + 0.5) / 8.0;
            if !ring(&frame, r + SEAT_GAP_MM, at).all(|w| solid_at(scene, q.id, w)) || !journal(scene, &frame, k, r, at) {
                continue;
            }
            bores += 1;
            // At the resolution of round_section's bisection a line-to-line fit
            // could be a press fit. It is not evidence of a running clearance.
            if ring(&frame, r, at).all(|w| solid_at(scene, q.id, w)) {
                fitted.push(q.name.as_str());
            } else if (q.is_moving || q.ranged_pose || q.adjustable_angle) && ring(&frame, r, at).all(|w| !solid_at(scene, q.id, w)) {
                link = Some(q);
            }
            break;
        }
    }
    // A parameter can set a static assembly angle. With only one such bore
    // require a through pin, not a plug ending at the face of the rotating part.
    if bearing.is_none()
        && let Some(q) = link
        && !q.is_moving
    {
        let bounds = frame.inverse().compose(&q.pose).apply_aabb(&scene.shapes[q.shape_id].local_aabb);
        let through = [bounds.lo[2], bounds.hi[2]].into_iter().all(|z| journal(scene, &frame, k, r, z));
        if bores == 1 && !through || crate::attachment::captures(scene, true).iter().any(|&(_, m)| m == q.id) {
            open.push(format!("{}: cannot tell if {} turns on it", p.name, q.name));
            return Err(());
        }
    }
    let duty = bearing.or_else(|| link.map(|q| (frame.apply_vec([0., 0., 1.]), format!("guides {}", q.name))));
    if let Some((_, why)) = &duty
        && !fitted.is_empty()
    {
        open.push(format!("{} {why}. Check the fit in {}", p.name, fitted.join(", ")));
        return Err(());
    }
    Ok(duty)
}

/// A witness inside both solids at an intermediate pose rules out that
/// straight exit. Missing a witness always falls through to the swept proof.
fn blocked_nearby(scene: &AssemblyScene, m: usize, o: usize, direction: V3) -> bool {
    [DEFAULT_LIFT_MM, SLIDE_MM].into_iter().any(|distance| blocked_at(scene, m, o, direction, distance))
}

fn blocked_at(scene: &AssemblyScene, m: usize, o: usize, direction: V3, distance: f64) -> bool {
    let (p, q) = (&scene.parts[m], &scene.parts[o]);
    let pose = RigidTransform::from_translation(scale(direction, distance)).compose(&p.pose);
    p.world_aabb.gap_down(&q.world_aabb) <= distance
        && pair_query(&scene.shapes[p.shape_id], &pose, &scene.shapes[q.shape_id], &q.pose, &scene.ctx, &NarrowphaseOptions { precision: PrecisionPreset::Draft, max_dist_mm: 0. })
            .is_penetrating
}

pub fn check_loaded_retention(scene: &AssemblyScene) -> Result<LoadedRetention, String> {
    with_fittings(scene, shaft_bonds(scene))
}

pub(super) fn with_fittings(scene: &AssemblyScene, fittings: Fittings) -> Result<LoadedRetention, String> {
    let parts = &scene.parts;
    let mut out = LoadedRetention::default();
    for (why, mut names) in [
        ("fasteners are not lifted separately", parts.iter().filter(|p| p.is_fastener()).map(|p| p.name.as_str()).collect::<Vec<_>>()),
        (
            "fittings and bearings checked with their shafts, not lifted separately here",
            parts.iter().filter(|p| !p.loaded && (p.shaft_hold.is_some() || p.bearing.is_some())).map(|p| p.name.as_str()).collect(),
        ),
        ("reference parts are not lifted", parts.iter().filter(|p| p.role == PartRole::Reference).map(|p| p.name.as_str()).collect()),
        ("flexible parts and ties are not lifted as rigid bodies", parts.iter().filter(|p| p.flexible_cable || p.tie).map(|p| p.name.as_str()).collect()),
        ("held as stated, strength not judged", parts.iter().filter(|p| p.adhesive).map(|p| p.name.as_str()).collect()),
        ("no proven bounds", parts.iter().filter(|p| !scene.shapes[p.shape_id].bounds_proven).map(|p| p.name.as_str()).collect()),
    ] {
        if !names.is_empty() {
            names.sort_unstable();
            out.skipped.push(format!("{}: {why}", names.join(", ")));
        }
    }
    let Fittings { mut bonds, uncertain } = fittings;
    // An uncertain pulley fit matters to this verdict only when that fit
    // could stop a loaded group. Still name all the others in the scope.
    let mut unresolved = vec![false; parts.len()];
    let mut bought = unit_bonds(scene);
    bought.extend(piece_bonds(scene));
    let units = components(parts.len(), bought.iter().copied());
    let mut names_by_unit = std::collections::BTreeMap::<_, Vec<_>>::new();
    for p in parts {
        names_by_unit.entry(units[p.id]).or_default().push(p.name.as_str());
    }
    for mut names in names_by_unit.into_values().filter(|v| v.len() > 1) {
        names.sort_unstable();
        out.skipped.push(format!("taken as one bought unit: {}", names.join(", ")));
    }
    bonds.extend(bought);
    for (a, b, how) in &scene.holds {
        let (p, q) = (&parts[*a], &parts[*b]);
        out.skipped.push(format!("{} and {}: {} held as stated, strength not judged", p.name, q.name, how.kind));
        bonds.push((*a, *b));
    }
    bonds.extend(bearing_bonds(scene));
    let fixed = components(parts.len(), bonds.iter().copied());
    // Ask about screw stacks only when there is a load to check. Air in a split
    // is deliberate, so look for a seated clamp before discarding loose stacks.
    let groups = std::cell::LazyCell::new(|| {
        let captures = crate::attachment::captures(scene, true);
        let loose = crate::attachment::loose(scene, TOUCH_MM);
        bonds.extend(split_bonds(scene, &captures));
        bonds.extend(captures.into_iter().filter(|b| !loose.contains(b)));
        bonds.extend(heat_set_bonds(scene));
        components(parts.len(), bonds)
    });
    let bounded = |k: usize| scene.shapes[parts[k].shape_id].bounds_proven;
    let zones = ThreadZones::new(scene);
    let swept = swept_options(&FreeDirectionsOptions::default(), scene.ctx.t);
    let mut tried = Vec::new();
    let mut axial = Vec::new();
    let mut unstated = Vec::new();
    // Keep the representative of a bonded group stable under declaration reordering.
    let mut ordered = parts.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|p| &p.name);
    for p in &ordered {
        let k = p.id;
        if p.role == PartRole::Reference
            || p.is_fastener()
            || p.flexible_cable
            || p.tie
            || p.adhesive
            || !p.loaded && (p.shaft_hold.is_some() || p.bearing.is_some())
            || !bounded(k)
        {
            continue;
        }
        let bearing = ordered.iter().find_map(|q| {
            let spec = q.bearing?;
            (fixed[k] != fixed[q.id] && p.world_aabb.intersect(&q.world_aabb).is_some() && journal(scene, &q.pose, k, 0.5 * spec.bore_diameter_mm, 0.))
                .then(|| (q.pose.apply_vec([0., 0., 1.]), format!("seats {}", q.name)))
        });
        let Ok(journal) = guide(scene, k, bearing, &mut out.not_checked) else { continue };
        if journal.is_none() && !p.loaded {
            unstated.push(p.name.as_str());
            continue;
        }
        if journal.is_some() {
            axial.push(p.name.as_str());
        }
        // A shoulder trapped directly by the bearing housings cannot pass
        // them. Avoid resolving every distant thread on a large machine.
        if let Some((axis, _)) = &journal
            && !uncertain.iter().any(|&(_, shaft)| fixed[k] == fixed[shaft])
        {
            let seats = parts.iter().filter(|q| q.bearing.is_some() && fixed[k] != fixed[q.id]).map(|q| fixed[q.id]).collect::<Vec<_>>();
            if [*axis, scale(*axis, -1.)].into_iter().all(|u| parts.iter().any(|q| seats.contains(&fixed[q.id]) && blocked_nearby(scene, k, q.id, u))) {
                out.checked += 1;
                continue;
            }
        }
        if tried.contains(&groups[k]) {
            continue;
        }
        let mut ways = Vec::new();
        directions(None, &mut ways);
        directions(Some(&p.pose), &mut ways);
        let shaft = journal.is_some();
        let (code, why) = if let Some((axis, why)) = journal {
            ways.retain(|(_, u)| dot(*u, axis).abs() > 1. - 1e-9);
            if ways.is_empty() {
                ways.extend([("bore +Z".into(), axis), ("bore -Z".into(), scale(axis, -1.))]);
            }
            ("retention_resting_shaft", why)
        } else {
            ("retention_resting_support", "carries a declared load".to_string())
        };
        tried.push(groups[k]);
        // An uncertain fit on this shaft could be its missing stop. A fit
        // elsewhere on the same chassis matters only if the chassis can move.
        let unknown_fit = |unresolved: &mut [bool], direct: bool| {
            let mut unknown = false;
            for &(_, shaft) in &uncertain {
                if groups[shaft] == groups[k] && (!direct || fixed[shaft] == fixed[k]) {
                    unresolved[shaft] = true;
                    unknown = true;
                }
            }
            unknown
        };
        if unknown_fit(&mut unresolved, true) {
            continue;
        }
        if parts.iter().any(|q| !bounded(q.id)) {
            out.not_checked.push(format!("{}: withdrawal needs bounds on every obstacle", p.name));
            continue;
        }
        let members = || parts.iter().filter(|q| groups[q.id] == groups[k]);
        if members().any(|q| q.role == PartRole::Reference) {
            out.skipped.push(format!("{}: attached to a reference part", p.name));
            continue;
        }
        // A bearing meeting its own journal is the load, not the support
        // the housing would fall off. Test the shaft side of that joint once.
        let mut touches = Vec::new();
        let mut pairs = Vec::new();
        for q in parts.iter().filter(|q| groups[q.id] != groups[k] && q.role != PartRole::Reference) {
            if let Some(m) = members()
                .filter(|m| m.bearing.is_none() || shaft)
                .find(|m| m.world_aabb.gap_down(&q.world_aabb) <= TOUCH_MM && contact_at_rest(scene, m.id, q.id, PrecisionPreset::Draft).upper_bound_mm <= TOUCH_MM)
            {
                touches.push(q.id);
                pairs.push((m.id, q.id));
            }
        }
        if touches.is_empty() {
            out.skipped.push(format!("{}: no separate supporting part in contact", p.name));
            continue;
        }
        // A plate under a screwed clamp can slide tangentially in the model.
        // Its actual grip needs friction and preload, neither follows from a slide.
        if !shaft
            && crate::attachment::captures(scene, true).iter().any(|&(s, i)| {
                touches.contains(&i)
                    && scene.screw(s).and_then(|j| j.thread).is_some_and(|t| i != t.part && touches.contains(&t.part))
                    && scene.layers(s).is_some_and(|ls| ls.iter().any(|l| l.part == i && l.top.abs() <= TOUCH_MM))
            })
        {
            out.not_checked.push(format!("{}: possible clamping between fastened parts. Check preload", p.name));
            continue;
        }
        out.checked += 1;
        let mut open = false;
        // Only a static load that opposes every clear path seats the part.
        // A guide or journal needs a positive stop even on a vertical shaft.
        let stationary = |q: &crate::scene::PlacedPart| !q.is_moving && !q.ranged_pose && !q.deforms;
        let steady = touches.iter().all(|&i| stationary(&parts[i])) && members().all(stationary);
        let resists = |u: V3| -> Option<bool> {
            if shaft || !steady {
                return Some(false);
            }
            // A side load taken by the walls neither lifts the part nor
            // cancels its weight. A declared pull along the exit can lift it.
            let mut opposed = false;
            let mut assists = false;
            for m in members().filter(|m| m.loaded) {
                let forces = m.forces.as_ref()?;
                let gravity = [[0., 0., -1.]];
                for &f in if forces.is_empty() { &gravity[..] } else { forces.as_slice() } {
                    let along = dot(unit(f)?, u);
                    assists |= along > 1e-9;
                    opposed |= along < -1e-9;
                }
            }
            Some(opposed && !assists)
        };
        let mut unknown_load = false;
        let mut seated = false;
        let mut escaped = false;
        // Complex sliding contacts (e.g. rack teeth) can be expensive to
        // prove clear. Rule out blocked directions at the known contacts first.
        if !shaft {
            ways = ways.into_par_iter().filter(|&(_, u)| !pairs.iter().any(|&(m, o)| blocked_nearby(scene, m, o, u))).collect();
        }
        'ways: for (label, direction) in ways {
            let mut carrying = vec![groups[k]];
            loop {
                let (moving, obstacles): (Vec<_>, Vec<_>) = (0..parts.len()).partition(|&i| carrying.contains(&groups[i]));
                let travel_mm = exit_travel(&union_aabb(scene, &moving), &union_aabb(scene, &obstacles), direction, DEFAULT_EXIT_MARGIN_MM);
                let path = SweptPath::Linear { direction, travel_mm };
                let budget = Budget { decide: true, zones: false, ..Budget::full() };
                let result = check_swept_with_budget(scene, &names(scene, &moving), Some(&names(scene, &obstacles)), &path, &swept, budget, &zones)?;
                if result.passed {
                    if unknown_fit(&mut unresolved, false) {
                        out.not_checked.push(format!("{}: withdrawal depends on another fit in this group", p.name));
                        break 'ways;
                    }
                    match resists(direction) {
                        Some(true) => {
                            seated = true;
                            break;
                        }
                        None => {
                            unknown_load = true;
                            break;
                        }
                        Some(false) => {}
                    }
                    let detail = format!(
                        "{} {why} and slides clear by {travel_mm:.2} mm along {label} ({:.3}, {:.3}, {:.3}). Add a stop or fasten it.",
                        p.name, direction[0], direction[1], direction[2]
                    );
                    out.findings.push(Escape { code: code.into(), part: p.name.clone(), direction_label: label, direction, travel_mm, detail });
                    escaped = true;
                    break 'ways;
                }
                open |= result.status != "blocked";
                // A pin, ring or loose cover can leave with a shaft. Never take
                // its bearings or the link it guides along. Sweep the whole group
                // anew before reporting an escape.
                let Some(name) = result.blocked_by else { break };
                let g = groups[scene.name_to_index[&name]];
                if !shaft
                    || carrying.len() > MAX_HOOK_MERGES
                    || carrying.contains(&g)
                    || parts
                        .iter()
                        .filter(|q| groups[q.id] == g)
                        .any(|q| q.bearing.is_some() || q.role == PartRole::Reference || q.is_moving || q.ranged_pose || q.adjustable_angle)
                    || !touches.iter().any(|&i| groups[i] != g && !carrying.contains(&groups[i]))
                {
                    break;
                }
                carrying.push(g);
            }
        }
        if !escaped && (open || !shaft) {
            let why = if unknown_load {
                "may be held down by its load. Load direction not judged"
            } else if open {
                "could not settle every withdrawal direction. Only straight moves at this pose tried"
            } else if seated {
                "held down by its load along the straight moves tried. Check the load direction and other poses"
            } else {
                "only straight lifts in sampled directions checked. Turns, other angles, multiple moves and other poses not checked"
            };
            let reasons = if open || unknown_load { &mut out.not_checked } else { &mut out.skipped };
            reasons.push(format!("{}: {why}", p.name));
        }
    }
    for (h, q) in uncertain {
        let reasons = if unresolved[q] { &mut out.not_checked } else { &mut out.skipped };
        reasons.push(format!("{}: cannot judge the fit in {}", parts[q].name, parts[h].name));
    }
    if !axial.is_empty() {
        out.skipped.push(format!(
            "{}: only straight axial moves considered at this pose. Withdrawal with bearings or moving guides, turns, other directions, multiple moves and other poses not checked",
            axial.join(", ")
        ));
    }
    if !unstated.is_empty() {
        out.skipped.push(format!("{}: no load or moving guide identified. Withdrawal not checked", unstated.join(", ")));
    }
    out.skipped.sort_unstable();
    out.not_checked.sort_unstable();
    Ok(out)
}
