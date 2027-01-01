use super::budget::SEEN;
use super::mesh::{MIN_PAINT_INWARD, MeshHow, mesh_items};
use super::mesh_output::{left_out_json, mesh_warnings, not_drawn, not_shown, unresolved_json, unresolved_summary};
use super::print::{counted, print_opts};
use super::spatial::parse_v3;
use super::target::{bound_all, bounded_local, whole_placed_field};
use crate::{Arc, Args, CliView, InkError, Item, J, Mesh, Session, Tape, V3, export, json, n, paint, render, union_bounds, v3};
use ink::lang::look::{Look, METALLIC, ROUGHNESS};
use rayon::prelude::*;
use std::borrow::Cow;

// Only spatial channels need a tape. Put them in world space once, sharing their common
// expressions (e.g. the outlines of a label) across RGB, metallic and roughness.
struct Paint {
    base: render::Material,
    spatial: Option<(Arc<Tape>, Vec<usize>)>,
}

impl Paint {
    fn new(s: &mut Session, item: &Item, [r, g, b]: [f32; 3]) -> Self {
        let look = Look::of(&item.attrs);
        let mut base = [r, g, b, METALLIC, ROUGHNESS];
        let mut slots = Vec::new();
        let mut tapes = Vec::new();
        for (i, f) in look.channels()[..5].iter().enumerate() {
            let Some(f) = *f else { continue };
            if s.doc.g.depends_on_spatial(f) {
                let placed = s.doc.place(f, item);
                slots.push(i);
                tapes.push(Tape::new(&s.doc.g, placed));
            } else if i >= 3 {
                base[i] = s.doc.scalar(f, &s.ctx).clamp(0.0, 1.0) as f32;
            }
        }
        let spatial = (!slots.is_empty()).then(|| (Arc::new(Tape::many(&tapes.iter().collect::<Vec<_>>())), slots));
        Self { base, spatial }
    }

    fn sampler<'a>(&'a self, ctx: &'a ink::eval::Ctx, mesh: &Mesh) -> Option<impl Fn(&[V3]) -> Vec<render::Material> + Sync + 'a> {
        let (tape, slots) = self.spatial.as_ref()?;
        let (lo, hi) = mesh
            .verts
            .iter()
            .fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(lo, hi), p| (std::array::from_fn(|a| lo[a].min(p[a])), std::array::from_fn(|a| hi[a].max(p[a]))));
        let block = (crate::max_extent(lo, hi) / 16.0).max(1e-3);
        let local = (tape.len() >= 128).then(|| ink::octree::Local::new(tape, ctx, lo, block).with_bounds(hi));
        Some(move |pts: &[V3]| {
            let values = match &local {
                Some(local) => local.eval_many(pts),
                None => ink::eval::eval_points_many_par(tape, ctx, pts),
            };
            values
                .chunks_exact(slots.len())
                .map(|v| {
                    let mut out = self.base;
                    for (&slot, &value) in slots.iter().zip(v) {
                        out[slot] = value.clamp(0.0, 1.0) as f32;
                    }
                    out
                })
                .collect()
        })
    }
}

