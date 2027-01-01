//! Exact assembly placement: STEP transformation operators and frames (ISO and OCCT conventions,
//! mirrors and negative scales), the placement walk over the product structure, and 4x4 helpers.

use super::*;

pub(super) fn unit3(a: [f64; 3]) -> Option<[f64; 3]> {
    let n = norm3(a);
    (n.is_finite() && n > 1e-12).then(|| scale3(a, 1.0 / n))
}

/// The matrix (row-vector convention: rows 0–2 the images of X, Y, Z, row 3 the translation)
/// of a `CARTESIAN_TRANSFORMATION_OPERATOR_3D` (or `_NON_UNIFORM`).
///
/// Axes follow ISO 10303-42 `base_axis`: `axis1` (default +X) is kept, `axis2` is made square
/// to it (default +Y, or +X when `axis1` is near Y), and `axis3` is made square to both but
/// keeps its sign, so a left-handed basis with `scale = +1` is a reflection (the only way ISO
/// writes one). An absent `axis3` is `axis1 × axis2`.
///
/// Scale: ISO 10303-42 forbids `scale <= 0` (WR1). Open CASCADE (`GeomToStep`) writes a scaled
/// or reflected `gp_Trsf` as `scale = 1/s`, `local_origin = t/s` over right-handed axes. So a
/// negative uniform scale, or any uniform scale other than 1 in an OCCT-written file, is read
/// in OCCT's convention, `M = (1/scale) · [axes; local_origin]`; every other operator is read
/// per ISO, `rows = scale · axes` and translation `local_origin`.
pub fn eval_operator(op: &product::Operator, is_occt_step: bool) -> Result<[[f64; 4]; 4], String> {
    let finite = |v: [f64; 3]| v.iter().all(|c| c.is_finite());
    let a1 = op.axis1.unwrap_or([1.0, 0.0, 0.0]);
    if !finite(a1) {
        return Err("transformation operator axis1 is not finite".into());
    }
    let u1 = unit3(a1).ok_or("transformation operator axis1 is degenerate")?;
    let default_u2 = || {
        let cand = if u1[1].abs() >= 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        unit3(sub3(cand, scale3(u1, dot3(cand, u1))))
    };
    let u2 = match op.axis2 {
        Some(a2) => {
            if !finite(a2) || norm3(a2) <= 1e-12 {
                return Err("transformation operator axis2 is degenerate".into());
            }
            // Collinear with axis1: fall back to the default direction, as base_axis does.
            unit3(sub3(a2, scale3(u1, dot3(a2, u1)))).or_else(default_u2)
        }
        None => default_u2(),
    }
    .ok_or("transformation operator axis2 is degenerate")?;
    let u3 = match op.axis3 {
        Some(a3) => {
            if !finite(a3) {
                return Err("transformation operator axis3 is not finite".into());
            }
            let p = sub3(sub3(a3, scale3(u1, dot3(a3, u1))), scale3(u2, dot3(a3, u2)));
            unit3(p).ok_or("transformation operator axis3 is degenerate (in the axis1/axis2 plane)")?
        }
        None => cross3(u1, u2),
    };
    let o = op.origin;
    if !finite(o) {
        return Err("transformation operator local_origin is not finite".into());
    }
    let check = |s: f64, what: &str| -> Result<f64, String> {
        if !s.is_finite() || s.abs() <= 1e-12 { Err(format!("transformation operator {what} {s} is zero or not finite")) } else { Ok(s) }
    };
    let row = |v: [f64; 3], k: f64| [v[0] * k, v[1] * k, v[2] * k, 0.0];
    if op.scale2.is_some() || op.scale3.is_some() {
        let sx = check(op.scale.unwrap_or(1.0), "scale")?;
        let sy = check(op.scale2.or(op.scale).unwrap_or(1.0), "scale2")?;
        let sz = check(op.scale3.or(op.scale).unwrap_or(1.0), "scale3")?;
        return Ok([row(u1, sx), row(u2, sy), row(u3, sz), [o[0], o[1], o[2], 1.0]]);
    }
    let s = check(op.scale.unwrap_or(1.0), "scale")?;
    if s < 0.0 || (is_occt_step && (s - 1.0).abs() > 1e-12) {
        let eff = 1.0 / s;
        return Ok([row(u1, eff), row(u2, eff), row(u3, eff), [eff * o[0], eff * o[1], eff * o[2], 1.0]]);
    }
    Ok([row(u1, s), row(u2, s), row(u3, s), [o[0], o[1], o[2], 1.0]])
}

