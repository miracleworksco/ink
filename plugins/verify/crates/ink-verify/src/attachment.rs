//! Nominal joint evidence at the loaded pose. Placement identifies obligations, never
//! evidence. Contact masks and the proximity graph have no role in material tests.
mod fasteners;
mod held;

pub(crate) use fasteners::{captures, loose, threads};

use crate::rigid::RigidTransform;
use crate::scene::{AssemblyScene, CompiledXf, PlacedPart};
use ink_core::eval::Ctx;
use ink_lang::{Doc, Item};
use serde::Serialize;

pub(crate) struct Drive {
    shaft: usize,
    axis: usize,
    frame: RigidTransform,
    housing: Option<usize>,
    loads: Vec<usize>,
    holes: Vec<[f64; 3]>,
}

/// Resolve frame provenance while the language's placement links are still available.
/// An exported assembly frame carries its underlying instance path in Rest.
pub(crate) fn drives(doc: &Doc, items: &[Item], parts: &[PlacedPart], ctx: &Ctx) -> Vec<Drive> {
    let indices: rustc_hash::FxHashMap<_, _> = items.iter().enumerate().map(|(i, item)| (item.label.as_str(), i)).collect();
    let mut edges = Vec::new();
    for (i, item) in items.iter().enumerate() {
        for link in item.links.iter().rev() {
            for rest in &link.on {
                let mut parent = link.path.as_str();
                for _ in 0..=rest.up {
                    parent = parent.rsplit_once('/').map_or("", |(p, _)| p);
                }
                let target = format!("{parent}/{}", rest.path);
                if let Some(&j) = indices.get(target.as_str()) {
                    edges.push((i, j, link.joint.is_some()));
                }
            }
            if link.joint.is_some() {
                break;
            }
        }
    }
    let mut out = Vec::new();
    for (shaft, item) in items.iter().enumerate() {
        let Some(joint) = item.links.last().and_then(|l| l.joint.as_ref()).filter(|j| j.turn) else { continue };
        let housing = edges.iter().find(|&&(i, _, joint)| i == shaft && joint).map(|e| e.1);
        let loads: Vec<_> = edges.iter().filter_map(|&(i, j, joint)| (j == shaft && !joint && parts[i].fastener.is_none()).then_some(i)).collect();
        // Optional actuator clauses may have been discarded by the catalog-only registry.
        let rated = item.attrs.iter().any(|(k, _)| k == "ratings") || joint.clauses.iter().any(|c| c.head == "actuator");
        if !loads.is_empty() || rated || joint.speed_limits.is_some() {
            let holes = item
                .attrs
                .iter()
                .find_map(|(k, v)| match v {
                    ink_lang::Value::Data(d) if k == "spec" => tab_centres(&d.value()["geometry"]),
                    _ => None,
                })
                .unwrap_or_default();
            let below = CompiledXf::compile(&doc.g, &joint.below).eval(ctx);
            out.push(Drive { shaft, axis: joint.axis, frame: parts[shaft].pose.compose(&below.inverse()), housing, loads, holes });
        }
    }
    out
}

// Nominal symmetric mounting pattern in the housing frame. A record suggests
// probe locations only. Confirm an actual void and rim before reporting a vacancy.
fn tab_centres(g: &serde_json::Value) -> Option<Vec<[f64; 3]>> {
    let x = g["hole-spacing"].as_f64()? / 2.;
    let z = g["tab-thickness"].as_f64()? / 2.;
    let rows = match g["hole-rows"].as_u64()? {
        1 => vec![0.],
        2 => {
            let y = g["hole-row-spacing"].as_f64()? / 2.;
            vec![-y, y]
        }
        _ => return None,
    };
    Some(rows.into_iter().flat_map(|y| [[-x, y, z], [x, y, z]]).collect())
}

