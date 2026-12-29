use super::budget::SEEN;
use super::mesh::{MeshHow, Meshed, Playback, RES_CELLS, looks, make_meshes, moves, plan_meshes};
use super::print;
use super::target::EMPTY_CAUSE;
use crate::{Arc, Args, CliView, HashMap, InkError, Instant, Item, J, Rigid, Session, V3, Value, bounds, export, json, max_extent, measured, mesh, n, v3};
use ink::hash::MixHash;
use ink::v3::{EMPTY_BOX, box_union, mid};
use std::borrow::Cow;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// First affected placement in model order and how many others share its mesh.
/// Filter before grouping when the condition depends on the placement.
fn grouped<'a>(meshed: impl IntoIterator<Item = &'a Meshed>) -> Vec<(&'a Meshed, usize)> {
    group_by(meshed, |m| Arc::as_ptr(&m.mesh))
}

fn group_by<'a, K: Eq + std::hash::Hash>(meshed: impl IntoIterator<Item = &'a Meshed>, key: impl Fn(&Meshed) -> K) -> Vec<(&'a Meshed, usize)> {
    let mut index = HashMap::new();
    let mut groups: Vec<(&Meshed, usize)> = Vec::new();
    for m in meshed {
        let i = *index.entry(key(m)).or_insert(groups.len());
        if i == groups.len() {
            groups.push((m, 0));
        } else {
            groups[i].1 += 1;
        }
    }
    groups
}

pub(super) fn affected(label: &str, more: usize) -> String {
    match more {
        0 => format!("'{label}'"),
        1 => format!("'{label}' (+ 1 more instance)"),
        n => format!("'{label}' (+ {n} more instances)"),
    }
}

pub fn left_out_json(meshed: &[Meshed]) -> Vec<J> {
    grouped(meshed.iter().filter(|m| !m.quality.unresolved.regions.is_empty()))
        .into_iter()
        .map(|(m, more)| {
            let u = &m.quality.unresolved;
            let at = m.world_point(u.at.unwrap_or(u.regions[0].at));
            let mut entry = json!({"target": m.label, "regions": u.regions.len(), "what": left_out(u, m.quality.res, at)});
            if more > 0 {
                entry["instances"] = json!(more + 1);
            }
            entry
        })
        .collect()
}

/// The parts asked for that are left out of a picture or a file at this moment, as it says so itself.
pub(super) fn not_shown(s: &Session) -> Option<String> {
    let who: Vec<&str> = s.refused.iter().map(|(who, _)| who.as_str()).collect();
    let at = match s.doc.t_span {
        None => String::new(),
        // (An animation is refused what one of its moments is.)
        Some(_) if s.refused.iter().any(|(_, e)| e.message.starts_with("at t = ")) => " over the motion".into(),
        Some(_) => format!(" at t = {} s", measured(s.ctx.t)),
    };
    (!who.is_empty()).then(|| format!("Not shown: {} (no answer{at})", ink::lang::a_few(&who)))
}

pub(super) fn mesh_warnings(meshed: &[Meshed]) -> Vec<String> {
    grouped(meshed.iter().filter(|m| m.mesh.tris.is_empty() || m.quality.unresolved.at.is_some() || m.quality.unresolved.refused > 0.0))
        .into_iter()
        .filter_map(|(m, more)| {
            if m.mesh.tris.is_empty() {
                return Some(blank(m, more));
            }
            let q = &m.quality;
            let at = q.unresolved.at.or_else(|| m.mesh.verts.first().copied())?;
            Some(format!("{}: {}", affected(&m.label, more), left_out(&q.unresolved, q.res, m.world_point(at))))
        })
        .collect()
}

/// Each mesh left blank, once for the targets sharing it: what render says on stderr, matching
/// the blank entries in its JSON `warnings`.
pub(super) fn not_drawn(meshed: &[Meshed]) -> Vec<String> {
    grouped(meshed.iter().filter(|m| m.mesh.tris.is_empty())).into_iter().map(|(m, more)| blank(m, more)).collect()
}

/// `x` (above nothing and finite) to three significant digits, rounded down (never above `x`),
/// without trailing zeros.
pub(super) fn three_digits(x: f64) -> String {
    let digits = (2.0 - x.log10().floor()).clamp(0.0, 20.0);
    let scale = 10f64.powf(digits);
    let floored = (x * scale).floor() / scale;
    let s = format!("{:.*}", digits as usize, floored);
    match s.contains('.') {
        true => s.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => s,
    }
}

/// The --res that draws material `t` across on `m` where the CLI takes one, the res it needs and
/// the span of `m` that --res is counted across.
fn finer_res(m: &Meshed, t: f64) -> (Option<String>, f64, f64) {
    let h = m.quality.res;
    let (lo, hi) = m.place.map_or(m.quality.bounds, |p| p.aabb(m.quality.bounds.0, m.quality.bounds.1));
    let span = max_extent(lo, hi);
    // Half the thinnest (or half res when `t / 2 >= h`), to three digits rounded down (<= half):
    // above nothing, finer than res, and no more than RES_CELLS across the target.
    let half = if t / 2.0 < h { t / 2.0 } else { h / 2.0 };
    let res = (half > 0.0 && half.is_finite()).then(|| three_digits(half)).filter(|r| r.parse::<f64>().is_ok_and(|v| v > 0.0 && v <= half && v < h && span <= RES_CELLS * v));
    (res, half, span)
}

/// Why a mesh with no triangles drew nothing, for it and `more` other targets sharing it: material as
/// thin as the mesh measured it, with a --res that draws it where the CLI takes one, or an empty shape.
pub(super) fn blank(m: &Meshed, more: usize) -> String {
    let (h, t) = (m.quality.res, m.quality.unresolved.thinnest);
    let who = affected(&m.label, more);
    if !(t > 0.0 && t.is_finite()) {
        return format!("{who}: its mesh at res {} has no triangles. It is empty, or thinner than res everywhere. {EMPTY_CAUSE}", measured(h));
    }
    let (res, half, span) = finer_res(m, t);
    let fix = match res {
        Some(res) => format!("--target {} --res {res} draws it", m.label),
        None => format!(
            "drawing it needs res {} or finer, more than the {RES_CELLS} cells across its {} mm that --res takes: thicken it, or check it by (require ...) rather than by eye",
            measured(half),
            three_digits(span)
        ),
    };
    let thinner = if t < h { ", thinner than res" } else { "" };
    format!("{who}: not drawn: its mesh at res {} has no triangles, its material {} across at the thinnest{thinner}; {fix}", measured(h), measured(t))
}

fn missed_accuracy(meshed: &[Meshed], asked: Option<f64>) -> Vec<String> {
    let Some(asked) = asked.filter(|t| *t > 0.0) else { return Vec::new() };
    grouped(meshed.iter().filter(|m| m.quality.deviation.is_some_and(|d| d.max + m.off > asked)))
        .into_iter()
        .filter_map(|(m, more)| {
            let d = m.quality.deviation?;
            let at = m.world_point(d.at);
            Some(format!(
                "{}: the mesh lies up to {} from the surface (sampled, at [{}, {}, {}]), more than --accuracy {}, which bounds only \
                 how far simplifying moves the mesh at res {}: that mesh is off by this much itself, where edges, steps or walls lie \
                 closer together than res or the surface curves within a cell; a smaller --res brings it closer",
                affected(&m.label, more),
                measured(d.max + m.off),
                measured(at[0]),
                measured(at[1]),
                measured(at[2]),
                measured(asked),
                measured(m.quality.res)
            ))
        })
        .collect()
}

pub fn left_out(u: &mesh::Unresolved, h: f64, at: V3) -> String {
    let found = u.cells - u.undecided - u.untried;
    let mut what = Vec::new();
    if u.refused > 0.0 {
        what.push(format!("made at res {}, not {}: its field's bounds left more of its box to sample there than the budget pays for", measured(h), measured(u.refused)));
    }
    match u.thinnest {
        t if t > 0.0 && t < h => what.push(format!("{} cells hold material thinner than res that it leaves out ({} across at the thinnest)", u.material, measured(t))),
        _ if u.material > 0 => what.push(format!("{} cells hold material that it leaves out", u.material)),
        _ => {}
    }
    if found > u.material {
        what.push(format!("{} cells hold a gap thinner than res that it closes, so the mesh may join separate pieces", found - u.material));
    }
    if u.undecided > 0 {
        what.push(format!(
            "in {}{} cells the field's bounds could not rule out material or a gap the mesh leaves out, thinner than {} (unresolved.regions each say how thin)",
            if u.untried > 0 { "at least " } else { "" },
            u.undecided,
            measured(u.thinner_than)
        ));
    }
    if u.away > 0 {
        what.push(format!("{} of them away from its drawn surface", u.away));
    }
    if u.seams > 0 {
        what.push(format!(
            "{}{} where a select switches between two fields (a seam, as at a sweep's mitres), which bounds cannot show continuous",
            if u.untried > 0 { "at least " } else { "" },
            u.seams
        ));
    }
    let advice = if found > 0 {
        if u.seams > 0 {
            "it has holes or misses features there; use a smaller --res (seam cells stay flagged at any --res)".to_string()
        } else {
            "it has holes or misses features there; use a smaller --res".to_string()
        }
    } else if u.away > 0 {
        if u.seams > 0 {
            "it may miss features away from the surface; a smaller --res searches those finer, though seam cells stay flagged at any --res".to_string()
        } else {
            "it may miss features there; a smaller --res searches finer".to_string()
        }
    } else if u.seams > 0 {
        "it may miss features there, though bounds at select seams stay conservative at any --res; a smaller --res will not clear seam cells".to_string()
    } else if u.cells > 0 {
        format!(
            "it may miss features there; sharp corners and apexes stay flagged at any --res because bounds stay conservative there — only lower --res if a feature smaller than {} is missing",
            measured(h)
        )
    } else {
        "coarser than requested because of the sampling budget".to_string()
    };
    format!("its mesh at res {}: {} (e.g. at [{}, {}, {}]); {advice}", measured(h), what.join("; "), measured(at[0]), measured(at[1]), measured(at[2]))
}