pub(crate) fn cmd_render(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let out = a.get("out").map(str::to_string).unwrap_or(format!("out/{}.png", s.stem()));
    if !out.to_ascii_lowercase().ends_with(".png") {
        return Err(InkError::msg(format!("--out {out}: render writes a PNG; name the file .png")));
    }
    let mut cameras = match a.get("view") {
        None => render::Camera::sheet(),
        Some(v) if v.trim_start().starts_with('[') => {
            let from = parse_v3(a, "view")?;
            vec![render::Camera::looking_from(from).ok_or_else(|| InkError::msg("--view [x,y,z]: the direction the camera looks from, not zero"))?]
        }
        Some(v) => vec![render::Camera::named(v).ok_or_else(|| {
            let names: Vec<&str> = render::NAMED.iter().map(|n| n.0).collect();
            InkError::msg(format!("--view {v}: a view is {} or [x,y,z], the direction the camera looks from", names.join(", ")))
        })?],
    };
    let tops: Vec<String> = match a.get("target").is_none() && s.doc.body("root").is_none() && s.doc.assembly("root").is_none() {
        true => s.doc.top_assemblies().into_iter().map(String::from).collect(),
        false => Vec::new(),
    };
    let mut items = match tops.first() {
        Some(t) => s.doc.items(t)?,
        None => ink::lang::command::items(s, a)?,
    };
    let guesses = s.doc.show_guesses(&mut items);
    let drawn = tops.first().map(String::as_str).or(a.get("target")).unwrap_or("root");
    let given = |k: &str| a.opts.get(k).map_or(&[][..], Vec::as_slice);
    let hidden = hide(&mut items, drawn, given("only"), given("hide"))?;
    let mut items = s.readable(a, items)?;
    let verbose = a.flag("verbose")?;
    // Clean by default: a picture for people. `--clean` (the default, kept for older callers) and
    // `--show-unresolved` / `--diagnostics` (magenta boxes and caption where a mesh may miss
    // material) contradict each other. JSON left_out and warnings report the regions either way.
    let clean = a.flag("clean")?;
    let unlabeled = a.flag("no-labels")?;
    let asked = [("show-unresolved", a.flag("show-unresolved")?), ("diagnostics", a.flag("diagnostics")?)];
    let show_unresolved = asked.iter().any(|(_, on)| *on);
    if let Some((flag, _)) = asked.iter().find(|(_, on)| clean && *on) {
        return Err(InkError::msg(format!("--clean and --{flag} cannot be combined: --clean draws no unresolved-region boxes, --show-unresolved (--diagnostics) draws them")));
    }
    let picture = a.flag("picture-only")?;
    if picture && (show_unresolved || verbose) {
        return Err(InkError::msg("--picture-only does not look for what the picture may miss: leave it off to see that with --verbose, --show-unresolved or --diagnostics"));
    }
    let overhangs = match a.flag("highlight-overhangs")? || a.get("max-overhang").is_some() {
        true => Some(print_opts(a)?),
        false => None,
    };
    if overhangs.is_some() && a.get("view").is_none() {
        cameras[1] = render::Camera::looking_from([1.0, -1.0, -0.8]).unwrap();
    }
    let cut = match a.get("cut") {
        Some(c) => Some(cut_items(s, &mut items, c, cameras[0].eye)?),
        None => None,
    };
    const DEFAULT_SIZE: f64 = 1024.0;
    let size = (a.f64("size")?.unwrap_or(DEFAULT_SIZE) as usize).clamp(64, 4096);
    bound_all(s, &items);
    let all: Vec<(V3, V3, f64)> = items.iter().filter_map(|it| s.item_bounds(it)).collect();
    let finest = union_bounds(&all).map_or(0.0, |(lo, hi)| render::mm_per_px(lo, hi, &cameras, size) / 2.0);
    // Colour and finish no longer require the mesher to split triangles at paint boundaries.
    // Transmission still uses corner values to decide which fragments enter the depth buffer.
    let seams = items.iter().any(|it| Look::of(&it.attrs).transmission.is_some_and(|f| s.doc.g.depends_on_spatial(f)));
    // Surface sampling costs roughly div². Grow that allowance with image width
    // (at most 4×), keeping previews and the shared assembly budget unchanged.
    let div = SEEN.div * (size as f64 / DEFAULT_SIZE).max(1.0).sqrt();
    let (meshed, _) = mesh_items(s, a, &items, MeshHow { div, finest, by_area: false, paint: seams, paint_transmission_only: true, first_color_only: true, picture, ..SEEN })?;
    // Only what is drawn frames the views: a target meshed empty, or a vertex no triangle uses, would widen them.
    let shown: Vec<usize> = (0..meshed.len()).filter(|&k| !meshed[k].mesh.tris.is_empty()).collect();
    let (worlds, paints): (Vec<Mesh>, Vec<Cow<[[u32; 3]]>>) = meshed.par_iter().map(|m| used_only(m.world(), &m.paint)).unzip();
    let z_min = worlds.iter().flat_map(|m| m.verts.iter().map(|v| v[2])).fold(f64::INFINITY, f64::min);
    // What print-check counts: the limit asked, a face exactly at it not highlighted.
    let overhang_cos = overhangs.map(|o| (counted(o).max_angle_deg.to_radians().sin(), z_min + 0.5 * o.layer_h));
    let normals: Vec<Vec<[f32; 3]>> = meshed
        .par_iter()
        .map(|m| match &m.place {
            None => m.normals.to_vec(),
            Some(rg) => m.normals.iter().map(|n| std::array::from_fn(|i| (0..3).map(|j| rg.r[i][j] * n[j] as f64).sum::<f64>() as f32)).collect(),
        })
        .collect();
    let item_idx: std::collections::HashMap<&str, usize> = items.iter().enumerate().map(|(i, it)| (it.label.as_str(), i)).collect();
    let (materials, transmission): (Vec<Paint>, Vec<Vec<f32>>) = meshed
        .iter()
        .map(|m| {
            let it = &items[item_idx[m.label.as_str()]];
            let material = Paint::new(s, it, m.colors.first().copied().unwrap_or([0.5; 3]));
            let attrs = match m.place {
                Some(_) => it.attrs.clone(),
                None => s.doc.placed_attrs(it),
            };
            let tr = Look::of(&attrs).transmission.map_or_else(Vec::new, |f| paint(s, [Some(f)], [0.0], &m.paint_at).concat());
            (material, tr)
        })
        .unzip();
    // Only opaque shown objects whose bounding box overlaps another opaque shown object's box
    // (padded by `reach`) can participate in coincident-surface field resolution.
    let opaque_bounds: Vec<Option<(V3, V3, f64)>> = meshed
        .iter()
        .zip(&transmission)
        .map(|(m, tr)| {
            if m.mesh.tris.is_empty() || !tr.is_empty() {
                return None;
            }
            let it = &items[item_idx[m.label.as_str()]];
            let (lo, hi, _) = s.item_bounds(it)?;
            Some((lo, hi, 2.0 * m.quality.res + m.off))
        })
        .collect();
    let mut needs_solid = vec![false; meshed.len()];
    for i in 0..meshed.len() {
        let Some((lo_i, hi_i, _)) = opaque_bounds[i] else { continue };
        for j in (i + 1)..meshed.len() {
            let Some((lo_j, hi_j, reach_j)) = opaque_bounds[j] else { continue };
            if (0..3).all(|a| hi_j[a] >= lo_i[a] - reach_j && lo_j[a] <= hi_i[a] + reach_j) {
                needs_solid[i] = true;
                needs_solid[j] = true;
            }
        }
    }
    let placed_fields: Vec<Option<(u32, V3, V3, f64)>> = meshed
        .iter()
        .enumerate()
        .map(|(k, m)| {
            if !needs_solid[k] {
                return None;
            }
            let (lo, hi, _) = opaque_bounds[k]?;
            let it = &items[item_idx[m.label.as_str()]];
            let f = s.doc.placed_field(it);
            Some((f, lo, hi, (8.0 * m.quality.res).max(1e-3)))
        })
        .collect();
    let g = &s.doc.g;
    let fields: Vec<Option<(Arc<Tape>, V3, V3, f64)>> = placed_fields.into_par_iter().map(|opt| opt.map(|(f, lo, hi, block)| (Arc::new(Tape::new(g, f)), lo, hi, block))).collect();
    let ctx = &s.ctx;
    let locals: Vec<Option<ink::octree::Local>> =
        fields.par_iter().map(|f| f.as_ref().map(|(tape, lo, hi, block)| ink::octree::Local::new(tape, ctx, *lo, *block).with_bounds(*hi))).collect();
    type Field<'a> = Box<dyn Fn(&[V3]) -> Vec<[f64; 4]> + Sync + 'a>;
    type Clear<'a> = Box<dyn Fn(V3, V3, f64) -> bool + Sync + 'a>;
    let reads: Vec<Option<(Field, Clear)>> = locals
        .iter()
        .map(|loc| {
            let local = loc.as_ref()?;
            let d: Field = Box::new(move |p: &[V3]| local.grads(p));
            let c: Clear = Box::new(move |blo: V3, bhi: V3, margin: f64| {
                let b: [ink::interval::I; 3] = std::array::from_fn(|a| ink::interval::I::new(blo[a], bhi[a]));
                let t = local.tape_over(&b);
                let r = ink::eval::eval_interval(&t, ctx, b, None);
                if !(r.lo > 0.0) {
                    return false;
                }
                if margin <= 0.0 {
                    return true;
                }
                let g = ink::eval::eval_interval_grad(&t, ctx, b);
                let gm2 = (0..3).fold(0.0f64, |acc, a| {
                    let m = ink::interval::mag(g.d[a]);
                    ink::interval::add_up(acc, ink::interval::mul_up(m, m))
                });
                let gmax = ink::interval::sqrt_up(gm2);
                gmax.is_finite() && r.lo.max(g.v.lo) > ink::interval::mul_up(margin, gmax)
            });
            Some((d, c))
        })
        .collect();
    let samplers: Vec<_> = materials.par_iter().zip(&worlds).map(|(p, mesh)| p.sampler(ctx, mesh)).collect();
    let objs: Vec<render::Object> = shown
        .iter()
        .map(|&k| render::Object {
            mesh: &worlds[k],
            colors: &meshed[k].colors,
            normals: &normals[k],
            transmission: &transmission[k],
            paint: &paints[k],
            surface: match &samplers[k] {
                // Keep the tie-breaking inset below the scale of a resolved wall, even for micron-scale meshes.
                Some(sample) => render::Surface::Field { inward: MIN_PAINT_INWARD.min(0.5 * meshed[k].quality.res), sample },
                None => render::Surface::Uniform(materials[k].base),
            },
            solid: fields[k].as_ref().zip(reads[k].as_ref()).map(|((_, lo, hi, _), (field, clear))| render::Solid {
                lo: *lo,
                hi: *hi,
                field: &**field,
                clear: Some(&**clear),
                reach: 2.0 * meshed[k].quality.res + meshed[k].off,
            }),
        })
        .collect();
    // A body the picture leaves out entirely is named on a line of its own, once a mesh however many
    // instances share it, as in the JSON warnings; only evidence of material or gaps warrants a box.
    for w in not_drawn(&meshed) {
        eprintln!("warning: {w}");
    }
    let regions = meshed.iter().flat_map(|m| m.quality.unresolved.regions.iter().map(move |r| (m, r)));
    let mut marks = Vec::new();
    if show_unresolved {
        for (m, r) in regions {
            if r.material > 0 || r.gaps > 0 || r.thinnest > 0.0 {
                marks.push(m.place.map_or((r.lo, r.hi), |p| p.aabb(r.lo, r.hi)));
            }
        }
    } else if !picture {
        let k = regions.count();
        if k > 0 {
            let plural = if k == 1 { "" } else { "s" };
            eprintln!(
                "warning: {k} region{plural} may miss features (see left_out/warnings, or pass --show-unresolved or --diagnostics for counts and boxes around detected material or gaps)"
            );
        }
    }
    let (mut img, w, mut hh, views) = render::render_with(
        &objs,
        &cameras,
        size,
        render::Options { section: cut.as_ref().map(|c| (c.axis, c.at)), left_out: &marks, overhang_cos, clean: !show_unresolved, unlabeled },
    );
    if show_unresolved {
        let reports = meshed.iter().map(|m| &m.quality.unresolved);
        let seams = reports.clone().map(|u| u.seams).sum();
        let undecided = reports.map(|u| u.undecided).sum();
        diagnostic_counts(&mut img, w, seams, undecided, !marks.is_empty());
    }
    // The picture says itself what is not in it: it is looked at without this answer beside it.
    if !a.flag("no-note")? {
        let blank: Vec<&str> = meshed.iter().filter(|m| m.mesh.tris.is_empty() && m.quality.unresolved.at.is_some()).map(|m| m.label.as_str()).collect();
        let guessed: Vec<&str> = guesses.iter().map(|g| g.label.as_str()).collect();
        let mut lines: Vec<String> = not_shown(s).into_iter().collect();
        if !blank.is_empty() {
            lines.push(format!("Not shown: {} (nothing found of it at this size)", ink::lang::a_few(&blank)));
        }
        if !guessed.is_empty() {
            lines.push(format!("Only a guess: {} does not fit", ink::lang::a_few(&guessed)));
        }
        let (strip, rows) = render::said_below(w, &lines);
        img.extend(strip);
        hh += rows;
    }
    export::write(&out, &export::png(w, hh, &img)).map_err(|e| InkError::msg(format!("cannot write {out}: {e}")))?;
    let vj: Vec<J> = views.iter().map(|v| json!({"view": v.name, "camera_from": v3(v.eye)})).collect();
    let legend: Vec<J> = meshed
        .iter()
        .map(|m| {
            let c = m.colors.first().copied().unwrap_or([0.5; 3]);
            let mut entry = json!({"target": m.label, "color": format!("#{:02X}{:02X}{:02X}", (c[0]*255.0) as u8, (c[1]*255.0) as u8, (c[2]*255.0) as u8),
                   "res": n(m.quality.res), "triangles": m.mesh.tris.len()});
            if !picture {
                entry["unresolved"] = if verbose { unresolved_json(m) } else { unresolved_summary(m) };
            }
            entry
        })
        .collect();
    let layout = match cameras.len() {
        1 => "one view".to_string(),
        _ => format!("2x2: {} top-left, {} top-right, {} bottom-left, {} bottom-right", cameras[0].name, cameras[1].name, cameras[2].name, cameras[3].name),
    };
    let mut r = json!({"out": out, "width": w, "height": hh, "layout": layout, "views": vj, "legend": legend});
    if a.get("at-time").is_some() || a.get("t").is_some() {
        r["at_time"] = n(s.ctx.t);
    }
    if let Some(t) = tops.first() {
        r["target"] = json!(t);
        if tops.len() > 1 {
            r["other_assemblies"] = json!(tops[1..]);
            r["hint"] = json!(format!("No root, so this is '{t}', the first of the file's {} assemblies no other places. --target NAME draws another", tops.len()));
        }
    }
    if !hidden.is_empty() {
        r["hidden"] = json!(hidden);
    }
    if let (Some(o), Some((_, above))) = (overhangs, overhang_cos) {
        r["overhangs"] = json!({"max_overhang": n(o.max_angle_deg), "above_z": n(above)});
    }
    if let Some(c) = cut {
        r["cut"] = json!({"axis": AXES[c.axis], "at": n(c.at), "removed": c.removed});
    }
    // Some meshes were sought and some not: a list of what those few left out would read as all there is.
    let mut warnings = if picture {
        r["not_checked"] = json!(["what the meshes may leave out of the picture. Render without --picture-only to look for it"]);
        not_drawn(&meshed)
    } else {
        let left = left_out_json(&meshed);
        if !left.is_empty() {
            r["left_out"] = json!(left);
        }
        mesh_warnings(&meshed)
    };
    warnings.extend(guesses.into_iter().map(|g| g.said));
    if !warnings.is_empty() {
        r["warnings"] = json!(warnings);
    }
    Ok(r)
}