/// The matrix of a STEP placement frame (an `AXIS2_PLACEMENT_3D` or a transformation operator).
pub fn eval_frame(f: &product::Frame, is_occt_step: bool) -> Result<[[f64; 4]; 4], String> {
    match f {
        product::Frame::Placement(p) => frame_matrix(p.origin, p.axis, p.ref_direction).ok_or_else(|| "degenerate placement".to_string()),
        product::Frame::Operator(op) => eval_operator(op, is_occt_step),
    }
}

/// Build adjacency map of untransformed representation links once in O(L).
pub(super) fn build_untransformed_adj(ps: &ProductStructure) -> HashMap<usize, Vec<usize>> {
    let mut adj: HashMap<usize, Vec<usize>> = HashMap::new();
    for link in &ps.links {
        if link.transformation.is_none() {
            adj.entry(link.rep_1).or_default().push(link.rep_2);
            adj.entry(link.rep_2).or_default().push(link.rep_1);
        }
    }
    adj
}

/// Representations reachable from a definition's own shapes through plain (untransformed)
/// representation relationships.
pub(super) fn representation_closure_with_adj(ps: &ProductStructure, definition: usize, adj: &HashMap<usize, Vec<usize>>) -> Vec<usize> {
    let Some(def) = ps.definitions.get(definition) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut stack = def.shapes.clone();
    while let Some(rep) = stack.pop() {
        if !seen.insert(rep) {
            continue;
        }
        out.push(rep);
        if let Some(nbrs) = adj.get(&rep) {
            for &other in nbrs {
                if !seen.contains(&other) {
                    stack.push(other);
                }
            }
        }
    }
    out
}

/// The matrix placing a child occurrence in its parent (`local`, row-vector convention).
pub(super) fn link_matrix(link: &product::Link, child_reps: &[usize], is_occt_step: bool) -> Result<[[f64; 4]; 4], String> {
    let Some(tr) = &link.transformation else {
        return Ok(IDENTITY4);
    };
    match tr {
        product::Transformation::Frame(fv) => {
            // ISO 10303-43: the operator takes `rep_1` into `rep_2`; when the child is `rep_2`
            // it maps parent -> child and is inverted.
            let m = eval_frame(fv, is_occt_step)?;
            if !child_reps.contains(&link.rep_1) && child_reps.contains(&link.rep_2) {
                inverse(&m).ok_or_else(|| format!("singular occurrence operator #{}", link.entity))
            } else {
                Ok(m)
            }
        }
        product::Transformation::Items { item_1, item_2, .. } => {
            let first = eval_frame(item_1, is_occt_step)?;
            let second = eval_frame(item_2, is_occt_step)?;
            // The reader keeps `item_1` with `rep_1`; a child in rep_1 is placed by
            // `item_1⁻¹ · item_2`, a child in rep_2 by `item_2⁻¹ · item_1`.
            let child_is_first = child_reps.contains(&link.rep_1) || !child_reps.contains(&link.rep_2);
            let (from, to) = if child_is_first { (&first, &second) } else { (&second, &first) };
            let inv = inverse(from).ok_or_else(|| format!("singular occurrence placement #{}", link.entity))?;
            Ok(concat(&inv, to))
        }
    }
}