fn vacancies(scene: &AssemblyScene, d: &Drive, h: usize, groups: &[usize]) -> Vec<[f64; 3]> {
    let pose = &scene.parts[h].pose;
    d.holes
        .iter()
        .filter_map(|&p| {
            let centre = pose.apply_point(p);
            let radius = field(scene, h, centre);
            if radius <= 0. || !radius.is_finite() {
                return None;
            }
            let rim = [0, 1].into_iter().all(|k| {
                [-1., 1.].into_iter().all(|sign| {
                    let mut q = p;
                    q[k] += sign * radius * 1.2;
                    field(scene, h, pose.apply_point(q)) < 0.
                })
            });
            (rim && !scene
                .parts
                .iter()
                .any(|part| part.fastener.as_ref().is_some_and(|f| f.kind == crate::FastenerKind::Screw) && groups[part.id] == groups[h] && field(scene, part.id, centre) < 0.))
            .then_some(centre)
        })
        .collect()
}

struct Finding {
    engagement: Option<Engagement>,
    kind: &'static str,
    a: usize,
    b: usize,
    evidence: bool,
    detail: String,
}
impl Finding {
    fn new(kind: &'static str, a: usize, b: usize, evidence: bool, detail: String) -> Self {
        Self { kind, a, b, evidence, detail, engagement: None }
    }
}

#[derive(Serialize, Debug)]
pub struct Engagement {
    pub full_turns: usize,
    pub axial_coverage_mm: f64,
    pub sample_spacing_mm: f64,
    /// For a nut with a nylon insert: how far the insert overlaps the screw's thread (0: not reached).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nylon_insert_mm: Option<f64>,
}

#[derive(Serialize, Debug)]
pub struct JointFinding {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engagement: Option<Engagement>,
    pub kind: &'static str,
    pub part: String,
    pub other: Option<String>,
    pub status: &'static str,
    pub detail: String,
}

#[derive(Serialize, Debug)]
pub struct Audit {
    pub at_time_s: f64,
    pub unknown: usize,
    pub findings: Vec<JointFinding>,
}

impl Audit {
    pub fn summary(&self) -> String {
        let mut s = format!("Joint evidence at t={} s · {} unknown\n", self.at_time_s, self.unknown);
        for f in &self.findings {
            let other = f.other.as_ref().map_or(String::new(), |n| format!(" ↔ {n}"));
            s += &format!("  {}  {}  {}{}  {}\n", f.status, f.kind, f.part, other, f.detail);
        }
        s
    }
}

pub fn inspect(scene: &AssemblyScene) -> Audit {
    use rayon::prelude::*;
    let mut needed_shapes: Vec<usize> = Vec::new();
    for part in &scene.parts {
        if part.fastener.as_ref().is_some_and(|f| f.kind == crate::FastenerKind::Screw) {
            needed_shapes.push(part.shape_id);
            let mine = part.world_aabb;
            for other in &scene.parts {
                if other.id != part.id && other.world_aabb.intersect(&mine).is_some() {
                    needed_shapes.push(other.shape_id);
                }
            }
        }
    }
    for d in &scene.drives {
        needed_shapes.push(scene.parts[d.shaft].shape_id);
        if let Some(h) = d.housing {
            needed_shapes.push(scene.parts[h].shape_id);
        }
        for &load in &d.loads {
            needed_shapes.push(scene.parts[load].shape_id);
        }
    }
    needed_shapes.sort_unstable();
    needed_shapes.dedup();
    needed_shapes.par_iter().for_each(|&sid| {
        let s = &scene.shapes[sid];
        if !s.depends_on_t && !s.has_octree() {
            let _ = s.octree(&scene.ctx);
        }
    });

    let mut rows = vec![];
    let mut ties = fasteners::inspect(scene, &mut rows);
    let drive_rows: Vec<Vec<Finding>> = scene
        .drives
        .par_iter()
        .map(|d| {
            if d.loads.is_empty() {
                vec![Finding::new("torque", d.shaft, d.shaft, false, "No load identified. Place the driven member on the rotating frame and model its coupling.".into())]
            } else {
                d.loads.par_iter().map(|&load| torque(scene, d, load)).collect()
            }
        })
        .collect();
    for dr in drive_rows {
        rows.extend(dr);
    }
    retention(scene, &mut ties, &mut rows);
    if let Some(spring) = &scene.spring_motion {
        for r in &mut rows {
            if r.evidence && r.a != r.b && spring.between(&scene.parts[r.a].name, &scene.parts[r.b].name) {
                r.evidence = false;
                r.detail.push_str(" This is the commanded pose. Check the joint again at the extremes of spring deflection under load.");
            }
        }
    }
    let unknown = rows.iter().filter(|r| !r.evidence).count();
    let findings = rows
        .into_iter()
        .map(|r| JointFinding {
            kind: r.kind,
            engagement: r.engagement,
            part: scene.parts[r.a].name.clone(),
            other: (r.a != r.b).then(|| scene.parts[r.b].name.clone()),
            status: if r.evidence { "evidence" } else { "unknown" },
            detail: r.detail,
        })
        .collect();
    Audit { at_time_s: scene.ctx.t, unknown, findings }
}

