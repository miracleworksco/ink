//! Colours, assembly tree construction, faceted-surface detection, and coaxial cylinder merging.

use super::super::*;
use crate::math::add3;

pub(in crate::step_io) fn extract_color_map(ps: &ProductStructure) -> HashMap<u64, [f64; 3]> {
    let mut map = HashMap::new();
    for st in &ps.styles {
        for surf in &st.surface {
            let col = surf.fill.as_ref().or(surf.rendering.as_ref());
            if let Some(c) = col {
                let rgb = match c {
                    StepColour::Rgb { rgb, .. } => Some(*rgb),
                    StepColour::PreDefined { rgb, name } => (*rgb).or_else(|| product::pre_defined_rgb(name)),
                };
                if let Some(rgb) = rgb {
                    map.insert(st.item, rgb);
                    break;
                }
            }
        }
    }
    map
}

#[allow(clippy::too_many_arguments)]
pub(in crate::step_io) fn build_asm_node(
    ps: &ProductStructure,
    def_idx: usize,
    occ_name: Option<&str>,
    trans: [f64; 3],
    colors: &HashMap<u64, [f64; 3]>,
    children_by_def: &[Vec<usize>],
    closure: &[Vec<usize>],
    depth: usize,
    is_occt_step: bool,
) -> Option<AssemblyTreeNode> {
    let def = ps.definitions.get(def_idx)?;
    let prod = ps.products.get(def.product)?;
    let proto_name = if !prod.name.is_empty() { prod.name.clone() } else { prod.id.clone() };
    let node_name = occ_name.filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| proto_name.clone());

    let mut color_rgb = None;
    'outer: for &rep_idx in &def.shapes {
        if let Some(rep) = ps.representations.get(rep_idx) {
            for item in &rep.items {
                if let Some(&c) = colors.get(&item.entity) {
                    color_rgb = Some(c);
                    break 'outer;
                }
            }
        }
    }

    let mut children = Vec::new();
    if depth < 32 {
        if let Some(occ_idxs) = children_by_def.get(def_idx) {
            for &oi in occ_idxs {
                let Some(occ) = ps.occurrences.get(oi) else {
                    continue;
                };
                let mut t = [0.0; 3];
                if let Some(&link_idx) = occ.placements.first()
                    && let Some(link) = ps.links.get(link_idx)
                {
                    let child_reps = closure.get(occ.child).map(|v| v.as_slice()).unwrap_or(&[]);
                    if let Ok(m) = link_matrix(link, child_reps, is_occt_step) {
                        t = [m[3][0], m[3][1], m[3][2]];
                    }
                }
                let oname = if !occ.name.is_empty() {
                    Some(occ.name.as_str())
                } else if !occ.id.is_empty() {
                    Some(occ.id.as_str())
                } else {
                    None
                };
                if let Some(child_node) = build_asm_node(ps, occ.child, oname, t, colors, children_by_def, closure, depth + 1, is_occt_step) {
                    children.push(child_node);
                }
            }
        }
    }
    let is_assembly = !children.is_empty();
    Some(AssemblyTreeNode { name: node_name, prototype: proto_name, is_assembly, translation_mm: trans, color_rgb, children })
}

/// Detect faceted / polygonalized curved surfaces by finding contiguous chains of
/// `>= 12` adjacent planar regions meeting at small dihedral angles (`0.5° .. 25°`).
pub(in crate::step_io) fn detect_faceted_warning_for_solid(rec: &Brep, plane_normals: &HashMap<usize, [f64; 3]>) -> Option<String> {
    if plane_normals.len() < 12 {
        return None;
    }

    let mut edge_to_planes: HashMap<u32, Vec<usize>> = HashMap::new();
    for &fi in plane_normals.keys() {
        if let Some(face) = rec.faces.get(fi) {
            for lp in &face.loops {
                if let Loop::Edges { edges } = lp {
                    for oe in edges {
                        edge_to_planes.entry(oe.edge).or_default().push(fi);
                    }
                }
            }
        }
    }

    let plane_ids: Vec<usize> = {
        let mut v: Vec<usize> = plane_normals.keys().copied().collect();
        v.sort_unstable();
        v
    };
    let id_to_idx: HashMap<usize, usize> = plane_ids.iter().enumerate().map(|(idx, &fi)| (fi, idx)).collect();
    let mut parent: Vec<usize> = (0..plane_ids.len()).collect();

    fn uf_find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    fn uf_union(parent: &mut [usize], x: usize, y: usize) {
        let rx = uf_find(parent, x);
        let ry = uf_find(parent, y);
        if rx != ry {
            parent[rx] = ry;
        }
    }

    let mut small_angle_edges: Vec<(usize, usize)> = Vec::new();
    for faces_on_edge in edge_to_planes.values() {
        if faces_on_edge.len() < 2 {
            continue;
        }
        for i in 0..faces_on_edge.len() {
            for j in (i + 1)..faces_on_edge.len() {
                let (fa, fb) = (faces_on_edge[i], faces_on_edge[j]);
                if fa == fb {
                    continue;
                }
                let ang_deg = dot3(plane_normals[&fa], plane_normals[&fb]).clamp(-1.0, 1.0).acos().to_degrees();
                let (ia, ib) = (id_to_idx[&fa], id_to_idx[&fb]);
                if ang_deg <= 0.5 {
                    uf_union(&mut parent, ia, ib);
                } else if ang_deg < 25.0 {
                    small_angle_edges.push((ia, ib));
                }
            }
        }
    }

    let mut adj: HashMap<usize, HashSet<usize>> = HashMap::new();
    for (u, v) in small_angle_edges {
        let ru = uf_find(&mut parent, u);
        let rv = uf_find(&mut parent, v);
        if ru != rv {
            adj.entry(ru).or_default().insert(rv);
            adj.entry(rv).or_default().insert(ru);
        }
    }

    let mut visited: HashSet<usize> = HashSet::new();
    let mut max_chain = 0usize;
    for &start in adj.keys() {
        if !visited.insert(start) {
            continue;
        }
        let mut comp_len = 0usize;
        let mut stack = vec![start];
        while let Some(cur) = stack.pop() {
            comp_len += 1;
            if let Some(nbrs) = adj.get(&cur) {
                for &nxt in nbrs {
                    if visited.insert(nxt) {
                        stack.push(nxt);
                    }
                }
            }
        }
        max_chain = max_chain.max(comp_len);
    }

    if max_chain >= 12 {
        Some(format!(
            "STEP contains a contiguous faceted chain of {max_chain} planar regions meeting at small dihedral angles (likely a polygonalized cylinder, bore, or spline rather than true analytic CAD)"
        ))
    } else {
        None
    }
}