pub(super) const IDENTITY4: [[f64; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

pub(super) struct PlacedInstance {
    pub(super) entity: u64,
    pub(super) transform: [[f64; 4]; 4],
    pub(super) occ_name: Option<String>,
    pub(super) prod_name: Option<String>,
}

struct PlacementWalk<'a> {
    pub(super) ps: &'a ProductStructure,
    pub(super) is_occt_step: bool,
    pub(super) untransformed_adj: &'a HashMap<usize, Vec<usize>>,
    pub(super) closure: &'a [Vec<usize>],
    pub(super) children: &'a [Vec<usize>],
    pub(super) path: Vec<usize>,
    pub(super) visits: usize,
    pub(super) out: Vec<PlacedInstance>,
    leaves: Vec<(String, usize)>,
}

impl PlacementWalk<'_> {
    pub(super) fn definition(&mut self, def: usize, world: [[f64; 4]; 4], occ_name: Option<&str>, parent: &str, depth: usize) -> Result<(), String> {
        if depth > MAX_ASSEMBLY_DEPTH {
            return Err("assembly nested too deeply".into());
        }
        if self.path.contains(&def) {
            return Err("assembly cycle".into());
        }
        self.visits += 1;
        if self.visits > MAX_VISITS {
            return Err(format!("more than {MAX_VISITS} assembly instances"));
        }
        self.path.push(def);
        let prod_name = self
            .ps
            .definitions
            .get(def)
            .and_then(|d| self.ps.products.get(d.product))
            .map(|p| if !p.name.is_empty() { p.name.as_str() } else { p.id.as_str() })
            .filter(|s| !s.is_empty());
        let name = occ_name.or(prod_name).unwrap_or_default();
        let target = if depth == 0 { name.to_owned() } else { format!("{parent}/{name}") };
        let start = self.out.len();
        let reps = self.closure.get(def).map(|v| v.as_slice()).unwrap_or(&[]);
        let mut walked = HashSet::new();
        for &rep in reps {
            self.representation(rep, world, occ_name, prod_name, &mut walked, depth)?;
        }
        let occs = self.children.get(def).map(|v| v.as_slice()).unwrap_or(&[]);
        // Record the exact boundaries of each placed product in readback order, including
        // empty leaves and any geometry attached directly to an assembly.
        if occs.is_empty() || self.out.len() != start {
            self.leaves.push((target.clone(), self.out.len() - start));
        }
        for &oi in occs {
            let Some(occ) = self.ps.occurrences.get(oi) else {
                continue;
            };
            let child_reps = self.closure.get(occ.child).map(|v| v.as_slice()).unwrap_or(&[]);
            let local = match occ.placements.first() {
                None => IDENTITY4,
                Some(&li) => {
                    let link = self.ps.links.get(li).ok_or_else(|| format!("missing placement link #{li}"))?;
                    link_matrix(link, child_reps, self.is_occt_step)?
                }
            };
            let child_occ = if !occ.name.is_empty() {
                Some(occ.name.as_str())
            } else if !occ.id.is_empty() {
                Some(occ.id.as_str())
            } else {
                occ_name
            };
            self.definition(occ.child, concat(&local, &world), child_occ, &target, depth + 1)?;
        }
        self.path.pop();
        Ok(())
    }

    fn representation(
        &mut self,
        rep: usize,
        world: [[f64; 4]; 4],
        occ_name: Option<&str>,
        prod_name: Option<&str>,
        walked: &mut HashSet<usize>,
        depth: usize,
    ) -> Result<(), String> {
        if depth > MAX_ASSEMBLY_DEPTH {
            return Err("mapped items nested too deeply".into());
        }
        if !walked.insert(rep) {
            return Ok(());
        }
        let ps = self.ps;
        let r = ps.representations.get(rep).ok_or_else(|| format!("missing representation #{rep}"))?;
        for item in &r.items {
            match &item.kind {
                product::ItemKind::Body(_) => {
                    self.out.push(PlacedInstance { entity: item.entity, transform: world, occ_name: occ_name.map(String::from), prod_name: prod_name.map(String::from) })
                }
                product::ItemKind::Mapped { map, target } => {
                    let map = ps.maps.get(*map).ok_or_else(|| format!("missing representation map #{}", item.entity))?;
                    let target = eval_frame(target, self.is_occt_step)?;
                    let origin = eval_frame(&map.origin, self.is_occt_step)?;
                    let origin_inv = inverse(&origin).ok_or_else(|| format!("singular map origin #{}", map.entity))?;
                    let placed = concat(&concat(&origin_inv, &target), &world);
                    let mapped = map.representation;
                    let mut mapped_walked = HashSet::new();
                    self.representation(mapped, placed, occ_name, prod_name, &mut mapped_walked, depth + 1)?;
                    if let Some(nbrs) = self.untransformed_adj.get(&mapped) {
                        for &other in nbrs {
                            self.representation(other, placed, occ_name, prod_name, &mut mapped_walked, depth + 1)?;
                        }
                    }
                }
                product::ItemKind::Other(_) => {}
            }
        }
        Ok(())
    }
}