pub(super) fn unresolved_json(m: &Meshed) -> J {
    regions_json(&m.quality.unresolved, m.place.as_ref(), m.quality.res)
}

pub(super) fn regions_json(u: &mesh::Unresolved, place: Option<&Rigid>, h: f64) -> J {
    let pt = |p: V3| v3(place.map_or(p, |r| r.apply(p)));
    let regions: Vec<J> = u
        .regions
        .iter()
        .map(|r| {
            let (lo, hi) = place.map_or((r.lo, r.hi), |p| p.aabb(r.lo, r.hi));
            json!({"lo": v3(lo), "hi": v3(hi), "cells": r.cells, "material": r.material, "gaps": r.gaps, "undecided_at_least": r.undecided, "untried": r.untried, "beside": r.beside, "seams_at_least": r.seams, "thinner_than": n(r.thinner_than),
                   "searched": n(r.searched), "thinnest": n(r.thinnest), "at": pt(r.at), "found": r.found, "groups": r.groups})
        })
        .collect();
    json!({"cells": u.cells, "material": u.material, "thinnest": n(u.thinnest), "undecided_at_least": u.undecided, "untried": u.untried, "beside": u.beside, "away": u.away, "seams_at_least": u.seams, "thinner_than": n(u.thinner_than), "searched": n(u.searched), "refused": n(u.refused),
           "drawn_within": n((2.0 * 3f64.sqrt() * h).max(u.whole_within)), "drawn_whole": {"regions": u.whole, "within": n(u.whole_within)}, "at": u.at.map(pt), "regions": regions})
}

/// Compact unresolved summary for `ink render` by default (total counts + worst region/scale);
/// pass `--verbose` for full per-region diagnostics.
pub(super) fn unresolved_summary(m: &Meshed) -> J {
    let u = &m.quality.unresolved;
    let worst = u.regions.iter().max_by(|a, b| (a.material, a.cells).cmp(&(b.material, b.cells)).then(a.thinner_than.total_cmp(&b.thinner_than)));
    match worst {
        None => json!({"cells": u.cells, "material": u.material, "region_count": 0}),
        Some(w) => json!({
            "cells": u.cells,
            "material": u.material,
            "thinner_than": n(u.thinner_than),
            "region_count": u.regions.len(),
            "seams_at_least": u.seams,
            "undecided_at_least": u.undecided,
            "worst_region": {"at": v3(m.world_point(w.at)), "cells": w.cells, "material": w.material, "thinner_than": n(w.thinner_than), "thinnest": n(w.thinnest)}
        }),
    }
}

#[derive(Default)]
struct Reports {
    objects: HashMap<usize, Report>,
    file_edges: Option<(usize, usize)>,
    /// Who shares an edge of the combined STL with another placement, and where.
    file_edge_at: Option<(String, V3)>,
}

struct Report {
    folded: Option<[usize; 2]>,
    vertices_count: usize,
    triangles: usize,
    /// Why the file's triangles are no surface, and where: in the world for an STL, which holds
    /// each placement's own triangles, else in the body's frame.
    collapsed: Option<(String, V3)>,
    analysis: mesh::Analysis,
    /// The middle of the first edge that is open or shared by more than two triangles, in the
    /// frame of `collapsed`.
    edge_at: Option<V3>,
    placed: bool,
    // Only needed for turns. Shared in the body's frame, even when placed many times.
    vertices: Option<Vec<V3>>,
    /// What a 3MF writes for this mesh (`export::three_mf_mesh`).
    file: Option<export::ThreeMfMesh>,
}

/// STL stores placed coordinates as f32. 3MF stores decimal body coordinates
/// and a separate transform. Extents and print advice must see the same points.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum PrintFormat {
    Stl,
    ThreeMf,
}

impl PrintFormat {
    fn of(path: &str) -> Option<Self> {
        if path.ends_with(".stl") {
            Some(Self::Stl)
        } else if path.ends_with(".3mf") {
            Some(Self::ThreeMf)
        } else {
            None
        }
    }

    /// A body's point as the file holds it before placing it.
    fn local(self, file: Option<&export::ThreeMfMesh>) -> fn(V3) -> V3 {
        match (self, file) {
            (Self::ThreeMf, Some(file)) if !file.full_precision => export::three_mf_vertex,
            _ => std::convert::identity,
        }
    }

    fn placed(self, p: V3) -> V3 {
        match self {
            Self::Stl => p.map(|x| x as f32 as f64),
            Self::ThreeMf => p,
        }
    }

    /// The triangles a reader of the file gets, placed.
    pub(super) fn mesh(self, m: &Meshed) -> Cow<'_, mesh::Mesh> {
        match self {
            Self::Stl => m.stl.as_deref().map_or_else(|| Cow::Owned(stl_placed_mesh(&m.mesh, m.place)), Cow::Borrowed),
            Self::ThreeMf => Cow::Owned(self.held(m, &export::three_mf_mesh(&m.mesh, &m.paint))),
        }
    }

    /// `mesh`, of a 3MF whose own mesh of `m` is `file`.
    fn held(self, m: &Meshed, file: &export::ThreeMfMesh) -> mesh::Mesh {
        let local = self.local(Some(file));
        m.mapped_from(written(m, Some(file)), |p| m.world_point(local(p)))
    }
}

/// The welded, repaired, world-placed f32 mesh written to STL for `mesh` at `place`.
pub(super) fn stl_placed_mesh(mesh: &mesh::Mesh, place: Option<Rigid>) -> mesh::Mesh {
    let mapped = mesh::Mesh {
        verts: mesh.verts.iter().copied().map(|p| place.map_or(p, |r| r.apply(p)).map(|x| x as f32 as f64)).collect(),
        tris: if place.is_some_and(|r| r.det() < 0.0) { mesh.tris.iter().map(|&[a, b, c]| [a, c, b]).collect() } else { mesh.tris.clone() },
    };
    let mut out = print::weld(&mapped);
    split_flat_stl_faces(&mut out);
    unfold_stl_faces(&mut out);
    out
}

/// At STL precision a distinct corner C can land on edge AB. Split the
/// opposite face BAD at C instead of leaving a flat ABC or opening a hole.
/// Flipping AB to CD preserves the entire rounded surface and its winding.
/// Only flip interior edges of a closed mesh, and never double an edge.
fn split_flat_stl_faces(mesh: &mut mesh::Mesh) {
    let normal = |t: [u32; 3]| ink::v3::normal(t.map(|v| mesh.verts[v as usize]));
    let flat: Vec<_> = mesh.tris.iter().enumerate().filter_map(|(i, &t)| (normal(t) == [0.; 3]).then_some(i)).collect();
    if flat.is_empty() {
        return;
    }
    let edges = |[a, b, c]: [u32; 3]| [(a, b), (b, c), (c, a)];
    let mut faces: HashMap<(u32, u32), usize, MixHash> = HashMap::with_capacity_and_hasher(3 * mesh.tris.len(), MixHash::default());
    for (i, &t) in mesh.tris.iter().enumerate() {
        for edge in edges(t) {
            if faces.insert(edge, i).is_some() {
                return;
            }
        }
    }
    if faces.keys().any(|&(a, b)| !faces.contains_key(&(b, a))) {
        return;
    }
    for i in flat {
        let mut t = mesh.tris[i];
        for _ in 0..3 {
            let [a, b, c] = t;
            let [p, q, r] = t.map(|v| mesh.verts[v as usize]);
            t.rotate_left(1);
            if !(0..3).all(|k| (p[k].min(q[k])..=p[k].max(q[k])).contains(&r[k])) {
                continue;
            }
            let j = faces[&(b, a)];
            let d = mesh.tris[j].into_iter().find(|&v| v != a && v != b).unwrap();
            let (left, right) = ([a, d, c], [c, d, b]);
            if faces.contains_key(&(c, d)) || normal(mesh.tris[j]) == [0.; 3] || normal(left) == [0.; 3] || normal(right) == [0.; 3] {
                break;
            }
            faces.remove(&(a, b));
            faces.remove(&(b, a));
            for (index, face) in [(i, left), (j, right)] {
                mesh.tris[index] = face;
                for edge in edges(face) {
                    faces.insert(edge, index);
                }
            }
            break;
        }
    }
}