const AXES: [&str; 3] = ["x", "y", "z"];

/// `mesh` without the vertices no triangle uses, and each triangle's places in its colours: `paint` as given, or,
/// where that is empty (a vertex's own colour), the triangle's vertices before they were renumbered.
fn used_only<'a>(mesh: Mesh, paint: &'a [[u32; 3]]) -> (Mesh, Cow<'a, [[u32; 3]]>) {
    let mut new = vec![u32::MAX; mesh.verts.len()];
    mesh.tris.iter().flatten().for_each(|&i| new[i as usize] = 0);
    if new.iter().all(|&n| n == 0) {
        return (mesh, Cow::Borrowed(paint));
    }
    let mut verts = Vec::new();
    for (i, n) in new.iter_mut().enumerate().filter(|(_, n)| **n == 0) {
        *n = verts.len() as u32;
        verts.push(mesh.verts[i]);
    }
    let tris = mesh.tris.iter().map(|t| t.map(|i| new[i as usize])).collect();
    let paint = if paint.is_empty() { Cow::Owned(mesh.tris) } else { Cow::Borrowed(paint) };
    (Mesh { verts, tris }, paint)
}

fn under(path: &str, it: &Item) -> bool {
    it.label.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn names_it(name: &str, it: &Item) -> bool {
    match name.contains('/') {
        true => under(name, it),
        false => it.label.split('/').any(|w| w == name) || it.instance.as_ref().is_some_and(|(body, _)| body == name),
    }
}

/// `--only` or `--hide`'s selectors: a whole path (root/top/lid), else a path from the target drawn (top/lid), else a name.
fn selectors<'a>(items: &[Item], drawn: &str, names: &'a [String], flag: &str) -> Result<Vec<Cow<'a, str>>, InkError> {
    let mut selectors = Vec::with_capacity(names.len());
    for original in names {
        let name = original.trim_matches('/');
        let selector = if name.contains('/') && !items.iter().any(|it| under(name, it)) { Cow::Owned(format!("{drawn}/{name}")) } else { Cow::Borrowed(name) };
        if !items.iter().any(|it| names_it(&selector, it)) {
            let labels = items.iter().map(|it| it.label.as_str());
            return Err(InkError {
                hint: Some(ink::lang::choices(original, "Its targets", labels)),
                ..InkError::msg(format!("--{flag} {original}: no target drawn is it or under it"))
            });
        }
        selectors.push(selector);
    }
    Ok(selectors)
}