fn field(scene: &AssemblyScene, i: usize, p: [f64; 3]) -> f64 {
    let part = &scene.parts[i];
    scene.shapes[part.shape_id].eval_world(p, &part.pose, &scene.ctx)
}

// Sampling only searches for witnesses. A miss can never certify freedom or a fit.
// At a common radius and height a shaft point must move into hub material in
// both senses. A circular bore, however close, cannot produce these witnesses.
fn torque(scene: &AssemblyScene, d: &Drive, load: usize) -> Finding {
    let a = d.shaft;
    let unknown = |why: &str| {
        Finding::new(
            "torque",
            a,
            load,
            false,
            format!("{why} A shim or bearing may rotate freely. For a driven load, model a key or spline, or establish friction or press-fit tolerances."),
        )
    };
    let local = |i: usize| {
        let p = &scene.parts[i];
        d.frame.inverse().compose(&p.pose).apply_aabb(&scene.shapes[p.shape_id].local_aabb)
    };
    let shaft = local(a);
    let hub = local(load);
    let z = d.axis;
    let (x, y) = ((z + 1) % 3, (z + 2) % 3);
    let (lo, hi) = (shaft.lo[z].max(hub.lo[z]), shaft.hi[z].min(hub.hi[z]));
    if lo >= hi {
        return unknown("No axial engagement found in the joint frame. Check the axial gap.");
    }
    let radius = [x, y].map(|k| shaft.lo[k].abs().max(shaft.hi[k].abs()));
    let rmax = radius[0].hypot(radius[1]);
    let mut stops = [false; 2];
    const N: usize = 72;
    const PLANES: usize = 12;
    let mut inside = [[None; N]; PLANES];
    let mut radial_gap = f64::INFINITY;
    let mut shared_plane = false;
    let mut has_shaft = [false; PLANES];
    let mut has_load = [false; PLANES];
    // Require the same flanks along the axis. A single slice would mistake
    // a helical thread (which can unscrew) for a longitudinal key.
    for r in 1..=32 {
        let mut ring = [0i8; N];
        let mut count = 0;
        for h in 0..PLANES {
            let mut slice = [0i8; N];
            for (k, cell) in slice.iter_mut().enumerate() {
                let (s, c) = (std::f64::consts::TAU * k as f64 / N as f64).sin_cos();
                let point = |radius: f64| {
                    let mut p = [0.; 3];
                    p[z] = lo + (hi - lo) * (h as f64 + 0.5) / PLANES as f64;
                    p[x] = c * radius;
                    p[y] = s * radius;
                    d.frame.apply_point(p)
                };
                let radius = rmax * r as f64 / 32.;
                let p = point(radius);
                let (u, v) = (field(scene, a, p), field(scene, load, p));
                if !u.is_finite() || !v.is_finite() {
                    return unknown("Unresolved material field.");
                }
                if u < -1e-8 && v < -1e-8 {
                    return unknown("Nominal overlap found. Resolve interference before inferring torque transfer.");
                }
                let state = if u < -1e-8 && v > 1e-8 {
                    1
                } else if v < -1e-8 && u > 1e-8 {
                    -1
                } else {
                    0
                };
                *cell = state;
                has_shaft[h] |= state == 1;
                has_load[h] |= state == -1;
                shared_plane |= has_shaft[h] && has_load[h];
                if state == 1 {
                    inside[h][k] = Some(radius);
                }
                if state == -1
                    && let Some(start) = inside[h][k].take()
                {
                    // Refine a radial section for diagnostics only. The gap on
                    // sampled rays is not a lower bound on global clearance.
                    let crossing = |i: usize, solid_first: bool| {
                        let (mut left, mut right) = (start, radius);
                        for _ in 0..16 {
                            let mid = 0.5 * (left + right);
                            if (field(scene, i, point(mid)) < 0.) == solid_first {
                                left = mid;
                            } else {
                                right = mid;
                            }
                        }
                        (left + right) * 0.5
                    };
                    radial_gap = radial_gap.min(crossing(load, false) - crossing(a, true));
                }
            }
            if !slice.contains(&1) || !slice.contains(&-1) {
                continue;
            }
            for k in 0..N {
                if count == 0 {
                    ring[k] = slice[k];
                } else if ring[k] != slice[k] {
                    ring[k] = 0;
                }
            }
            count += 1;
        }
        if count < 2 {
            continue;
        }
        for k in 0..N {
            if ring[k] == 1 {
                for step in 1..=3 {
                    stops[0] |= ring[(k + step) % N] == -1;
                    stops[1] |= ring[(k + N - step) % N] == -1;
                }
            }
        }
    }
    if radial_gap < -1e-5 {
        return unknown("Radial interference found. Check tolerances before assuming a press fit.");
    }
    if stops == [true, true] {
        Finding::new("torque", a, load, true, "Material blocks relative rotation within 15° each way at this pose. Only shaft-to-load contact checked. Body continuity, downstream mesh and torque capacity remain unverified.".into())
    } else {
        let gap = if !shared_plane {
            "No shared axial section sampled. Check axial separation.".into()
        } else if radial_gap.is_finite() && radial_gap >= 0.0005 {
            format!("Smallest sampled radial gap {radial_gap:.3} mm.")
        } else {
            "Check shaft fit and horn clamp.".into()
        };
        unknown(&format!("No two-way rotational interlock witnessed. {gap}"))
    }
}