pub(super) fn resolve_placed_instances(
    ps: &ProductStructure,
    is_occt_step: bool,
    untransformed_adj: &HashMap<usize, Vec<usize>>,
    closure: &[Vec<usize>],
    children: &[Vec<usize>],
) -> Result<(Vec<PlacedInstance>, Vec<(String, usize)>), String> {
    let mut walk = PlacementWalk { ps, is_occt_step, untransformed_adj, closure, children, path: Vec::new(), visits: 0, out: Vec::new(), leaves: Vec::new() };
    for &root in &ps.roots {
        walk.definition(root, IDENTITY4, None, "", 0)?;
    }
    Ok((walk.out, walk.leaves))
}

#[inline]
pub(super) fn det3(m: &[[f64; 4]; 4]) -> f64 {
    let r0 = [m[0][0], m[0][1], m[0][2]];
    let r1 = [m[1][0], m[1][1], m[1][2]];
    let r2 = [m[2][0], m[2][1], m[2][2]];
    dot3(r0, cross3(r1, r2))
}

pub(crate) fn is_rigid_isometry(m: &[[f64; 4]; 4]) -> bool {
    if m[0][3].abs() > 1e-12 || m[1][3].abs() > 1e-12 || m[2][3].abs() > 1e-12 || (m[3][3] - 1.0).abs() > 1e-12 {
        return false;
    }
    let r = [[m[0][0], m[0][1], m[0][2]], [m[1][0], m[1][1], m[1][2]], [m[2][0], m[2][1], m[2][2]]];
    for row in &r {
        if (dot3(*row, *row) - 1.0).abs() > 1e-8 {
            return false;
        }
    }
    dot3(r[0], r[1]).abs() < 1e-8 && dot3(r[0], r[2]).abs() < 1e-8 && dot3(r[1], r[2]).abs() < 1e-8
}

pub(super) fn is_axis_aligned_rigid(m: &[[f64; 4]; 4]) -> bool {
    if !is_rigid_isometry(m) {
        return false;
    }
    for row in m.iter().take(3) {
        for &v in row.iter().take(3) {
            let av = v.abs();
            if av > 1e-11 && (av - 1.0).abs() > 1e-11 {
                return false;
            }
        }
    }
    true
}

pub(super) fn inv_rigid(m: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    let t = [m[3][0], m[3][1], m[3][2]];
    [
        [m[0][0], m[1][0], m[2][0], 0.0],
        [m[0][1], m[1][1], m[2][1], 0.0],
        [m[0][2], m[1][2], m[2][2], 0.0],
        [-(t[0] * m[0][0] + t[1] * m[0][1] + t[2] * m[0][2]), -(t[0] * m[1][0] + t[1] * m[1][1] + t[2] * m[1][2]), -(t[0] * m[2][0] + t[1] * m[2][1] + t[2] * m[2][2]), 1.0],
    ]
}

pub(super) fn transform_aabb_corners(m: &[[f64; 4]; 4], bmin: [f64; 3], bmax: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for ix in 0..2 {
        let x = if ix == 0 { bmin[0] } else { bmax[0] };
        for iy in 0..2 {
            let y = if iy == 0 { bmin[1] } else { bmax[1] };
            for iz in 0..2 {
                let z = if iz == 0 { bmin[2] } else { bmax[2] };
                let p = apply_point(m, [x, y, z]);
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
    }
    (lo, hi)
}