/// At placed STL precision a slight near-coplanar bevel or corner can round
/// onto a neighbour's plane and double back across shared edge AB. When
/// flipping AB to CD replaces the folded pair with two consistently wound
/// positive-area triangles without doubling an edge or folding a boundary
/// neighbour, apply the flip.
fn unfold_stl_faces(mesh: &mut mesh::Mesh) {
    if !matches!(mesh::folded_faces(mesh, mesh::Coordinates::Binary, || false), Ok(Some(_))) {
        return;
    }
    let edges = |[a, b, c]: [u32; 3]| [(a, b), (b, c), (c, a)];
    let mut faces: HashMap<(u32, u32), usize, MixHash> = HashMap::with_capacity_and_hasher(3 * mesh.tris.len(), MixHash::default());
    for (i, &t) in mesh.tris.iter().enumerate() {
        for edge in edges(t) {
            if faces.insert(edge, i).is_some() {
                return;
            }
        }
    }
    if faces.keys().any(|&(a, b)| !faces.contains_key(&(b, a))) {
        return;
    }
    let limit = mesh.tris.len().min(256);
    for _ in 0..limit {
        let bad = mesh::folded_triangles(&mesh.verts, &mesh.tris, mesh::Coordinates::Binary);
        if bad.is_empty() {
            return;
        }
        let mut flipped = false;
        'pairs: for i in bad.into_iter().map(|i| i as usize) {
            let mut t = mesh.tris[i];
            for _ in 0..3 {
                let [a, b, c] = t;
                t.rotate_left(1);
                let j = faces[&(b, a)];
                if j <= i {
                    continue;
                }
                let Some(d) = mesh.tris[j].into_iter().find(|&v| v != a && v != b) else {
                    continue;
                };
                if !mesh::Coordinates::Binary.overlaps([a, b, c, d].map(|v| mesh.verts[v as usize])) {
                    continue;
                }
                if faces.contains_key(&(c, d)) || faces.contains_key(&(d, c)) {
                    continue;
                }
                let (left, right) = ([a, d, c], [c, d, b]);
                let tri_n = |f: [u32; 3]| ink::v3::normal(f.map(|v| mesh.verts[v as usize]));
                let (ni, nj) = (tri_n(mesh.tris[i]), tri_n(mesh.tris[j]));
                let n_big = if ink::v3::dot(ni, ni) >= ink::v3::dot(nj, nj) { ni } else { nj };
                let (nl, nr) = (tri_n(left), tri_n(right));
                if nl == [0.0; 3] || nr == [0.0; 3] || ink::v3::dot(nl, n_big) <= 0.0 || ink::v3::dot(nr, n_big) <= 0.0 {
                    continue;
                }
                let boundary_folds = [(nl, a, d, c), (nl, c, a, d), (nr, d, b, c), (nr, b, c, d)].iter().any(|&(nf, u, v, w)| {
                    let nb = faces[&(v, u)];
                    if nb == i || nb == j {
                        return false;
                    }
                    let nbt = mesh.tris[nb];
                    let Some(o) = nbt.into_iter().find(|&x| x != u && x != v) else {
                        return false;
                    };
                    ink::v3::dot(nf, tri_n(nbt)) < 0.0 && mesh::Coordinates::Binary.overlaps([u, v, w, o].map(|x| mesh.verts[x as usize]))
                });
                if boundary_folds {
                    continue;
                }
                faces.remove(&(a, b));
                faces.remove(&(b, a));
                for (index, face) in [(i, left), (j, right)] {
                    mesh.tris[index] = face;
                    for edge in edges(face) {
                        faces.insert(edge, index);
                    }
                }
                flipped = true;
                break 'pairs;
            }
        }
        if !flipped {
            break;
        }
    }
}

/// The mesh a 3MF holds for `m`: its own, or its repair.
fn written<'a>(m: &'a Meshed, file: Option<&'a export::ThreeMfMesh>) -> &'a mesh::Mesh {
    file.and_then(|f| f.repair.as_ref()).map_or(&m.mesh, |r| &r.0)
}

/// The first edge of `tris` not shared by exactly two of them: its ends and a triangle on it.
fn odd_edge(tris: &[[u32; 3]]) -> Option<([u32; 2], usize)> {
    let mut keys: Vec<(u64, usize)> = tris
        .iter()
        .enumerate()
        .flat_map(|(i, t)| {
            (0..3).map(move |e| {
                let (a, b) = (t[e], t[(e + 1) % 3]);
                (((a.min(b) as u64) << 32) | a.max(b) as u64, i)
            })
        })
        .collect();
    keys.sort_unstable();
    keys.chunk_by(|a, b| a.0 == b.0).find(|run| run.len() != 2).map(|run| ([(run[0].0 >> 32) as u32, run[0].0 as u32], run[0].1))
}

fn at(p: V3) -> String {
    format!("[{}, {}, {}]", measured(p[0]), measured(p[1]), measured(p[2]))
}

fn print_extents(m: &Meshed, report: &mut Report, format: PrintFormat) -> J {
    if report.triangles == 0 {
        return J::Null;
    }
    if matches!(format, PrintFormat::Stl) {
        let (lo, hi) = report.analysis.shells.iter().fold(EMPTY_BOX, |b, s| box_union(b, (s.lo, s.hi)));
        return json!({"min": v3(lo), "max": v3(hi)});
    }
    let local = format.local(report.file.as_ref());
    // 3MF rounds before placement.
    let placed = |b, p| {
        let v = m.world_point(p);
        box_union(b, (v, v))
    };
    let (lo, hi) = if m.place.is_none_or(|r| r.r == Rigid::IDENTITY.r) {
        // Translation preserves the measured extrema of the shell's triangles.
        report.analysis.shells.iter().flat_map(|s| [local(s.lo), local(s.hi)]).fold(EMPTY_BOX, placed)
    } else {
        // A rotated box can be too large. Only vertices used by triangles count.
        let mesh = written(m, report.file.as_ref());
        let vertices = report.vertices.get_or_insert_with(|| {
            let mut used = vec![false; mesh.verts.len()];
            mesh.tris.iter().flatten().for_each(|&i| used[i as usize] = true);
            mesh.verts.iter().zip(used).filter(|(_, used)| *used).map(|(&p, _)| local(p)).collect()
        });
        vertices.iter().copied().fold(EMPTY_BOX, placed)
    };
    json!({"min": v3(format.placed(lo)), "max": v3(format.placed(hi))})
}

impl Report {
    fn new(mesh: &mesh::Mesh) -> Self {
        let analysis = mesh::analyze(mesh);
        let edge_at = (analysis.boundary_edges + analysis.nonmanifold_edges > 0)
            .then(|| odd_edge(&mesh.tris))
            .flatten()
            .map(|([a, b], _)| mid(mesh.verts[a as usize], mesh.verts[b as usize]));
        Self { folded: None, analysis, edge_at, placed: false, vertices: None, file: None, vertices_count: mesh.verts.len(), triangles: mesh.tris.len(), collapsed: None }
    }

    /// What the 3MF holds for `m`, after the repair it can prove.
    fn three_mf(m: &Meshed) -> Self {
        let file = export::three_mf_mesh(&m.mesh, &m.paint);
        let mut report = Self::new(written(m, Some(&file)));
        report.collapsed = file.defect.map(|d| match d {
            export::Defect::NotFinite { vertex } => (format!("3MF vertex {vertex} is not a finite point"), m.mesh.verts[vertex].map(|x| if x.is_finite() { x } else { 0.0 })),
            export::Defect::ZeroArea { triangle, at } => (format!("3MF triangle {triangle} has zero area"), at),
        });
        let coords = if file.full_precision { mesh::Coordinates::Binary } else { mesh::Coordinates::ThreeMf };
        report.folded = mesh::folded_faces(written(m, Some(&file)), coords, ink::stop::reached).unwrap_or_default();
        report.file = Some(file);
        report
    }

    fn watertight(&self) -> bool {
        self.collapsed.is_none() && self.analysis.boundary_edges == 0 && self.analysis.nonmanifold_edges == 0
    }

    fn world(&self, m: &Meshed, p: V3) -> V3 {
        if self.placed { p } else { m.world_point(p) }
    }
}

// An STL has neither vertex indices nor instance boundaries. Audit each placement
// at file precision, and count edges across placements when they share corners.
fn stl_bytes(meshed: &[Meshed], _total: usize, header: &str, reports: &mut Reports) -> Result<Vec<u8>, InkError> {
    use rayon::prelude::*;
    // Disjoint placements need no file-wide vertex table. Use the actual
    // rounded vertices, since field bounds need not enclose every mesh corner.
    let mut boxes: Vec<(V3, V3)> = meshed
        .par_iter()
        .map(|m| {
            let mut bounds = EMPTY_BOX;
            for &v in &m.mesh.verts {
                let p = PrintFormat::Stl.placed(m.world_point(v));
                if !p.iter().all(|x| x.is_finite()) {
                    return Err(InkError::msg("STL coordinates exceed float32 range. Move the part closer to the origin or export 3MF."));
                }
                bounds = box_union(bounds, (p, p));
            }
            Ok(bounds)
        })
        .collect::<Result<_, _>>()?;
    boxes.sort_unstable_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    let overlap =
        boxes.iter().enumerate().any(|(i, (lo, hi))| boxes[i + 1..].iter().take_while(|(a, _)| a[0] <= hi[0]).any(|(a, b)| (1..3).all(|k| a[k] <= hi[k] && b[k] >= lo[k])));
    let prepared: Vec<(Option<Cow<mesh::Mesh>>, Report, Vec<u8>)> = meshed
        .par_iter()
        .map(|m| {
            let mesh = PrintFormat::Stl.mesh(m);
            let mut report = Report::new(&mesh);
            // Already welded and rounded by PrintFormat::Stl, including any split faces.
            if m.stl.is_none() {
                report.folded = mesh::folded_faces(&mesh, mesh::Coordinates::Binary, ink::stop::reached).unwrap_or_default();
            }
            report.placed = true;
            report.collapsed = stl_collapse(m, &mesh);
            let facets = export::stl_facets(&mesh);
            (overlap.then_some(mesh), report, facets)
        })
        .collect();
    let mut ids: HashMap<[u32; 3], u32, MixHash> = HashMap::default();
    let mut tris = Vec::new();
    let mut shared = false;
    let mut separate = (0, 0);
    let mut points = Vec::new();
    let mut owners = Vec::new();
    let mut chunks = Vec::with_capacity(prepared.len());
    for (k, (m, (mesh, report, facets))) in meshed.iter().zip(prepared).enumerate() {
        separate.0 += report.analysis.boundary_edges;
        separate.1 += report.analysis.nonmanifold_edges;
        reports.objects.insert(std::ptr::from_ref(m) as usize, report);
        if let Some(mesh) = mesh {
            let first = ids.len();
            let map: Vec<_> = mesh
                .verts
                .iter()
                .map(|p| {
                    let next = ids.len() as u32;
                    *ids.entry(p.map(|x| ((x as f32) + 0.0).to_bits())).or_insert_with(|| {
                        points.push(*p);
                        next
                    })
                })
                .collect();
            shared |= ids.len() - first < map.len();
            tris.extend(mesh.tris.iter().map(|t| t.map(|i| map[i as usize])));
            owners.resize(tris.len(), k);
        }
        chunks.push(facets);
    }
    let bytes = export::stl_from_chunks(&chunks, header);
    if shared {
        let counts = mesh::edge_counts(&tris);
        reports.file_edges = (counts != separate).then_some(counts);
        if reports.file_edges.is_some_and(|counts| counts != (0, 0)) {
            reports.file_edge_at = odd_edge(&tris).map(|([a, b], t)| (meshed[owners[t]].label.clone(), mid(points[a as usize], points[b as usize])));
        }
    }
    Ok(bytes)
}