// A material point inside a closed box of the other solid cannot escape by any
// continuous rigid motion. Check whole faces with intervals, never just corners.
fn captive(scene: &AssemblyScene, i: usize, j: usize) -> bool {
    use ink_core::interval::I;
    let (a, b) = (&scene.parts[i], &scene.parts[j]);
    let p = a.world_aabb.center();
    let outer = b.world_aabb;
    let enclosed = (0..3).all(|k| outer.lo[k] < a.world_aabb.lo[k] && outer.hi[k] > a.world_aabb.hi[k]);
    if !(enclosed && field(scene, i, p) < 0. && field(scene, j, p) > 0.) {
        return false;
    }
    let shape = &scene.shapes[b.shape_id];
    let mut slots = Vec::new();
    let bounds: [I; 3] = std::array::from_fn(|k| I::new((outer.lo[k] + a.world_aabb.lo[k]) / 2., (outer.hi[k] + a.world_aabb.hi[k]) / 2.));
    (0..3).all(|k| {
        [bounds[k].lo, bounds[k].hi].into_iter().all(|v| {
            let mut face = bounds;
            face[k] = I::point(v);
            shape.eval_world_interval(&face, &b.pose, &scene.ctx, &mut slots).hi < 0.
        })
    })
}

fn retention(scene: &AssemblyScene, ties: &mut Vec<(usize, usize)>, rows: &mut Vec<Finding>) {
    let parts = &scene.parts;
    let bodies: Vec<_> = parts.iter().filter(|p| p.fastener.is_none()).map(|p| p.id).collect();
    let boxes: Vec<_> = parts.iter().map(|p| p.world_aabb).collect();
    for (a, b, _) in crate::broadphase::sap_aabb_pairs(&boxes, 0.) {
        for (i, j) in [(a, b), (b, a)] {
            if captive(scene, i, j) {
                rows.push(Finding::new("retention", i, j, true, "A material point is enclosed by six continuous solid faces.".into()));
                ties.push((i, j));
            }
        }
    }
    // A nut or washer can connect two stack members indirectly.
    let mut groups: Vec<_> = (0..parts.len()).collect();
    let join = |groups: &mut [usize], i: usize, j: usize| {
        let (a, b) = (groups[i], groups[j]);
        if a != b {
            for g in groups {
                if *g == b {
                    *g = a;
                }
            }
        }
    };
    for &(i, j) in ties.iter() {
        join(&mut groups, i, j);
    }
    // What nothing fastens may still have no way off another.
    let loose: Vec<usize> = (0..parts.len()).filter(|&i| groups[i] == i).collect();
    if loose.len() > 1 {
        let tied = groups.clone();
        let held = held::Held::new(scene, &tied);
        let how = format!(
            "Held by its shape: moved {} mm each straight way tried, it runs into this part, or pushes others that do. A way out by a turn, or by two moves, is not looked for.",
            held::MOVED_MM
        );
        let mut asked = Vec::new();
        for g in loose {
            if asked.contains(&g) {
                continue;
            }
            for h in held.by(g) {
                rows.push(Finding::new("retention", h, g, true, how.clone()));
                join(&mut groups, g, h);
                asked.push(h);
            }
        }
    }
    let tied = |a: usize, b: usize| groups[a] == groups[b];
    for p in parts {
        if p.fastener.as_ref().is_some_and(|f| f.kind != crate::FastenerKind::Screw) && !ties.iter().any(|&(a, b)| a == p.id || b == p.id) {
            rows.push(Finding::new("retention", p.id, p.id, false, "No seated screw stack includes this part. Check its alignment and engagement.".into()));
        }
    }
    for d in &scene.drives {
        if let Some(h) = d.housing {
            let external = bodies.iter().copied().filter(|&j| j != h && j != d.shaft && !d.loads.contains(&j));
            let empty = vacancies(scene, d, h, &groups);
            if !empty.is_empty() || !external.clone().any(|j| tied(h, j)) {
                let other = external.min_by(|&i, &j| parts[h].world_aabb.gap(&parts[i].world_aabb).total_cmp(&parts[h].world_aabb.gap(&parts[j].world_aabb)));
                let reason = if empty.is_empty() {
                    "No external mounting stack or capture established.".into()
                } else {
                    let locations = empty.iter().map(|[x, y, z]| format!("({x:.3}, {y:.3}, {z:.3})")).collect::<Vec<_>>().join(", ");
                    format!("{} mounting centres without an anchored screw in world mm at {locations}.", empty.len())
                };
                rows.push(Finding::new(
                    "mount",
                    h,
                    other.unwrap_or(h),
                    false,
                    format!("{reason} Populate mounting holes with seated, anchored fasteners or model the housing restraint."),
                ));
            }
        }
        for &load in &d.loads {
            if !tied(d.shaft, load) {
                rows.push(Finding::new(
                    "retention",
                    load,
                    d.shaft,
                    false,
                    "Axial retention on the output is unresolved. Model a seated end screw, retaining shoulders or a qualified press fit.".into(),
                ));
            }
        }
    }
    // Keep disconnected clamped subassemblies visible even when every part
    // individually has a fastener. No part is assumed to be ground by name.
    // Only for deduplicating findings, contract the interfaces already
    // checked above. Every drive still has a representative in this pass.
    for d in &scene.drives {
        if let Some(h) = d.housing {
            join(&mut groups, d.shaft, h);
        }
        for &load in &d.loads {
            join(&mut groups, d.shaft, load);
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut representatives = bodies.iter().copied().filter(|&i| seen.insert(groups[i]));
    if let Some(first) = representatives.next() {
        for i in representatives {
            rows.push(Finding::new(
                "retention",
                i,
                first,
                false,
                "No retention path established between these groups. Model the fastener stack or capture, or supply bond or interference-fit evidence.".into(),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn output_frame_carries_a_load_but_does_not_prove_drive() {
        for (shaft, bore, height, expected) in [
            ("(cylinder-z 2.4 4)", "(cylinder-z 2.5 6)", 0, "unknown"),
            ("(cylinder-z 2.4 4)", "(cylinder-z 2.4 6)", 0, "unknown"),
            ("(box 4 4 4)", "(box 4.1 4.1 6)", 5, "unknown"),
            ("(box 4 4 4)", "(box 4.1 4.1 6)", 0, "evidence"),
            ("(box 4 4 4)", "(box 3 3 6)", 0, "unknown"),
            ("(max (thread-iso 4 0.5) (slab-z -2 2))", "(thread-iso 4 0.5)", 0, "unknown"),
        ] {
            let src = format!(
                r#"(import "std")
            (body support (shape (box 9 9 2)))
            (body pin (shape {shaft}))
            (body wheel (shape (subtract (cylinder-z 5 3) {bore})))
            (assembly unit
              (instance a support)
              (instance b pin (at (move 0 0 3) (frame-of a)) (turn z 12))
              (frame f (frame-of b)))
            (assembly root
              (instance base support (at (move 0 0 -2)))
              (instance u unit (at (rot-x 35) (move 0 0 9)))
              (instance c wheel (at (move 0 0 {height}) (frame-of u f))))"#
            );
            let scene = AssemblyScene::load_str(&src, "joint.ink", Path::new("."), None).unwrap();
            let report = inspect(&scene);
            let row = report.findings.iter().find(|r| r.kind == "torque").unwrap_or_else(|| panic!("{report:?}"));
            assert_eq!(row.other.as_deref(), Some("root/c"));
            assert_eq!(row.status, expected, "{report:?}");
            if expected == "evidence" {
                assert!(row.detail.contains("downstream mesh"));
            }
            if bore == "(cylinder-z 2.5 6)" {
                assert!(row.detail.contains("0.100 mm"), "{row:?}");
                assert!(row.detail.contains("may rotate freely"));
            }
            assert!(report.findings.iter().any(|r| r.kind == "mount" && r.part == "root/u/a" && r.status == "unknown"));
            assert!(report.findings.iter().any(|r| r.kind == "retention" && r.part == "root/c" && r.status == "unknown"));
        }
    }

    /// What nothing fastens is held where every way out is into the part it is to stay on, or into others that are held
    /// so: not by what is loose with it, nor where it slides, at whatever angle, or lifts.
    #[test]
    fn a_part_with_no_way_out_is_held_and_one_held_by_what_is_loose_is_not() {
        let audit = |src: &str| inspect(&AssemblyScene::load_str(&format!("(import \"std\")\n{src}"), "held.ink", Path::new(env!("CARGO_MANIFEST_DIR")), None).unwrap());
        let retained = |src: &str| audit(src).findings.iter().filter(|r| r.kind == "retention").all(|r| r.status == "evidence");
        let bore = "(body housing (shape (subtract (box 30 30 20) (cylinder-z 9 21) (move (cylinder-z 11.02 14) 0 0 4) (move (cylinder-z 11.6 1.2) 0 0 5))))
            (body bearing (shape (subtract (cylinder-z 11 7) (cylinder-z 4 8))))
            (body ring (shape (subtract (cylinder-z 11.5 1) (cylinder-z 9.6 2))))
            (body plate (shape (box 60 60 5)))";
        let (h, b, r) = ("(instance h housing)", "(instance b bearing (at (move 0 0 0.55)))", "(instance r ring (at (move 0 0 5)))");
        let cradle = |lean: f64, open: &str| {
            format!(
                "(body low (shape (rotate-x (max (subtract (box 50 40 40) (rotate-x (cylinder-z 11 50) 90) (rotate-x (cylinder-z 14.02 8.1) 90)) {open}) {lean})))
                 (body bearing (shape (rotate-x (subtract (cylinder-z 14 8) (cylinder-z 6 9)) 90)))
                 (assembly root (instance b bearing (at (rot-x {lean}))) (instance l low))"
            )
        };
        let slot = |turn: f64, wide: f64| {
            format!(
                "(body base (shape (rotate-z (subtract (box 60 60 12) (move (box {wide} 10 6) 0 0 5) (move (box {wide} 16 4) 0 0 1)) {turn})))
                 (body slider (shape (rotate-z (min (move (box 20 9.8 5) 0 0 4.9) (move (box 20 15.8 3.6) 0 0 1)) {turn})))
                 (assembly root (instance b base) (instance s slider))"
            )
        };
        let chain = |ring_b: &str| {
            format!(
                "(body block (shape (subtract (box 30 30 40) (cylinder-z 9 41) (move (cylinder-z 11 10) 0 0 16) (move (cylinder-z 11 10) 0 0 -16))))
                 (body bearing (shape (subtract (cylinder-z 11 7) (cylinder-z 4 8))))
                 (body shaft (shape (subtract (cylinder-z 4 60) (move (subtract (cylinder-z 5 1.1) (cylinder-z 3.6 2)) 0 0 18.6) (move (subtract (cylinder-z 5 1.1) (cylinder-z 3.6 2)) 0 0 -18.6))))
                 (body clip (shape (subtract (cylinder-z 6 1) (cylinder-z 3.65 2))))
                 (assembly root (instance h block) (instance a bearing (at (move 0 0 14.55))) (instance b bearing (at (move 0 0 -14.55)))
                    (instance s shaft) (instance c clip (at (move 0 0 18.6))) {ring_b})"
            )
        };
        for (what, src, held) in [
            ("a ring in its groove, a bearing behind it", format!("{bore}(assembly root {h} {b} {r})"), true),
            ("a ring that bends", format!("{}(assembly root {h} {b} {r})", bore.replace("(body ring", "(body ring (attr carried 1)")), false),
            ("the bearing alone", format!("{bore}(assembly root {h} {b})"), false),
            ("the housing loose on a plate", format!("{bore}(assembly root (instance p plate (at (move 0 0 -12.5))) {h} {b} {r})"), false),
            ("a shaft between two bearings and two clips", chain("(instance d clip (at (move 0 0 -18.6)))"), true),
            ("a clip left out", chain(""), false),
            ("a bearing in a half round it lifts out of, leaning", cradle(20.0, "z"), false),
            ("one leaning at another angle", cradle(-37.0, "z"), false),
            ("one closed past its middle", cradle(20.0, "(- z 5)"), true),
            ("a slider in a slot", slot(22.0, 100.0), false),
            ("a slider in a slot closed at both ends", slot(22.0, 20.4), true),
            (
                "a shaft and its ring in an open channel",
                "(body base (shape (subtract (box 40 40 20) (move (box 41 10.1 20) 0 0 10))))
                 (body shaft (shape (subtract (rotate-y (cylinder-z 5 60) 90) (move (rotate-y (subtract (cylinder-z 6 1.1) (cylinder-z 4.6 2)) 90) 25 0 0))))
                 (body clip (shape (rotate-y (subtract (cylinder-z 7 1) (cylinder-z 4.65 2)) 90)))
                 (assembly root (instance b base) (instance s shaft (at (move 0 0 5.02))) (instance r clip (at (move 25 0 5.02))))"
                    .into(),
                false,
            ),
        ] {
            assert_eq!(retained(&src), held, "{what}: {}", audit(&src).summary());
        }
    }
}