/// Raw per-face cylinder before coaxial merging.
pub(in crate::step_io) struct RawCyl {
    pub(in crate::step_io) solid_idx: usize,
    pub(in crate::step_io) kind: String,
    pub(in crate::step_io) radius: f64,
    pub(in crate::step_io) axis: [f64; 3],
    pub(in crate::step_io) origin: [f64; 3],
    pub(in crate::step_io) s_min: f64,
    pub(in crate::step_io) s_max: f64,
    pub(in crate::step_io) area: f64,
}

pub(in crate::step_io) fn merge_coaxial_cylinders(raw: Vec<RawCyl>) -> Vec<CylinderFeature> {
    let mut groups: Vec<Vec<RawCyl>> = Vec::new();
    for c in raw {
        let mut placed = false;
        for g in &mut groups {
            let r0 = &g[0];
            if r0.solid_idx != c.solid_idx || r0.kind != c.kind || (r0.radius - c.radius).abs() > 1e-3 || dot3(r0.axis, c.axis).abs() < 1.0 - 1e-4 {
                continue;
            }
            let diff = sub3(c.origin, r0.origin);
            let shift = dot3(diff, r0.axis);
            let perp = sub3(diff, scale3(r0.axis, shift));
            if norm3(perp) > 1e-2 {
                continue;
            }
            let (cs0, cs1) = if dot3(r0.axis, c.axis) >= 0.0 { (c.s_min + shift, c.s_max + shift) } else { (-c.s_max + shift, -c.s_min + shift) };
            let g_smin = g.iter().map(|x| x.s_min).fold(f64::INFINITY, f64::min);
            let g_smax = g.iter().map(|x| x.s_max).fold(f64::NEG_INFINITY, f64::max);
            if cs1 >= g_smin - 0.05 && cs0 <= g_smax + 0.05 {
                g.push(RawCyl { solid_idx: c.solid_idx, kind: c.kind.clone(), radius: c.radius, axis: r0.axis, origin: r0.origin, s_min: cs0, s_max: cs1, area: c.area });
                placed = true;
                break;
            }
        }
        if !placed {
            groups.push(vec![c]);
        }
    }

    let mut out = Vec::with_capacity(groups.len());
    for g in groups {
        let r0 = &g[0];
        let s0 = g.iter().map(|x| x.s_min).fold(f64::INFINITY, f64::min);
        let s1 = g.iter().map(|x| x.s_max).fold(f64::NEG_INFINITY, f64::max);
        let len = (s1 - s0).max(0.0);
        let area: f64 = g.iter().map(|x| x.area).sum();
        let full_area = TAU * r0.radius * len;
        let ang_deg = if full_area > 1e-9 { ((area / full_area) * 360.0).min(360.0) } else { 360.0 };
        let center = add3(r0.origin, scale3(r0.axis, 0.5 * (s0 + s1)));
        out.push(CylinderFeature {
            solid_idx: r0.solid_idx,
            kind: r0.kind.clone(),
            diameter_mm: round5(2.0 * r0.radius),
            radius_mm: round5(r0.radius),
            axis: [round6(r0.axis[0]), round6(r0.axis[1]), round6(r0.axis[2])],
            axis_origin_mm: [round5(r0.origin[0]), round5(r0.origin[1]), round5(r0.origin[2])],
            center_mm: [round5(center[0]), round5(center[1]), round5(center[2])],
            axial_span_mm: [round5(s0), round5(s1)],
            length_mm: round5(len),
            angular_span_deg: round3(ang_deg),
            area_mm2: round4(area),
        });
    }
    out
}