/// Why the triangles an STL holds for `m` are not its surface, and where. Rounding to float32
/// may merge corners: the triangles that lose one are left out (`print::weld`), which must leave
/// as many shells and handles as the same merge of the exact corners does.
fn stl_collapse(m: &Meshed, mesh: &mesh::Mesh) -> Option<(String, V3)> {
    let corners = |t: &[u32; 3]| t.map(|i| mesh.verts[i as usize]);
    if mesh.tris.is_empty() {
        let first = m.mesh.tris.first()?;
        return Some(("STL has no surviving surface".into(), m.world_point(m.mesh.verts[first[0] as usize])));
    }
    if let Some((i, t)) = mesh.tris.iter().enumerate().find(|(_, t)| ink::v3::normal(corners(t)) == [0.0; 3]) {
        let p = corners(t);
        return Some((format!("STL triangle {i} has zero area"), std::array::from_fn(|a| (p[0][a] + p[1][a] + p[2][a]) / 3.0)));
    }
    if mesh.tris.len() == m.mesh.tris.len() {
        return None;
    }
    let exact = print::weld(&m.world());
    if exact.tris.len() == mesh.tris.len() || export::topology(&exact) == export::topology(mesh) {
        return None;
    }
    let lost = m.mesh.tris.iter().map(|t| t.map(|i| m.world_point(m.mesh.verts[i as usize]))).find(|p| {
        let f = p.map(|q| PrintFormat::Stl.placed(q));
        p[0] != p[1] && p[1] != p[2] && p[2] != p[0] && (f[0] == f[1] || f[1] == f[2] || f[2] == f[0])
    })?;
    Some(("STL loses triangles to float32 rounding that change its shells or holes".into(), lost[0]))
}

impl Reports {
    /// An STL's report is of each placement's own triangles, any other's of the mesh placements share.
    fn key(m: &Meshed, format: Option<PrintFormat>) -> usize {
        if format == Some(PrintFormat::Stl) { std::ptr::from_ref(m) as usize } else { Arc::as_ptr(&m.mesh) as usize }
    }

    fn of(&self, m: &Meshed, format: Option<PrintFormat>) -> Option<&Report> {
        self.objects.get(&Self::key(m, format))
    }
}

fn report_for<'a>(m: &Meshed, cache: &'a mut Reports, format: Option<PrintFormat>) -> &'a mut Report {
    cache.objects.entry(Reports::key(m, format)).or_insert_with(|| match format {
        Some(PrintFormat::Stl) => panic!("STL analyzed while writing"),
        Some(PrintFormat::ThreeMf) => Report::three_mf(m),
        None => Report::new(&m.mesh),
    })
}

fn topology_groups<'a>(meshes: &'a [Meshed], format: Option<PrintFormat>, cache: &Reports) -> Vec<(&'a Meshed, usize)> {
    if format != Some(PrintFormat::Stl) {
        return grouped(meshes);
    }
    group_by(meshes, |m| {
        let r = &cache.objects[&(std::ptr::from_ref(m) as usize)];
        (Arc::as_ptr(&m.mesh), r.collapsed.is_some(), r.analysis.boundary_edges, r.analysis.nonmanifold_edges)
    })
}

/// What is wrong with the surface the file holds for `m`, with where, and whether a finer mesh
/// is worth trying for it.
fn topology_issue(m: &Meshed, report: &Report, more: usize) -> Option<(String, bool)> {
    if let Some((what, p)) = &report.collapsed {
        let p = at(report.world(m, *p));
        return Some(match report.placed {
            true => (format!("STL has no surviving surface or contains zero-area triangles ({what} at {p}). Check the geometry and float32 precision, or use 3MF"), false),
            false => (format!("{what} at {p}, which no merge of its vertices removes without changing the surface. Check the geometry there"), true),
        });
    }
    let an = &report.analysis;
    if an.boundary_edges == 0 && an.nonmanifold_edges == 0 {
        return None;
    }
    let edges = |n, kind| format!("{n} {kind} edge{}", if n == 1 { "" } else { "s" });
    let each = if more > 0 { " per instance" } else { "" };
    let place = report.edge_at.map_or(String::new(), |p| format!(", e.g. at {}", at(report.world(m, p))));
    Some((format!("mesh is not watertight ({} and {}{each}){place}", edges(an.boundary_edges, "boundary"), edges(an.nonmanifold_edges, "nonmanifold")), true))
}

/// Material this many times thinner than res is read as tapering to nothing rather than as a thin wall.
const TAPER: f64 = 16.0;

/// Where `m`'s mesh leaves material out, how thin it is there, and what would draw it.
fn omitted(m: &Meshed) -> String {
    let u = &m.quality.unresolved;
    let region = u.regions.iter().filter(|r| r.material > 0).min_by(|a, b| a.thinnest.total_cmp(&b.thinnest));
    let place = region.map(|r| r.at).or(u.at).map_or(String::new(), |p| format!(", e.g. at {}", at(m.world_point(p))));
    let t = region.map(|r| r.thinnest).filter(|t| *t > 0.0 && t.is_finite()).unwrap_or(u.thinnest);
    if !(t > 0.0 && t.is_finite()) {
        return format!("{place}. Check the geometry there and try a smaller --res");
    }
    let accept = "or export without --strict to accept the loss";
    let fix = match finer_res(m, t) {
        // Material far thinner than res is a taper, not a wall: a finer mesh finds it thinner still.
        (res, ..) if t < m.quality.res / TAPER => format!(
            "it tapers away there, and a taper to nothing is left out at any --res{}. Truncate or thicken it, {accept}",
            res.map_or(String::new(), |res| format!(" (--res {res} draws it only if it is no thinner anywhere)"))
        ),
        (Some(res), ..) => format!("a smaller --res draws it: --res {res}"),
        (None, half, span) => format!(
            "no --res draws it: it needs res {} or finer, more than the {RES_CELLS} cells across its {} mm that --res takes. Thicken or truncate it there, {accept}",
            measured(half),
            three_digits(span)
        ),
    };
    format!("{place} ({} across at the thinnest); {fix}", measured(t))
}

fn check_strict(path: &str, meshes: &[Meshed], cache: &mut Reports) -> Result<(), InkError> {
    let mut issues = Vec::new();
    let format = PrintFormat::of(path);
    // A finer mesh is worth trying for an open or pinched surface. Each other issue says its own fix.
    let mut finer = false;
    if cache.file_edges.is_some_and(|counts| counts != (0, 0)) {
        let place = cache.file_edge_at.as_ref().map_or(String::new(), |(who, p)| format!(": '{who}' shares an edge with another placement at {}", at(*p)));
        issues.push(format!("combined STL is not watertight across placements{place}"));
        finer = true;
    }
    for (m, more) in topology_groups(meshes, format, cache) {
        if let Some((issue, res)) = topology_issue(m, report_for(m, cache, format), more) {
            issues.push(format!("{}: {issue}", affected(&m.label, more)));
            finer |= res;
        }
    }
    for (m, more) in grouped(meshes.iter().filter(|m| m.quality.unresolved.material > 0)) {
        let cells = m.quality.unresolved.material;
        let unit = if cells == 1 { "cell" } else { "cells" };
        let each = if more > 0 { " per instance" } else { "" };
        issues.push(format!("{}: mesh omits material in {cells} {unit}{each} at res {}{}", affected(&m.label, more), measured(m.quality.res), omitted(m)));
    }
    if issues.is_empty() {
        return Ok(());
    }
    let advice = if finer { " Check the geometry and try a smaller --res." } else { "" };
    Err(InkError::msg(format!("--strict refused {path}. No files written. {}.{advice}", issues.join(". "))))
}