/// Keeps the targets `--only` names (all, if none), then leaves out those `--hide` names; the labels left out.
fn hide(items: &mut Vec<Item>, drawn: &str, only: &[String], names: &[String]) -> Result<Vec<String>, InkError> {
    let mut labels = Vec::new();
    if !only.is_empty() {
        let kept = selectors(items, drawn, only, "only")?;
        let keep = |it: &Item| kept.iter().any(|n| names_it(n, it));
        labels.extend(items.iter().filter(|it| !keep(it)).map(|it| it.label.clone()));
        items.retain(keep);
    }
    let gone = selectors(items, drawn, names, "hide")?;
    let hidden = |it: &Item| gone.iter().any(|n| names_it(n, it));
    labels.extend(items.iter().filter(|it| hidden(it)).map(|it| it.label.clone()));
    items.retain(|it| !hidden(it));
    if items.is_empty() {
        let kept = if only.is_empty() { "" } else { " --only keeps" };
        return Err(InkError::msg(format!("--hide leaves nothing to draw: it hides every target{kept}")));
    }
    Ok(labels)
}

pub(super) struct Cut {
    pub(super) axis: usize,
    pub(super) at: f64,
    pub(super) removed: String,
}

pub(super) fn cut_items(s: &mut Session, items: &mut Vec<Item>, spec: &str, eye: V3) -> Result<Cut, InkError> {
    use ink::graph::Var;
    let usage = || InkError::msg(format!("--cut {spec}: give an axis x, y or z and, optionally, where: z=25 (else the middle)"));
    let (name, at) = spec.split_once('=').map_or((spec, None), |(n, v)| (n, Some(v)));
    let axis = AXES.iter().position(|&n| n == name.trim()).ok_or_else(usage)?;
    let mut bounds = Vec::with_capacity(items.len());
    for it in items.iter() {
        bounded_local(s, it)?;
        bounds.push(s.item_bounds(it));
    }
    let at = match at {
        Some(v) => ink::lang::command::option_number(v.trim(), ink::units::Quantity::Length, "--cut", spec)?,
        None => {
            let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for (l, h, c) in bounds.iter().flatten() {
                lo = [lo[0].min(l[axis]), lo[1].min(l[axis] + c)];
                hi = [hi[0].max(h[axis] - c), hi[1].max(h[axis])];
            }
            if lo[0] > hi[1] {
                return Err(InkError::msg("nothing to cut: every target is empty"));
            }
            shortest((lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0)
        }
    };
    let side = match eye[axis] {
        e if e.abs() > 1e-9 => e.signum(),
        _ => render::Camera::named("iso").unwrap().eye[axis].signum(),
    };
    let v = s.doc.g.var([Var::X, Var::Y, Var::Z][axis]);
    let c = s.doc.g.constant(at);
    let half = if side > 0.0 { s.doc.g.sub(v, c) } else { s.doc.g.sub(c, v) };
    let mut kept = Vec::new();
    for (mut it, b) in std::mem::take(items).into_iter().zip(bounds) {
        let reach = b.map(|(mut lo, mut hi, _)| {
            let (p, q) = (side * (lo[axis] - at), side * (hi[axis] - at));
            if side > 0.0 {
                hi[axis] = at
            } else {
                lo[axis] = at
            }
            (p.min(q), p.max(q), lo, hi)
        });
        if let Some((near, far, _, _)) = reach
            && (far <= 0.0 || near >= 0.0)
        {
            if far <= 0.0 {
                kept.push(it);
            }
            continue;
        }
        let f = whole_placed_field(s, &it)?;
        if let Some((_, _, lo, hi)) = reach
            && no_material(&Tape::new(&s.doc.g, f), &s.ctx, lo, hi)
        {
            continue;
        }
        (it.shape, it.attrs) = (s.doc.g.max(f, half), s.doc.placed_attrs(&it));
        it.instance = None;
        kept.push(it);
    }
    if kept.is_empty() {
        return Err(InkError::msg(format!("--cut {spec} removes every target")));
    }
    *items = kept;
    Ok(Cut { axis, at, removed: format!("{} {} {at}", AXES[axis], if side > 0.0 { '>' } else { '<' }) })
}

fn shortest(lo: f64, hi: f64) -> f64 {
    let mid = (lo + hi) / 2.0;
    let wide = ((hi - lo).log10().ceil() as i32).clamp(-17, 17);
    (-wide..=17)
        .map(|d| if d >= 0 { (mid * 10f64.powi(d)).round() / 10f64.powi(d) } else { (mid / 10f64.powi(-d)).round() * 10f64.powi(-d) })
        .find(|x| (lo..=hi).contains(x))
        .unwrap_or(mid)
}

fn no_material(tape: &Tape, ctx: &ink::eval::Ctx, lo: V3, hi: V3) -> bool {
    use ink::interval::I;
    let mut boxes = vec![(lo, hi, 0)];
    while let Some((lo, hi, depth)) = boxes.pop() {
        let r = ink::eval::eval_interval(tape, ctx, std::array::from_fn(|a| I::new(lo[a], hi[a])), None);
        if r.none_inside() {
            continue;
        }
        if r.all_inside() || depth == 4 {
            return false;
        }
        let mid: V3 = std::array::from_fn(|a| 0.5 * (lo[a] + hi[a]));
        for k in 0..8 {
            let pick = |a: usize, low: V3, high: V3| if k >> a & 1 == 0 { low[a] } else { high[a] };
            boxes.push((std::array::from_fn(|a| pick(a, lo, mid)), std::array::from_fn(|a| pick(a, mid, hi)), depth + 1));
        }
    }
    true
}

/// The renderer labels the boxes. Count conservative cells separately across all placements,
/// above that label if present. Never truncate a count on a small thumbnail.
fn diagnostic_counts(img: &mut [u8], w: usize, seams: usize, undecided: usize, boxed: bool) {
    if seams == 0 && undecided == 0 {
        return;
    }
    let label = format!("SEAMS {seams}+  UNDECIDED {undecided}+");
    let k = (w / 512).max(1);
    if (label.len() * 6 + 8) * k > w {
        return;
    }
    let y = img.len() / (3 * w) - if boxed { 24 * (w / 256).max(1) } else { 12 * k };
    for (i, ch) in label.chars().enumerate() {
        for (j, row) in render::glyph(ch).iter().enumerate() {
            for (x, _) in row.bytes().enumerate().filter(|(_, b)| *b == b'#') {
                for dy in 0..k {
                    let offset = (y + j * k + dy) * w + (4 + i * 6 + x) * k;
                    img[3 * offset..3 * (offset + k)].fill(70);
                }
            }
        }
    }
}
