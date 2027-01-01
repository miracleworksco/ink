//! Measurements and file claims. Geometry is at one pose. Requirements keep their own
//! scope and verdict, even when the caller selects just one part to describe.
use super::mesh::{MeshHow, mesh_items};
use super::target::{bound_all, whole_placed_field};
use crate::{Args, CliView, HashMap, InkError, Item, J, Session, V3, cmd_distance, cmd_require, export, json, max_extent, n, query, scoped, stage, v3};
use ink::interval::{I, add_o, dot_o};

pub(crate) fn cmd_describe(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let contacts = a.flag("contacts")?;
    let items = s.items(a)?;
    let claims = s.claims_snapshot();
    bound_all(s, &items);
    let how = MeshHow { div: 96., tol_per_res: 0., ..MeshHow::PRINT };
    let (meshes, _) = mesh_items(s, a, &items, how)?;
    let mut meshes_by_name = meshes.iter().map(|m| (m.label.as_str(), m)).collect::<HashMap<_, _>>();
    let mut topology = HashMap::new();
    let mut bodies = Vec::with_capacity(items.len());
    let mut nonempty = Vec::new();
    let (mut lo, mut hi) = ink::v3::EMPTY_BOX;
    let mut slack = 0.0_f64;
    let (mut estimate, mut interval) = (0., I::point(0.));
    let mut exact_inputs = true;
    let mut regions = Some(0usize);

    for it in &items {
        if s.refused.iter().any(|(label, _)| label == &it.label) {
            continue;
        }
        if ink::stop::reached() {
            return Err(InkError::time_limit("describing the model"));
        }
        let mut row = json!({"path":it.label});
        if let Some((body, _)) = &it.instance {
            row["body"] = json!(body);
        }
        let Some((l, h, _)) = s.item_bounds_checked(it).map_err(|_| InkError::bounds_stopped(&it.label))?.0 else {
            row["empty"] = json!(true);
            bodies.push(row);
            continue;
        };
        let f = whole_placed_field(s, it)?;
        // Same integral as mass. Do not multiply by density or add overlapping
        // parts as if their sum were the volume of their boolean union.
        let shape = s.local(it).map_or(f, |local| local.shape);
        let volume = s
            .moments_checked(shape, None, None, false)
            .map_err(|_| InkError::time_limit("bounding volume"))?
            .ok_or_else(|| InkError::msg(format!("{}: volume unavailable", it.label)))?;
        let bounds = I::new(volume.lo[10], volume.hi[10]);
        // An intersection of two touching solids has reach but no
        // material. Only a zero upper bound can rule out a thin part.
        if bounds.hi == 0. {
            row["empty"] = json!(true);
            bodies.push(row);
            continue;
        }
        let reads = s.doc.placed_reads(std::slice::from_ref(it));
        let exact = !s.inexact(&reads, &[]).any();
        exact_inputs &= exact;
        estimate += volume.volume();
        interval = add_o(interval, bounds);
        row["volume"] = volume_json(volume.volume(), bounds, exact);
        if let Some(why) = volume.unsettled() {
            row["volume"]["unsettled"] = json!(why);
        }
        let tape = s.clipped(f);
        let b = query::tight_box(&tape, &s.ctx, l, h, &[0, 1, 2], 1e-9 * max_extent(l, h));
        let extra = b.slack.into_iter().flatten().fold(0., f64::max);
        row["bbox"] = bbox(b.lo, b.hi, extra);
        (lo, hi) = ink::v3::box_union((lo, hi), (b.lo, b.hi));
        slack = slack.max(extra);

        let m = meshes_by_name.remove(it.label.as_str()).ok_or_else(|| InkError::msg(format!("{}: no mesh to describe", it.label)))?;
        nonempty.push(it);
        let t = topology.entry(std::sync::Arc::as_ptr(&m.mesh)).or_insert_with(|| export::topology(&m.mesh));
        let twice_genus = 2 * t.shells as i64 - t.euler;
        let genus = (t.closed && t.shells > 0 && twice_genus >= 0 && twice_genus % 2 == 0).then_some(twice_genus / 2);
        let u = &m.quality.unresolved;
        let count = (!u.unsought).then(|| u.regions.iter().map(|r| r.groups).sum::<usize>());
        regions = regions.zip(count).map(|(a, b)| a + b);
        row["mesh"] = json!({"res": m.quality.res, "shells": t.shells, "genus": genus, "unresolved_regions": count, "unresolved_cells": (!u.unsought).then_some(u.cells)});
        if u.refused > 0. {
            row["mesh"]["refused_res"] = n(u.refused);
        }
        row["features"] = features(s, it, &tape, b);
        bodies.push(row);
    }
    if ink::stop::reached() {
        return Err(InkError::time_limit("describing the model"));
    }
    let complete = s.refused.is_empty() && lo.into_iter().chain(hi).all(f64::is_finite);
    let mut out = json!({
        "revision":format!("{:032x}", s.doc.sources()), "pose":s.ctx.t,
        "bbox":complete.then(|| bbox(lo, hi, slack)),
        "volume":complete.then(|| volume_json(estimate, interval, exact_inputs)),
        "unresolved_regions":complete.then_some(regions),
        "scope":"mm, mm³. Volumes sum placements, including overlaps. Mesh results depend on resolution. Features are hints with approximate tool centres. Requirements cover file claims only.",
        "bodies":bodies,
    });
    if complete && contacts {
        out["contacts"] = contacts_json(s, &nonempty)?;
    }
    let mut args = Args { cmd: "require".into(), file: a.file.clone(), extra: vec![], opts: HashMap::new() };
    for k in ["param", "t"] {
        if let Some(v) = a.opts.get(k) {
            args.opts.insert(k.to_string(), v.clone());
        }
    }
    // Keep warnings and witnesses even when a claim passes within the requested accuracy.
    let start = std::time::Instant::now();
    let verdict = cmd_require(scoped(claims()?, &args)?, &args, &mut J::Null)?;
    out["require"] = crate::publish(verdict, &args, start.elapsed().as_secs_f64() * 1e3, &stage::Request::new(&args));
    Ok(out)
}