/// What printing the shells of the file's `m` may do, where it is closed and has several.
fn shell_hint(m: &Meshed, report: &Report, format: PrintFormat) -> Option<String> {
    if !report.watertight() || report.analysis.shells.len() < 2 {
        return None;
    }
    let mesh = report.file.as_ref().map_or_else(|| format.mesh(m), |file| Cow::Owned(format.held(m, file)));
    mesh::printability::print_shells(&mesh).and_then(|s| s.warning())
}

fn mesh_report(m: &Meshed, cache: &mut Reports, format: Option<PrintFormat>, shells: Option<String>) -> J {
    let report = report_for(m, cache, format);
    let an = &report.analysis;
    let q = &m.quality;
    let mut r = json!({"target": m.label, "res": n(q.res), "vertices": report.vertices_count, "triangles": report.triangles,
           "uniform_triangles": q.uniform_triangles,
           "watertight": report.watertight(),
           "boundary_edges": an.boundary_edges, "nonmanifold_edges": an.nonmanifold_edges,
           "shells": an.shells.len(), "mesh_volume": n(an.volume), "mesh_area": n(an.area)});
    if let Some(d) = q.deviation {
        let place = |p: V3| v3(m.world_point(p));
        r["deviation"] = json!({"max": n(d.max + m.off), "at": place(d.at), "simplified_within": n(q.tol), "simplification": n(q.moved),
            "beyond": d.beyond, "beyond_at": d.first_beyond.map(place), "reach": n(2.0 * q.res)});
    }
    r["unresolved"] = unresolved_json(m);
    if let Some(pair) = report.folded {
        r["folded_faces"] = json!(pair);
    }
    if let Some(removed) = report.file.as_ref().map(|f| f.removed).filter(|n| *n > 0) {
        r["collapsed_triangles_removed"] = json!(removed);
    }
    if an.nonmanifold_edges > 0 {
        r["hint"] = json!(format!("Features about one cell ({}) wide pinch into shared edges. Mesh at a smaller --res", measured(q.res)));
    }
    if let Some(format) = format {
        // An intentional gap can be perfectly reproduced. Keep the print
        // hint separate from export defects and use the file's coordinates.
        if let Some(issue) = shells {
            r["hint"] = json!(issue);
        }
        r["mesh_extents"] = print_extents(m, report, format);
    }
    r
}

// Stage strict and paired exports beside their destinations before replacing any files.
// Two renames cannot be atomic together, so report which one succeeded on a late error.
struct Staged {
    temp: PathBuf,
    destination: PathBuf,
}