fn bbox(lo: V3, hi: V3, slack: f64) -> J {
    json!({"min":v3(lo),"max":v3(hi),"size":v3(std::array::from_fn(|k| ink::interval::add_dir(hi[k], -lo[k], true))),"max_face_slack":n(slack)})
}

fn volume_json(estimate: f64, bounds: I, exact: bool) -> J {
    let mut result = json!({"estimate":n(estimate)});
    result[if exact { "bounds" } else { "field_bounds" }] = json!([n(bounds.lo), n(bounds.hi)]);
    result
}

fn contacts_json(s: &mut Session, items: &[&Item]) -> Result<J, InkError> {
    let mut pairs = Vec::new();
    for (i, a) in items.iter().enumerate() {
        for b in &items[i + 1..] {
            if ink::stop::reached() {
                return Err(InkError::time_limit("measuring part clearances"));
            }
            let args = Args { cmd: "distance".into(), file: None, extra: vec![a.label.clone(), b.label.clone()], opts: HashMap::new() };
            pairs.push(cmd_distance(s, &args)?);
        }
    }
    Ok(J::Array(pairs))
}

fn features(s: &Session, it: &Item, tape: &crate::Tape, bounds: query::Tight) -> J {
    use ink::eval::{eval_interval, eval_point};
    use ink::lang::construction::FeatureKind;

    let place = match &it.instance {
        None => ink::rigid::Rigid::IDENTITY,
        Some((_, xf)) => match s.numbers(xf) {
            Some(at) => at,
            None => return J::Null,
        },
    };
    let mut groups = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::<(J, Vec<V3>)>::new();
    for tool in s.doc.shape_features(it.shape, &s.ctx, place) {
        let Some([a, b]) = tool.clipped_span(bounds.lo, bounds.hi) else { continue };
        let p = |x, y, z| tool.at.apply([x, y, z]);
        let solid = |x, y, z| eval_point(tape, &s.ctx, p(x, y, z)) < 0.;
        let direction = tool.axis();
        let at = p(0., 0., (a + b) / 2.);
        let cardinal = tool.cardinal_axis();
        let axis = cardinal.map_or_else(|| v3(direction), |k| json!(["x", "y", "z"][k]));
        let mut location = at;
        let mut row = match tool.kind {
            FeatureKind::Thread { internal, diameter, minor, pitch, shift, .. } => {
                if !tool.exposed_thread(tape, &s.ctx, [a, b]) {
                    continue;
                }
                json!({"kind":"thread","internal":internal,"major":diameter,"minor":minor,"pitch":pitch,"field_shift":shift})
            }
            kind => {
                let (u, v, radius) = match kind {
                    FeatureKind::Bore { diameter } => (diameter / 2., diameter / 2., diameter / 2.),
                    FeatureKind::Recess { size, radius } => (size[0] / 2., size[1] / 2., radius),
                    _ => unreachable!(),
                };
                let placed = |section: [I; 3]| std::array::from_fn(|i| add_o(I::point(tool.at.t[i]), dot_o(&tool.at.r[i].map(I::point), &section)));
                // Opposite wall samples locate a cut. Even four samples miss a
                // diagonal notch, so require a closed loop of material before
                // calling it a hole. A tight rim may leave only a cutter hint.
                let sides = [[u, 0.], [-u, 0.], [0., v], [0., -v]];
                let mut opposed = false;
                let mut four_sides = false;
                let surrounded = (0..12).any(|i| {
                    let z = a + (b - a) * (i as f64 + 0.5) / 12.;
                    let w = sides.map(|[x, y]| !solid(x * 0.999, y * 0.999, z) && solid(x * 1.001, y * 1.001, z));
                    opposed |= (w[0] && w[1]) || (w[2] && w[3]);
                    if !w.into_iter().all(|wall| wall) {
                        return false;
                    }
                    four_sides = true;
                    let edge = |x: f64, half: f64| if x == 0. { I::new(-half, half) } else { I::point(x * 1.001) };
                    sides.into_iter().all(|[x, y]| {
                        let side = placed([edge(x, u * 1.001), edge(y, v * 1.001), I::point(z)]);
                        eval_interval(tape, &s.ctx, side, None).hi < 0.
                    })
                });
                if !opposed {
                    continue;
                }
                // Count only ends clear over the full tool section. Centre rays
                // also pass through a smaller bore beneath a counterbore.
                let openings = cardinal.filter(|_| tool.full_cut).map_or(0, |k| {
                    let [low, high] = tool.span.map(|z| add_o(I::point(tool.at.t[k]), I::point(z * direction[k])));
                    let mut column = placed([I::new(-u, u), I::new(-v, v), I::point(0.)]);
                    [(bounds.lo[k], low.hi.min(high.hi)), (low.lo.max(high.lo), bounds.hi[k])]
                        .into_iter()
                        .filter(|&(l, h)| {
                            column[k] = I::new(l, h);
                            l >= h || eval_interval(tape, &s.ctx, column, None).lo >= 0.
                        })
                        .count()
                });
                let mut cut = match kind {
                    FeatureKind::Bore { diameter } => {
                        let what = if surrounded && openings > 0 { "bore" } else { "cylindrical_cut" };
                        json!({"kind":what,"diameter":diameter})
                    }
                    FeatureKind::Recess { size, .. } => {
                        let what = match openings {
                            0 => "rectangular_cut",
                            _ if !four_sides || radius == u.min(v) => "slot",
                            _ if !surrounded => "rectangular_cut",
                            1 => "pocket",
                            _ => "cutout",
                        };
                        json!({"kind":what,"tool_size":size,"corner_radius":radius})
                    }
                    _ => unreachable!(),
                };
                if openings == 2 && surrounded {
                    cut["through"] = json!(true);
                    // A through bore is located by its centreline alone.
                    // Offset cutters can span the same opening, with different
                    // or differently rounded axial midpoints.
                    if let Some(k) = cardinal
                        && matches!(kind, FeatureKind::Bore { .. })
                    {
                        location = tool.at.t;
                        location[k] = 0.;
                    }
                }
                cut
            }
        };
        row["axis"] = axis;
        if let Some(name) = tool.name {
            row["name"] = json!(name);
        }
        let i = *groups.entry(row.clone()).or_insert_with(|| {
            out.push((row, Vec::new()));
            out.len() - 1
        });
        // Different cutter lengths can reach the same hole. Deduplicate
        // before rounding so close, distinct features keep their counts.
        if seen.insert((i, location.map(|v| (v + 0.).to_bits()))) {
            out[i].1.push(at.map(|v| (v * 1e6).round() / 1e6 + 0.));
        }
    }
    J::Array(
        out.into_iter()
            .map(|(mut row, centres)| {
                row["count"] = json!(centres.len());
                row["centres"] = json!(centres);
                row
            })
            .collect(),
    )
}