impl Staged {
    fn check(path: &Path) -> io::Result<Option<fs::Metadata>> {
        let existing = match path.symlink_metadata() {
            Ok(m) => Some(m),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if let Some(m) = &existing {
            if !m.is_file() || m.permissions().readonly() {
                return Err(io::Error::other("expected a writable regular file"));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if m.nlink() > 1 {
                    return Err(io::Error::other("expected a file without hard links"));
                }
            }
            let mut check = fs::OpenOptions::new();
            check.write(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                // GENERIC_WRITE | DELETE. A viewer can allow writes but block replacement.
                check.access_mode(0x4000_0000 | 0x0001_0000);
            }
            check.open(path)?;
        }
        Ok(existing)
    }

    fn new(destination: PathBuf, index: usize, existing: Option<fs::Metadata>) -> io::Result<(fs::File, Self)> {
        if existing.is_none()
            && let Some(dir) = destination.parent()
        {
            fs::create_dir_all(dir)?;
        }
        let temp = destination.with_file_name(format!(".ink-{}-{index}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        if existing.is_some() {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&temp)?;
        let staged = Self { temp, destination };
        #[cfg(unix)]
        if let Some(m) = existing {
            use std::os::unix::fs::PermissionsExt;
            // Creation applies umask. Only a new destination should inherit that restriction.
            file.set_permissions(fs::Permissions::from_mode(m.permissions().mode() & 0o777))?;
        }
        Ok((file, staged))
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.temp.as_os_str().is_empty() {
            _ = fs::remove_file(&self.temp);
        }
    }
}

fn stage(paths: &[String]) -> Result<Vec<(fs::File, Staged)>, InkError> {
    let fail = |p: &str, e| InkError::msg(format!("cannot stage {p}: {e}"));
    // Resolve parents only. The final component must still be checked for links.
    let prepare = |p: &str| -> io::Result<(PathBuf, Option<fs::Metadata>)> {
        let path = std::path::absolute(p)?;
        for parent in path.ancestors().skip(1) {
            // A dangling link exists even when its target does not. Require it to
            // resolve now, before making directories for either output.
            match parent.symlink_metadata() {
                Ok(_) => {
                    let dir = parent.canonicalize()?;
                    let tail = path.strip_prefix(parent).unwrap();
                    // Creating a missing directory before ".." could turn a missing
                    // destination into an existing file after the checks have run.
                    if tail.components().any(|part| part == std::path::Component::ParentDir) {
                        return Err(io::Error::other("the directory before '..' must already exist"));
                    }
                    let destination = dir.join(tail);
                    let existing = Staged::check(&destination)?;
                    return Ok((destination, existing));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("cannot resolve output directory"))
    };
    let check = |p: &str| prepare(p).map_err(|e| fail(p, e));
    let checked = paths.iter().map(|p| check(p)).collect::<Result<Vec<_>, _>>()?;
    if let [a, b] = checked.as_slice()
        && (a.0.starts_with(&b.0) || b.0.starts_with(&a.0))
    {
        return Err(InkError::msg("one --out cannot be a directory of the other"));
    }
    checked.into_iter().enumerate().map(|(i, (p, old))| Staged::new(p, i, old).map_err(|e| fail(&paths[i], e))).collect()
}

pub(crate) fn cmd_mesh(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let default = [format!("out/{}.3mf", s.stem())];
    let paths = a.opts.get("out").map_or(default.as_slice(), Vec::as_slice);
    let out = &paths[0];
    let pair = paths.len() == 2;
    let strict = a.flag("strict")?;
    let check = if a.flag("print-check")? {
        if PrintFormat::of(out).is_none() {
            return Err(InkError::msg("--print-check needs .stl or .3mf output"));
        }
        Some(print::print_opts(a)?)
    } else {
        if let Some(k) = ["max-overhang", "max-bridge", "layer-height", "bead-width"].into_iter().find(|k| a.get(k).is_some()) {
            return Err(InkError::msg(format!("--{k} needs --print-check on mesh")));
        }
        None
    };
    let t0 = Instant::now();
    let mut items = s.items(a)?;
    if PrintFormat::of(out).is_some()
        && let [it] = items.as_mut_slice()
    {
        let plan = ink::lang::print_plan::PrintPlan::read(&s.doc, it).map_err(InkError::msg)?;
        plan.place(s, it)?;
    }
    let paint = pair || !out.ends_with(".stl");
    let stl = pair || out.ends_with(".stl");
    let how = if out.ends_with(".glb") { SEEN } else { MeshHow { measure: true, paint, paint_color_only: paint, stl, ..MeshHow::PRINT } };
    let mut plan = plan_meshes(s, a, &items, &how)?;
    let playback = std::mem::take(&mut plan.playback);
    items.retain(|it| !s.refused.iter().any(|(who, _)| *who == it.label));
    if let (true, Some((who, e))) = (strict, s.refused.first()) {
        return Err(ink::lang::not_available(who, e));
    }
    let n_targets = plan.targets.len();
    let staged = if pair || strict { stage(paths)? } else { vec![] };
    if pair {
        plan.add_stl(s, how.paint_color_only);
    }
    let (meshed, budget) = make_meshes(s, a, plan, &how)?;
    let made = check.and_then(|opts| print::made(s, &items, opts));
    let mesh_ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut write = |path: &str, meshes: &[Meshed], staged: Option<fs::File>| -> Result<J, InkError> {
        let mut cache = Reports::default();
        let mut warnings = budget.as_ref().map_or_else(Vec::new, |b| b.warnings());
        if PrintFormat::of(path).is_some() && items.len() > 1 && check.is_none() {
            for it in &items {
                let plan = ink::lang::print_plan::PrintPlan::read(&s.doc, it).map_err(InkError::msg)?;
                if plan.orient.is_some_and(|o| o != ink::lang::print_plan::Orientation::AsPlaced) {
                    warnings.push(format!("The assembly stays together. Export --target {} separately for its stated print rotation.", it.label));
                }
            }
        }
        if strict && !path.ends_with(".stl") {
            check_strict(path, meshes, &mut cache)?;
        }
        let bytes = encode(s, &items, &playback, path, meshes, &mut warnings, &mut cache)?;
        if strict && path.ends_with(".stl") {
            check_strict(path, meshes, &mut cache)?;
        }
        if ink::stop::reached() {
            return Err(InkError::time_limit("checking exported triangles"));
        }
        let len = bytes.len();
        match staged {
            Some(mut file) => file.write_all(&bytes).map_err(|e| InkError::msg(format!("cannot stage {path}: {e}")))?,
            None => export::write(path, &bytes).map_err(|e| InkError::msg(format!("cannot write {path}: {e}")))?,
        }
        drop(bytes);
        let advice = check.map(|opts| {
            let format = PrintFormat::of(path);
            let folds: Vec<_> = meshes.iter().map(|m| report_for(m, &mut cache, format).folded).collect();
            print::advice(s, &items, meshes, opts, format, made.as_ref(), &mut warnings, &folds)
        });
        let mut r = file_report(&items, a, path, len, (!pair).then_some(mesh_ms), meshes, warnings, &mut cache)?;
        r["sources"] = json!(format!("{:032x}", s.doc.sources()));
        if let Some(advice) = advice {
            r["print_check"] = advice;
        }
        Ok(r)
    };
    if staged.is_empty() {
        return write(out, &meshed, None);
    }
    let (painted, bare) = meshed.split_at(n_targets);
    let mut reports = Vec::new();
    for (path, (file, temp)) in paths.iter().zip(staged) {
        if ink::stop::reached() {
            return Err(InkError::time_limit("the mesh export"));
        }
        let meshes = if path.ends_with(".stl") && !bare.is_empty() { bare } else { painted };
        reports.push((temp, write(path, meshes, Some(file))?));
    }
    if ink::stop::reached() {
        return Err(InkError::time_limit("the mesh export"));
    }
    let mut outputs = Vec::new();
    for (i, (mut file, report)) in reports.into_iter().enumerate() {
        if let Err(e) = fs::rename(&file.temp, &file.destination) {
            let written = match (pair, i) {
                (false, _) => "no file written".to_string(),
                (true, 0) => "neither file written".to_string(),
                _ => format!("already wrote {out}"),
            };
            return Err(InkError::msg(format!("cannot write {}: {e}, {written}", paths[i])));
        }
        file.temp.clear();
        if !pair {
            return Ok(report);
        }
        outputs.push(report);
    }
    Ok(json!({"mesh_ms": n(mesh_ms), "outputs": outputs}))
}

fn encode(s: &mut Session, items: &[Item], playback: &Playback, out: &str, meshed: &[Meshed], warnings: &mut Vec<String>, cache: &mut Reports) -> Result<Vec<u8>, InkError> {
    let short = |v: f64| format!("{v:.3e}").parse::<f64>().map_or(String::new(), |v| v.to_string());
    let note = |m: &Meshed| {
        let q = &m.quality;
        let dev = q.deviation.map_or(String::new(), |d| format!(" dev {} (sampled)", short(d.max + m.off)));
        format!("{}: res {}{dev}", m.label, short(q.res))
    };
    let bytes = if out.ends_with(".stl") {
        let total: usize = meshed.iter().map(|m| m.mesh.tris.len()).sum();
        if total > 50_000_000 {
            return Err(InkError::msg(format!("{total} triangles is too many for STL (no instancing); write .3mf instead")));
        }
        let header = if meshed.len() == 1 { note(&meshed[0]) } else { format!("{} objects", meshed.len()) };
        let header = not_shown(s).map_or(header.clone(), |gone| format!("{gone}; {header}"));
        stl_bytes(meshed, total, &header, cache)?
    } else if out.ends_with(".3mf") {
        let mut index: HashMap<usize, usize> = HashMap::new();
        let mut uniques: Vec<&Meshed> = Vec::new();
        let mut placed = Vec::new();
        for m in meshed {
            let key = Arc::as_ptr(&m.mesh) as usize;
            let k = *index.entry(key).or_insert_with(|| {
                uniques.push(m);
                uniques.len() - 1
            });
            placed.push(export::Placed { object: k, name: &m.label, transform: m.place.map(|p| (p.r, p.t)) });
        }
        let objs: Vec<export::Object> = uniques.iter().map(|m| export::Object { name: &m.label, mesh: &m.mesh, colors: &m.colors, paint: &m.paint }).collect();
        let gone = not_shown(s).map_or(String::new(), |gone| gone + "; ");
        let description = format!("{gone}mm; {}", uniques.iter().map(|m| note(m)).collect::<Vec<_>>().join("; "));
        // Prepare 3MF repair/topology reports for distinct meshes in parallel before encoding.
        let missing: Vec<&Meshed> = uniques.iter().copied().filter(|m| !cache.objects.contains_key(&(Arc::as_ptr(&m.mesh) as usize))).collect();
        if missing.len() > 1 {
            use rayon::prelude::*;
            let built: Vec<(usize, Report)> = missing.par_iter().map(|m| (Arc::as_ptr(&m.mesh) as usize, Report::three_mf(m))).collect();
            for (k, r) in built {
                cache.objects.insert(k, r);
            }
        }
        // The report and the file hold one answer: what `Report::three_mf` prepared is what is written.
        let files: Vec<export::ThreeMfMesh> = uniques.iter().map(|m| report_for(m, cache, Some(PrintFormat::ThreeMf)).file.take().expect("3MF prepared once")).collect();
        let bytes = export::three_mf_prepared(&objs, &files, &placed, &description);
        for (m, file) in uniques.iter().zip(files) {
            report_for(m, cache, Some(PrintFormat::ThreeMf)).file = Some(file);
        }
        bytes
    } else if out.ends_with(".glb") {
        glb_bytes(s, items, playback, meshed, warnings)
    } else {
        return Err(InkError::msg("--out must end in .stl, .3mf or .glb"));
    };
    Ok(bytes)
}

pub(super) fn fold_warning([i, j]: [usize; 2]) -> String {
    format!("Folded mesh. Triangles {i} and {j} overlap on the same side of a shared edge. Inspect before printing.")
}

fn file_report(items: &[Item], a: &Args, out: &str, bytes: usize, mesh_ms: Option<f64>, meshed: &[Meshed], first: Vec<String>, cache: &mut Reports) -> Result<J, InkError> {
    let format = PrintFormat::of(out);
    use rayon::prelude::*;
    meshed.iter().for_each(|m| _ = report_for(m, cache, format));
    let shells: Vec<Option<String>> = meshed.par_iter().map(|m| shell_hint(m, cache.of(m, format)?, format?)).collect();
    let objects: Vec<J> = meshed.iter().zip(shells).map(|(m, shells)| mesh_report(m, cache, format, shells)).collect();
    let mut r = json!({"out": out, "bytes": bytes});
    if let Some(ms) = mesh_ms {
        r["mesh_ms"] = n(ms);
    }
    r["instances"] = json!(meshed.len());
    let groups = grouped(meshed);
    r["distinct_meshes"] = json!(groups.len());
    let mut warnings = Vec::new();
    let (mut bad, mut boundary, mut nonmanifold) = (0, 0, 0);
    for (m, more) in topology_groups(meshed, format, cache) {
        let report = report_for(m, cache, format);
        let Some((issue, _)) = topology_issue(m, report, more) else { continue };
        let an = &report.analysis;
        bad += more + 1;
        boundary += an.boundary_edges * (more + 1);
        nonmanifold += an.nonmanifold_edges * (more + 1);
        let w = format!("{}: {issue}. Use for viewing only. Check the geometry and try a smaller --res before printing.", affected(&m.label, more));
        eprintln!("warning: {out}: {w}");
        warnings.push(w);
    }
    if let Some(counts) = cache.file_edges {
        warnings.push("STL placements share edges. Check the combined file before printing.".into());
        (boundary, nonmanifold) = counts;
    }
    r["watertight"] = json!(bad == 0 && boundary == 0 && nonmanifold == 0);
    r["non_watertight_instances"] = json!(bad);
    r["boundary_edges"] = json!(boundary);
    r["nonmanifold_edges"] = json!(nonmanifold);
    if out.ends_with(".glb") {
        use std::sync::atomic::Ordering::Relaxed;
        r["meshes_cached"] = json!(ink::seen::HITS.load(Relaxed));
        r["meshes_made"] = json!(ink::seen::MADE.load(Relaxed));
    }
    for m in meshed {
        if let Some(pair) = report_for(m, cache, format).folded {
            warnings.push(format!("'{}': {}", m.label, fold_warning(pair)));
        }
    }
    warnings.extend(first);
    warnings.extend(mesh_warnings(meshed));
    warnings.extend(missed_accuracy(meshed, a.f64("accuracy")?));
    let emitted: std::collections::HashSet<&str> = meshed.iter().map(|m| m.label.as_str()).collect();
    warnings.extend(items.iter().filter(|it| !emitted.contains(it.label.as_str())).map(|it| format!("{}: empty target; the file has no triangles of it", it.label)));
    if !warnings.is_empty() {
        r["warnings"] = json!(warnings);
    }
    r["objects"] = J::Array(objects);
    Ok(r)
}

fn glb_bytes(s: &mut Session, items: &[Item], playback: &Playback, meshed: &[Meshed], warnings: &mut Vec<String>) -> Vec<u8> {
    use ink::gltf::{GlbMesh, GlbNode, GlbScene, Shape};
    let by_label: HashMap<&str, &Item> = items.iter().map(|it| (it.label.as_str(), it)).collect();
    let parts: Vec<(&Item, bool)> = meshed
        .iter()
        .map(|m| {
            let it = by_label[m.label.as_str()];
            (it, m.place.is_some() && moves(s, it))
        })
        .collect();
    let span = s.doc.t_span.unwrap_or((0.0, 1.0));
    let any_moves = parts.iter().any(|p| p.1);
    let mut bodies = serde_json::Map::new();
    let mut owned: Vec<(String, &Meshed, Vec<[f32; 3]>)> = Vec::new();
    let mut index: HashMap<usize, usize> = HashMap::new();
    for (m, more) in grouped(meshed) {
        let it = by_label[m.label.as_str()];
        let (name, attrs) = match &it.instance {
            Some((body, _)) if m.place.is_some() => (body.clone(), it.attrs.clone()),
            _ => (m.label.clone(), s.doc.placed_attrs(it)),
        };
        let field = match &it.instance {
            Some(_) if m.place.is_some() => it.shape,
            _ => s.doc.placed_field(it),
        };
        if ink::claims::reads_t(s, &[field]) {
            warnings.push(format!("{}: its shape changes over t; the GLB has it as it is at t = {} (its placement moves)", affected(&m.label, more), measured(s.ctx.t)));
        }
        index.insert(Arc::as_ptr(&m.mesh) as usize, owned.len());
        owned.push((name.clone(), m, looks(s, &attrs, &m.paint_at)));
        bodies.insert(name, glb_attrs(s, &attrs));
    }
    let mut nodes = Vec::new();
    for (m, &(it, moves)) in meshed.iter().zip(&parts) {
        let key = Arc::as_ptr(&m.mesh) as usize;
        let name = &owned[index[&key]].0;
        let motion = match (&it.instance, moves) {
            (Some((_, xf)), true) => Some(s.placements_at(xf, &playback.contexts).map(|at| (at.r, at.t)).collect()),
            _ => None,
        };
        let extras = match s.doc.body(name).and_then(|b| b.of.clone()) {
            Some(of) => json!({"body": name, "of": of}),
            None => json!({"body": name}),
        };
        nodes.push(GlbNode { name: &m.label, shape: Shape::Mesh(index[&key]), place: m.place.map(|r| (r.r, r.t)), motion, extras: extras.to_string() });
    }
    let meshes: Vec<GlbMesh> = owned.iter().map(|(name, m, looks)| GlbMesh { name, mesh: &m.mesh, colors: &m.colors, normals: &m.normals, looks, paint: &m.paint }).collect();
    let mut info = json!({"file": s.stem(), "units": "mm", "up": "z", "bodies": bodies});
    if any_moves {
        info["span"] = bounds(span.0, span.1);
        warnings.extend_from_slice(&playback.warnings);
    }
    if let Some(gone) = not_shown(s) {
        info["not_shown"] = json!(gone);
    }
    let left = left_out_json(meshed);
    if !left.is_empty() {
        info["left_out"] = json!(left);
    }
    let times = if any_moves { playback.times.iter().map(|t| t - span.0).collect() } else { vec![] };
    let scene = GlbScene { meshes, nodes, times, flip_times: Vec::new(), extras: json!({"ink": info}).to_string() };
    ink::gltf::glb(&scene)
}

pub fn glb_attrs(s: &Session, attrs: &ink::lang::Attrs) -> J {
    let mut out = serde_json::Map::new();
    for (k, v) in attrs.iter() {
        let j = match v {
            Value::Str(x) => json!(x),
            Value::Field(f, _) => match s.doc.g.as_const(*f) {
                Some(c) => n(c),
                None => continue,
            },
            Value::Data(d) => d.value().clone(),
            _ => continue,
        };
        out.insert(k.clone(), j);
    }
    J::Object(out)
}

#[cfg(test)]
mod tests {
    use super::super::mesh::Quality;
    use super::*;
    use crate::Mesh;

    fn record(label: &str, shared: &Arc<Mesh>, unresolved: mesh::Unresolved) -> Meshed {
        Meshed {
            label: label.into(),
            mesh: shared.clone(),
            colors: Default::default(),
            normals: Default::default(),
            paint_at: Default::default(),
            paint: Default::default(),
            quality: Arc::new(Quality { res: 0.5, tol: 0.0, uniform_triangles: 0, moved: 0.0, deviation: None, unresolved, bounds: ([0.0; 3], [1.0; 3]) }),
            place: None,
            off: 0.0,
            stl: None,
        }
    }

    #[test]
    fn stl_splits_the_opposite_face_when_rounding_puts_a_corner_on_an_edge() {
        // A tetrahedron with vertex 2 just off edge 0-1 until float32 rounding.
        let mesh = Arc::new(Mesh {
            verts: vec![[0., 0., 1.], [2., 0., 1.], [1., 0., 1. + f64::EPSILON], [0., 1., 1.], [0., 0., 2.]],
            tris: vec![[0, 1, 2], [1, 0, 3], [2, 1, 4], [0, 2, 4], [3, 0, 4], [1, 3, 4]],
        });
        let m = record("split", &mesh, Default::default());
        let rounded = PrintFormat::Stl.mesh(&m);
        assert_eq!(export::topology(&rounded), export::topology(&mesh));
        assert_eq!(rounded.tris.len(), 6);
        assert_eq!(stl_collapse(&m, &rounded), None);
        let mut reports = Reports::default();
        let bytes = stl_bytes(std::slice::from_ref(&m), 6, "", &mut reports).unwrap();
        check_strict("split.stl", std::slice::from_ref(&m), &mut reports).unwrap();
        assert_eq!(bytes.len(), 84 + 6 * 50);
        assert!(bytes[84..].as_chunks::<50>().0.iter().all(|face| face[..12] != [0; 12]));
    }

    #[test]
    fn mesh_warnings_count_open_and_nonmanifold_edges_per_placement() {
        let open = Arc::new(Mesh { verts: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], tris: vec![[0, 1, 2]] });
        // Two tetrahedra sharing only edge 0-1. No boundary edges, one pinched edge.
        let pinched = Arc::new(Mesh {
            verts: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]],
            tris: vec![[0, 1, 2], [0, 3, 1], [1, 3, 2], [0, 2, 3], [0, 1, 4], [0, 5, 1], [1, 5, 4], [0, 4, 5]],
        });
        let meshes = [("a", &open), ("c", &pinched), ("b", &open), ("d", &pinched)].map(|(name, mesh)| record(name, mesh, Default::default()));
        let d = file_report(&[], &Args::parse(&["mesh".into()]), "test.glb", 0, None, &meshes, vec!["other".into()], &mut Reports::default()).unwrap();
        assert_eq!(d["watertight"], false);
        assert_eq!(d["boundary_edges"], 6);
        assert_eq!(d["nonmanifold_edges"], 2);
        assert_eq!(d["non_watertight_instances"], 4);
        let w = d["warnings"].as_array().unwrap();
        assert_eq!(w.len(), 3);
        assert!(w[0].as_str().unwrap().contains("'a' (+ 1 more instance)") && w[0].as_str().unwrap().contains("3 boundary edges"), "{w:?}");
        assert!(w[1].as_str().unwrap().contains("'c' (+ 1 more instance)") && w[1].as_str().unwrap().contains("1 nonmanifold edge per instance"), "{w:?}");
        assert_eq!(w[2], "other");

        let error = check_strict("test.glb", &meshes, &mut Reports::default()).unwrap_err().message;
        assert!(error.contains("'a' (+ 1 more instance)") && error.contains("3 boundary edges"), "{error}");
        assert!(error.contains("'c' (+ 1 more instance)") && error.contains("1 nonmanifold edge per instance") && error.contains("smaller --res"), "{error}");
        // Each says where: the first open edge and the pinched one both run from the origin along x.
        assert_eq!(error.matches("e.g. at [0.5, 0.0, 0.0]").count(), 2, "{error}");
    }

    #[test]
    fn a_strict_refusal_locates_a_pinched_edge_where_a_mirrored_placement_puts_it() {
        let pinched = Arc::new(Mesh {
            verts: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]],
            tris: vec![[0, 1, 2], [0, 3, 1], [1, 3, 2], [0, 2, 3], [0, 1, 4], [0, 5, 1], [1, 5, 4], [0, 4, 5]],
        });
        let mut m = record("mirrored", &pinched, Default::default());
        // Mirrored in x, then moved: the edge from the origin to x = 1 lies about x = 9.5.
        m.place = Some(Rigid { r: [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [10.0, 20.0, 30.0] });
        for path in ["part.3mf", "part.glb"] {
            let error = check_strict(path, std::slice::from_ref(&m), &mut Reports::default()).unwrap_err().message;
            assert!(
                error.contains(&format!(
                    "--strict refused {path}. No files written. 'mirrored': mesh is not watertight (0 boundary edges and 1 nonmanifold edge), e.g. at [9.5, 20.0, 30.0]"
                )),
                "{error}"
            );
        }
        // The STL holds the placed triangles, turned over by the mirror: located in the same place.
        let mut cache = Reports::default();
        stl_bytes(std::slice::from_ref(&m), 8, "", &mut cache).unwrap();
        let error = check_strict("part.stl", std::slice::from_ref(&m), &mut cache).unwrap_err().message;
        assert!(error.contains("'mirrored': mesh is not watertight (0 boundary edges and 1 nonmanifold edge), e.g. at [9.5, 20.0, 30.0]"), "{error}");
    }

    #[test]
    fn a_3mf_triangle_of_no_area_that_cannot_be_merged_away_is_refused_where_it_lies() {
        // A torus three vertices round each way, two neighbours round its tube at one position:
        // merging them would pinch the tube shut.
        let id = |i: u32, j: u32| (i % 3) * 3 + j % 3;
        let mut torus = Mesh::default();
        for i in 0..3 {
            for j in 0..3 {
                let (u, v) = (f64::from(i) * std::f64::consts::TAU / 3.0, f64::from(j) * std::f64::consts::TAU / 3.0);
                torus.verts.push([(3.0 + u.cos()) * v.cos(), (3.0 + u.cos()) * v.sin(), u.sin()]);
                torus.tris.push([id(i, j), id(i + 1, j), id(i + 1, j + 1)]);
                torus.tris.push([id(i, j), id(i + 1, j + 1), id(i, j + 1)]);
            }
        }
        torus.verts[3] = torus.verts[0];
        let mut m = record("ring", &Arc::new(torus), Default::default());
        m.place = Some(Rigid { r: Rigid::IDENTITY.r, t: [100.0, 0.0, 0.0] });
        let mut cache = Reports::default();
        let error = check_strict("ring.3mf", std::slice::from_ref(&m), &mut cache).unwrap_err().message;
        assert!(error.contains("'ring': 3MF triangle 0 has zero area at [104.0, 0.0, 0.0]") && error.contains("No files written"), "{error}");
        let d = file_report(&[], &Args::parse(&["mesh".into()]), "ring.3mf", 0, None, std::slice::from_ref(&m), vec![], &mut cache).unwrap();
        assert!(d["watertight"] == false && d["objects"][0]["watertight"] == false && d["objects"][0]["triangles"] == 18, "{d}");
        assert!(d["warnings"][0].as_str().unwrap().contains("3MF triangle 0 has zero area at [104.0, 0.0, 0.0]"), "{d}");
        // The GLB of the same mesh is closed by its indices and is not a print file: no refusal.
        check_strict("ring.glb", std::slice::from_ref(&m), &mut Reports::default()).unwrap();
    }

    #[test]
    fn mesh_warnings_count_only_placements_that_miss_accuracy() {
        let shared = Arc::new(Mesh::default());
        let meshes = [("a", 0.0), ("b", 0.2), ("c", 0.3)].map(|(label, off)| {
            let mut m = record(label, &shared, Default::default());
            Arc::get_mut(&mut m.quality).unwrap().deviation = Some(ink::simplify::Deviation { max: 0.1, at: [0.0; 3], beyond: 0, first_beyond: None });
            m.off = off;
            m
        });
        let w = missed_accuracy(&meshes, Some(0.25));
        assert_eq!(w.len(), 1);
        assert!(w[0].starts_with("'b' (+ 1 more instance)"), "{w:?}");
    }

    #[test]
    fn left_out_json_filters_unresolved_before_deduping_shared_mesh() {
        let shared = Arc::new(Mesh::default());
        let with_region =
            || mesh::Unresolved { cells: 1, material: 1, regions: vec![mesh::Region { cells: 1, material: 1, at: [1.0, 2.0, 3.0], ..Default::default() }], ..Default::default() };
        let left = left_out_json(&[record("clean", &shared, mesh::Unresolved::default()), record("flagged", &shared, with_region()), record("duplicate", &shared, with_region())]);
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!(left[0]["target"], "flagged");
        assert_eq!(left[0]["regions"], 1);
        assert_eq!(left[0]["instances"], 2);
    }

    #[test]
    fn left_out_distinguishes_thin_features_from_seams_and_sharp_corners() {
        let pt = [1.0, 2.0, 3.0];

        // 1. Confirmed missed material -> advises smaller --res.
        let missed = mesh::Unresolved { cells: 3, material: 3, thinnest: 0.2, ..Default::default() };
        let w = left_out(&missed, 0.5, pt);
        assert!(w.contains("use a smaller --res") && !w.contains("seam cells"), "{w}");

        // 2. Confirmed closed gap -> advises smaller --res.
        let gap = mesh::Unresolved { cells: 4, material: 0, undecided: 0, untried: 0, ..Default::default() };
        let w = left_out(&gap, 0.5, pt);
        assert!(w.contains("hold a gap thinner than res") && w.contains("use a smaller --res"), "{w}");

        // 3. Undecided cells away from drawn surface -> advises smaller --res.
        let away = mesh::Unresolved { cells: 10, undecided: 10, away: 4, thinner_than: 1.0, ..Default::default() };
        let w = left_out(&away, 0.5, pt);
        assert!(w.contains("a smaller --res searches finer"), "{w}");

        // 4. Seam cells on drawn surface (found == 0, away == 0, seams > 0) -> no looping --res advice.
        let seam = mesh::Unresolved { cells: 50, undecided: 10, untried: 40, beside: 50, away: 0, seams: 9, thinner_than: 1.0, ..Default::default() };
        let w = left_out(&seam, 0.5, pt);
        assert!(
            w.contains("select seams stay conservative at any --res")
                && w.contains("a smaller --res will not clear seam cells")
                && !w.contains("use a smaller --res")
                && !w.contains("a smaller --res searches finer"),
            "{w}"
        );

        // 5. Sharp corner/apex cells on drawn surface (found == 0, away == 0, seams == 0) -> no looping --res advice.
        let corner = mesh::Unresolved { cells: 30, undecided: 5, untried: 25, beside: 30, away: 0, seams: 0, thinner_than: 1.0, ..Default::default() };
        let w = left_out(&corner, 0.5, pt);
        assert!(
            w.contains("it may miss features there")
                && w.contains("sharp corners and apexes stay flagged at any --res")
                && !w.contains("use a smaller --res")
                && !w.contains("a smaller --res searches finer"),
            "{w}"
        );

        // 6. Confirmed missed feature alongside seams -> advises smaller --res while warning seams persist.
        let both = mesh::Unresolved { cells: 20, material: 1, undecided: 10, untried: 9, beside: 20, seams: 9, thinner_than: 1.0, ..Default::default() };
        let w = left_out(&both, 0.5, pt);
        assert!(w.contains("use a smaller --res") && w.contains("seam cells stay flagged at any --res"), "{w}");

        // 7. Refused by sampling budget with zero unresolved cells -> does not advise smaller --res.
        let refused = mesh::Unresolved { refused: 0.1, ..Default::default() };
        let w = left_out(&refused, 1.0, pt);
        assert!(w.contains("sampling budget") && !w.contains("use a smaller --res") && !w.contains("a smaller --res searches finer"), "{w}");
    }

    #[test]
    fn folded_faces_warn_only_for_the_affected_target() {
        // Synthetic folded pair (open 2-triangle overlap) beside a clean closed unit cube.
        let folded = Arc::new(Mesh { verts: vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [1.0, 2.0, 0.0], [1.0, 1.0, 0.0]], tris: vec![[0, 1, 2], [1, 0, 3]] });
        let clean = Arc::new(Mesh {
            verts: vec![[6.0, 0.0, 0.0], [8.0, 0.0, 0.0], [8.0, 2.0, 0.0], [6.0, 2.0, 0.0], [6.0, 0.0, 2.0], [8.0, 0.0, 2.0], [8.0, 2.0, 2.0], [6.0, 2.0, 2.0]],
            tris: vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [2, 3, 7], [2, 7, 6], [1, 2, 6], [1, 6, 5], [3, 0, 4], [3, 4, 7]],
        });
        let meshed = [record("folded", &folded, Default::default()), record("clean", &clean, Default::default())];
        let args = Args::parse(&["mesh".into()]);
        for out in ["multi.stl", "multi.3mf"] {
            let mut cache = Reports::default();
            if out.ends_with(".stl") {
                stl_bytes(&meshed, 14, "test", &mut cache).unwrap();
            }
            let r = file_report(&[], &args, out, 0, None, &meshed, vec![], &mut cache).unwrap();
            let objects = r["objects"].as_array().unwrap();
            let object = |name: &str| objects.iter().find(|o| o["target"] == name).unwrap();
            assert_eq!(object("folded")["folded_faces"].as_array().map(Vec::len), Some(2), "{out}: {r}");
            assert!(object("clean").get("folded_faces").is_none(), "{out}: {r}");
            let warnings = r["warnings"].as_array().unwrap();
            assert!(warnings.iter().any(|w| w.as_str().is_some_and(|s| s.contains("'folded': Folded mesh"))), "{out}: {r}");
            assert!(!warnings.iter().any(|w| w.as_str().is_some_and(|s| s.contains("'clean': Folded mesh"))), "{out}: {r}");
        }
    }

    #[test]
    fn unfold_stl_faces_untangles_placed_coplanar_fold() {
        // Closed non-convex dart prism whose top face (z = 1) is folded along AB
        // instead of the interior diagonal CD.
        let mut mesh = Mesh {
            verts: vec![
                [0.0, 0.0, 1.0], // 0: a
                [2.0, 0.0, 1.0], // 1: b
                [1.0, 2.0, 1.0], // 2: c
                [1.0, 0.5, 1.0], // 3: d (inside abc)
                [0.0, 0.0, 0.0], // 4: a'
                [2.0, 0.0, 0.0], // 5: b'
                [1.0, 2.0, 0.0], // 6: c'
                [1.0, 0.5, 0.0], // 7: d'
            ],
            tris: vec![
                [0, 1, 2], // folded top pair across (0, 1)
                [1, 0, 3],
                [0, 4, 7], // walls around perimeter 0 -> 3 -> 1 -> 2 -> 0
                [0, 7, 3],
                [3, 7, 5],
                [3, 5, 1],
                [1, 5, 6],
                [1, 6, 2],
                [2, 6, 4],
                [2, 4, 0],
                [4, 6, 7], // bottom face (z = 0)
                [6, 5, 7],
            ],
        };
        let vol_before = mesh::analyze(&mesh).volume;
        assert!(matches!(mesh::folded_faces(&mesh, mesh::Coordinates::Binary, || false), Ok(Some(_))));
        unfold_stl_faces(&mut mesh);
        assert_eq!(mesh::folded_faces(&mesh, mesh::Coordinates::Binary, || false), Ok(None));
        let a = mesh::analyze(&mesh);
        assert_eq!((a.boundary_edges, a.nonmanifold_edges, a.shells.len()), (0, 0, 1));
        assert!((a.volume - vol_before).abs() < 1e-12, "volume changed: {vol_before} -> {}", a.volume);
    }
}
