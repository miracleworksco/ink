//! Resolve recorded parametric construction recipes into exact numeric IR at `(ctx, t)`.

use super::ir::{
    AnalyticField, AssemblyChildConstruction, AssemblyConstruction, Axis, BodyArgument, BodyConstruction, CONSTRUCTION_SCHEMA_VERSION, CablePiece, CableSection, DocConstruction,
    ExtrudeEndTreatment, FrameConstruction, InstanceConstruction, Mat4, MaterialInfo, MetricThreadInfo, PlacedFrameConstruction, PolygonDraft, PolygonVertex, Profile2D, ShapeNode,
    SweepKind, ThreadAnnotation,
};
use super::record::{RawCablePiece, RawCableSection, RawExtrudeEnd, RawNode, RawSweepKind, RawXf, RecipeId, Recorder, ScalarRef};
use crate::eval::Ctx;
use crate::graph::{BinOp, Node, NodeId, UnOp, Var};
use crate::{Body, Doc, FxMap, Value, Xf};
use ink_core::tape::Tape;
use std::collections::{BTreeMap, HashSet};

/// Guard against pathological non-associative nesting blowing a 2 MB thread stack.
const MAX_RESOLVE_DEPTH: usize = 256;

fn clean_f64(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

// One cache per pose. Many repeated instances share the same scalar
// roots, including the entries of their local and world transforms.
struct Scalars<'a> {
    pose: &'a Ctx,
    cache: FxMap<NodeId, (f64, Option<&'static str>)>,
    warnings: Vec<String>,
    has_threads: bool,
    feature_names: Option<FxMap<RecipeId, &'a str>>,
}

impl<'a> Scalars<'a> {
    fn locate(&mut self, start: usize, name: &str) {
        for issue in &mut self.warnings[start..] {
            *issue = format!("{name}: {issue}");
        }
    }

    fn finish(mut self, bodies: &[BodyConstruction]) -> Vec<String> {
        self.warnings.sort();
        self.warnings.dedup();
        self.warnings.extend(bodies.iter().filter_map(|b| b.threads_error.as_ref().map(|e| format!("body {}: {e}", b.name))));
        self.warnings
    }

    fn new(pose: &'a Ctx) -> Self {
        Self { pose, cache: FxMap::default(), warnings: Vec::new(), has_threads: false, feature_names: None }
    }
}

fn scalar_result(doc: &Doc, s: ScalarRef, ctx: &mut Scalars) -> (f64, Option<&'static str>) {
    match s {
        ScalarRef::Const(v) => (v, None),
        ScalarRef::Node(id) => *ctx.cache.entry(id).or_insert_with(|| match doc.g.constant_value(id) {
            Some(v) => (v, None),
            None => ink_core::eval::construction_scalar(&Tape::new(&doc.g, id), ctx.pose),
        }),
    }
}

fn eval_scalar(doc: &Doc, s: ScalarRef, ctx: &mut Scalars) -> f64 {
    require_finite(scalar_result(doc, s, ctx), ctx)
}

fn require_finite((value, issue): (f64, Option<&str>), ctx: &mut Scalars) -> f64 {
    if let Some(why) = issue.or_else(|| (!value.is_finite()).then_some("non-finite value")) {
        ctx.warnings.push(format!("undefined construction scalar: {why}"));
    }
    clean_f64(value)
}

fn eval_vec3(doc: &Doc, v: [ScalarRef; 3], ctx: &mut Scalars) -> [f64; 3] {
    [eval_scalar(doc, v[0], ctx), eval_scalar(doc, v[1], ctx), eval_scalar(doc, v[2], ctx)]
}

fn all_finite(vals: &[f64]) -> bool {
    vals.iter().all(|v| v.is_finite())
}

fn parse_positive_int_count(v: f64) -> Option<usize> {
    if v.is_finite() && v >= 1.0 && v <= (usize::MAX as f64) && (v - v.round()).abs() <= 1e-12 { Some(v.round() as usize) } else { None }
}

fn eval_xf_mat4(doc: &Doc, xf: &Xf, ctx: &mut Scalars) -> Mat4 {
    let r = xf.r.map(|row| row.map(|n| eval_scalar(doc, ScalarRef::Node(n), ctx)));
    let t = xf.t.map(|n| eval_scalar(doc, ScalarRef::Node(n), ctx));
    [[r[0][0], r[0][1], r[0][2], t[0]], [r[1][0], r[1][1], r[1][2], t[1]], [r[2][0], r[2][1], r[2][2], t[2]], [0.0, 0.0, 0.0, 1.0]]
}

fn eval_raw_xf_mat4(doc: &Doc, xf: &RawXf, ctx: &mut Scalars) -> Mat4 {
    let r = xf.r.map(|row| row.map(|s| eval_scalar(doc, s, ctx)));
    let t = xf.t.map(|s| eval_scalar(doc, s, ctx));
    [[r[0][0], r[0][1], r[0][2], t[0]], [r[1][0], r[1][1], r[1][2], t[1]], [r[2][0], r[2][1], r[2][2], t[2]], [0.0, 0.0, 0.0, 1.0]]
}

fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            let mut sum = 0.0;
            for k in 0..4 {
                sum += a[i][k] * b[k][j];
            }
            out[i][j] = clean_f64(sum);
        }
    }
    out
}

/// Conservatively check whether `recipe`'s value depends on world/profile `z`. An arc's slope
/// promise is stated over all of x, y and z, and a flat profile with arcs is flat all the same.
fn recipe_depends_on_z(doc: &Doc, rec: &Recorder, id: RecipeId) -> bool {
    match rec.graph_node(id) {
        Some(nid) => doc.g.value_depends_on(nid, |v| v == Var::Z),
        None => true,
    }
}

/// Shift every drafted polygon inside `profile` by `+dz` along `z` (shifting `z0`, `z1`, and `z_ref`).
/// Returns `None` if `profile` contains an opaque or non-shiftable node that could depend on `z`.
fn shift_profile_z(profile: Profile2D, dz: f64) -> Option<Profile2D> {
    match profile {
        Profile2D::Rect { .. }
        | Profile2D::Circle { .. }
        | Profile2D::RoundedRect { .. }
        | Profile2D::Ring { .. }
        | Profile2D::Hexagon { .. }
        | Profile2D::Slot { .. }
        | Profile2D::HalfPlane { .. }
        | Profile2D::Slab { .. } => Some(profile),
        Profile2D::Polygon { vertices, draft } => Some(Profile2D::Polygon {
            vertices,
            draft: draft.map(|d| PolygonDraft { angles_deg: d.angles_deg, z0: clean_f64(d.z0 + dz), z1: clean_f64(d.z1 + dz), z_ref: clean_f64(d.z_ref + dz) }),
        }),
        Profile2D::Translate { child, offset } => Some(Profile2D::Translate { child: Box::new(shift_profile_z(*child, dz)?), offset }),
        Profile2D::Rotate { child, angle_deg } => Some(Profile2D::Rotate { child: Box::new(shift_profile_z(*child, dz)?), angle_deg }),
        Profile2D::Mirror { child, axis } => Some(Profile2D::Mirror { child: Box::new(shift_profile_z(*child, dz)?), axis }),
        Profile2D::Transform2d { child, matrix } => Some(Profile2D::Transform2d { child: Box::new(shift_profile_z(*child, dz)?), matrix }),
        Profile2D::Symmetric { child, axis } => Some(Profile2D::Symmetric { child: Box::new(shift_profile_z(*child, dz)?), axis }),
        Profile2D::Union { children } => Some(Profile2D::Union { children: children.into_iter().map(|c| shift_profile_z(c, dz)).collect::<Option<Vec<_>>>()? }),
        Profile2D::Intersect { children, euclidean } => {
            Some(Profile2D::Intersect { children: children.into_iter().map(|c| shift_profile_z(c, dz)).collect::<Option<Vec<_>>>()?, euclidean })
        }
        Profile2D::Subtract { base, tools } => {
            Some(Profile2D::Subtract { base: Box::new(shift_profile_z(*base, dz)?), tools: tools.into_iter().map(|t| shift_profile_z(t, dz)).collect::<Option<Vec<_>>>()? })
        }
        Profile2D::SmoothUnion { a, b, radius } => Some(Profile2D::SmoothUnion { a: Box::new(shift_profile_z(*a, dz)?), b: Box::new(shift_profile_z(*b, dz)?), radius }),
        Profile2D::SmoothIntersect { a, b, radius } => Some(Profile2D::SmoothIntersect { a: Box::new(shift_profile_z(*a, dz)?), b: Box::new(shift_profile_z(*b, dz)?), radius }),
        Profile2D::SmoothSubtract { a, b, radius } => Some(Profile2D::SmoothSubtract { a: Box::new(shift_profile_z(*a, dz)?), b: Box::new(shift_profile_z(*b, dz)?), radius }),
        Profile2D::Fillet { boolean, a, b, radius, angle_deg, cap } => Some(Profile2D::Fillet {
            boolean,
            a: Box::new(shift_profile_z(*a, dz)?),
            b: Box::new(shift_profile_z(*b, dz)?),
            radius,
            angle_deg,
            cap: match cap {
                Some(c) => Some(Box::new(shift_profile_z(*c, dz)?)),
                None => None,
            },
        }),
        Profile2D::Chamfer { boolean, a, b, radius, cap } => Some(Profile2D::Chamfer {
            boolean,
            a: Box::new(shift_profile_z(*a, dz)?),
            b: Box::new(shift_profile_z(*b, dz)?),
            radius,
            cap: match cap {
                Some(c) => Some(Box::new(shift_profile_z(*c, dz)?)),
                None => None,
            },
        }),
        Profile2D::Offset { child, radius } => Some(Profile2D::Offset { child: Box::new(shift_profile_z(*child, dz)?), radius }),
        Profile2D::FieldShift { child, delta } => Some(Profile2D::FieldShift { child: Box::new(shift_profile_z(*child, dz)?), delta }),
        Profile2D::Tag { name, opaque, child } => Some(Profile2D::Tag { name, opaque, child: Box::new(shift_profile_z(*child, dz)?) }),
        // `Scale`, `Opening`, and `OpaqueField` cannot be faithfully Z-shifted without knowing their Z law.
        Profile2D::Scale { .. } | Profile2D::Opening { .. } | Profile2D::OpaqueField { .. } => None,
    }
}

/// Iteratively collect all leaves of a nested `RawNode::Union` chain in left-to-right order.
fn collect_union_leaves(rec: &Recorder, root_children: &[RecipeId]) -> Vec<RecipeId> {
    let mut leaves = Vec::with_capacity(root_children.len());
    let mut stack: Vec<RecipeId> = root_children.iter().copied().rev().collect();
    while let Some(c) = stack.pop() {
        if let RawNode::Union(inner) = &rec.nodes[c.0 as usize] {
            stack.extend(inner.iter().copied().rev());
        } else {
            leaves.push(c);
        }
    }
    leaves
}

/// Iteratively collect all leaves of a nested `RawNode::Intersect` chain with matching `euclidean` flag.
fn collect_intersect_leaves(rec: &Recorder, root_children: &[RecipeId], euclidean: bool) -> Vec<RecipeId> {
    let mut leaves = Vec::with_capacity(root_children.len());
    let mut stack: Vec<RecipeId> = root_children.iter().copied().rev().collect();
    while let Some(c) = stack.pop() {
        if let RawNode::Intersect { children: inner, euclidean: inner_e } = &rec.nodes[c.0 as usize]
            && *inner_e == euclidean
        {
            stack.extend(inner.iter().copied().rev());
        } else {
            leaves.push(c);
        }
    }
    leaves
}

/// Iteratively unwind left-deep `RawNode::Subtract { base: Subtract(...), tools }` chains.
fn collect_subtract_chain(rec: &Recorder, mut base: RecipeId, first_tools: &[RecipeId]) -> (RecipeId, Vec<RecipeId>) {
    let mut tool_groups: Vec<&[RecipeId]> = vec![first_tools];
    while let RawNode::Subtract { base: inner_base, tools: inner_tools } = &rec.nodes[base.0 as usize] {
        tool_groups.push(inner_tools);
        base = *inner_base;
    }
    let total: usize = tool_groups.iter().map(|g| g.len()).sum();
    let mut tools = Vec::with_capacity(total);
    for group in tool_groups.into_iter().rev() {
        tools.extend_from_slice(group);
    }
    (base, tools)
}

fn resolve_profile_2d(doc: &Doc, rec: &Recorder, id: RecipeId, ctx: &mut Scalars, depth: usize) -> Profile2D {
    let opaque = |reason: &str| Profile2D::OpaqueField { node_id: rec.graph_node(id), reason: reason.into() };
    if depth > MAX_RESOLVE_DEPTH {
        return opaque("2D profile nesting depth exceeded");
    }
    match &rec.nodes[id.0 as usize] {
        RawNode::Rect2d { width, height } => {
            let (w, h) = (eval_scalar(doc, *width, ctx), eval_scalar(doc, *height, ctx));
            if w.is_finite() && h.is_finite() && w >= 0.0 && h >= 0.0 { Profile2D::Rect { width: w, height: h } } else { opaque("degenerate rect-2d") }
        }
        RawNode::Circle2d { radius } => {
            let r = eval_scalar(doc, *radius, ctx);
            if r.is_finite() && r >= 0.0 { Profile2D::Circle { radius: r } } else { opaque("degenerate circle-2d") }
        }
        RawNode::RoundedRect2d { width, height, radius } => {
            let (w, h, r) = (eval_scalar(doc, *width, ctx), eval_scalar(doc, *height, ctx), eval_scalar(doc, *radius, ctx));
            if all_finite(&[w, h, r]) && r >= 0.0 && w >= 2.0 * r && h >= 2.0 * r {
                Profile2D::RoundedRect { width: w, height: h, radius: r }
            } else {
                opaque("degenerate rounded-rect-2d")
            }
        }
        RawNode::Ring2d { inner_radius, outer_radius } => {
            let (ri, ro) = (eval_scalar(doc, *inner_radius, ctx), eval_scalar(doc, *outer_radius, ctx));
            if ri.is_finite() && ro.is_finite() && ri >= 0.0 && ro >= ri { Profile2D::Ring { inner_radius: ri, outer_radius: ro } } else { opaque("degenerate ring-2d") }
        }
        RawNode::Hexagon2d { across_flats } => {
            let s = eval_scalar(doc, *across_flats, ctx);
            if s.is_finite() && s >= 0.0 { Profile2D::Hexagon { across_flats: s } } else { opaque("degenerate hexagon-2d") }
        }
        RawNode::Slot2d { width, length } => {
            let (w, l) = (eval_scalar(doc, *width, ctx), eval_scalar(doc, *length, ctx));
            if w.is_finite() && l.is_finite() && w >= 0.0 && l >= w { Profile2D::Slot { width: w, length: l } } else { opaque("degenerate slot-2d") }
        }
        RawNode::Polygon { vertices, draft } => Profile2D::Polygon {
            vertices: vertices.iter().map(|v| PolygonVertex { x: v[0], y: v[1], bulge: v[2], round: v[3] }).collect(),
            draft: draft.as_ref().map(|(angles_deg, z0, z1)| PolygonDraft { angles_deg: angles_deg.clone(), z0: *z0, z1: *z1, z_ref: 0.0 }),
        },
        RawNode::HalfSpace { normal, offset } => {
            let n = eval_vec3(doc, *normal, ctx);
            let off = eval_scalar(doc, *offset, ctx);
            if all_finite(&[n[0], n[1], n[2], off]) && n[2].abs() <= 1e-12 {
                Profile2D::HalfPlane { normal: [n[0], n[1]], offset: off }
            } else {
                opaque("3D half-space used as 2D profile")
            }
        }
        RawNode::Slab { axis: axis @ (Axis::X | Axis::Y), lo, hi } => {
            let (lo, hi) = (eval_scalar(doc, *lo, ctx), eval_scalar(doc, *hi, ctx));
            if lo.is_finite() && hi.is_finite() && lo <= hi { Profile2D::Slab { axis: *axis, lo, hi } } else { opaque("reversed or degenerate 2D slab") }
        }
        RawNode::Translate { child, offset } => {
            let off = eval_vec3(doc, *offset, ctx);
            if !all_finite(&off) {
                return opaque("non-finite translation on 2D profile");
            }
            let resolved_child = resolve_profile_2d(doc, rec, *child, ctx, depth + 1);
            if off[2].abs() > 1e-12 && recipe_depends_on_z(doc, rec, *child) {
                let Some(shifted) = shift_profile_z(resolved_child, off[2]) else {
                    return opaque("Z translation on Z-dependent 2D profile");
                };
                if off[0] == 0.0 && off[1] == 0.0 { shifted } else { Profile2D::Translate { child: Box::new(shifted), offset: [off[0], off[1]] } }
            } else {
                Profile2D::Translate { child: Box::new(resolved_child), offset: [off[0], off[1]] }
            }
        }
        RawNode::Rotate { child, axis: Axis::Z, angle_deg } => {
            let deg = eval_scalar(doc, *angle_deg, ctx);
            if !deg.is_finite() {
                return opaque("non-finite rotation on 2D profile");
            }
            Profile2D::Rotate { child: Box::new(resolve_profile_2d(doc, rec, *child, ctx, depth + 1)), angle_deg: deg }
        }
        RawNode::Scale { child, factor } => {
            let s = eval_scalar(doc, *factor, ctx);
            if !s.is_finite() || s == 0.0 {
                return opaque("degenerate scale on 2D profile");
            }
            if (s - 1.0).abs() > 1e-12 && recipe_depends_on_z(doc, rec, *child) {
                return opaque("3D scale on Z-dependent 2D profile");
            }
            Profile2D::Scale { child: Box::new(resolve_profile_2d(doc, rec, *child, ctx, depth + 1)), factor: s }
        }
        RawNode::Mirror { child, axis: axis @ (Axis::X | Axis::Y) } => Profile2D::Mirror { child: Box::new(resolve_profile_2d(doc, rec, *child, ctx, depth + 1)), axis: *axis },
        RawNode::Symmetric { child, axis: axis @ (Axis::X | Axis::Y) } => {
            Profile2D::Symmetric { child: Box::new(resolve_profile_2d(doc, rec, *child, ctx, depth + 1)), axis: *axis }
        }
        RawNode::TransformXf { child, xf } => {
            let m = eval_raw_xf_mat4(doc, xf, ctx);
            resolve_planar_transform_2d(doc, rec, id, *child, m, ctx, depth, "non-planar 3D frame on 2D profile")
        }
        RawNode::TransformMat4 { child, matrix } => {
            let m = matrix.map(|row| row.map(|s| eval_scalar(doc, s, ctx)));
            resolve_planar_transform_2d(doc, rec, id, *child, m, ctx, depth, "non-planar 3D transform on 2D profile")
        }
        RawNode::Union(children) => {
            let leaves = collect_union_leaves(rec, children);
            Profile2D::Union { children: leaves.into_iter().map(|c| resolve_profile_2d(doc, rec, c, ctx, depth + 1)).collect() }
        }
        RawNode::Intersect { children, euclidean } => {
            let leaves = collect_intersect_leaves(rec, children, *euclidean);
            Profile2D::Intersect { children: leaves.into_iter().map(|c| resolve_profile_2d(doc, rec, c, ctx, depth + 1)).collect(), euclidean: *euclidean }
        }
        RawNode::Subtract { base, tools } => {
            let (root_base, all_tools) = collect_subtract_chain(rec, *base, tools);
            Profile2D::Subtract {
                base: Box::new(resolve_profile_2d(doc, rec, root_base, ctx, depth + 1)),
                tools: all_tools.into_iter().map(|t| resolve_profile_2d(doc, rec, t, ctx, depth + 1)).collect(),
            }
        }
        RawNode::SmoothUnion { a, b, radius } => {
            let r = eval_scalar(doc, *radius, ctx);
            if !r.is_finite() {
                return opaque("non-finite smooth-union radius");
            }
            Profile2D::SmoothUnion { a: Box::new(resolve_profile_2d(doc, rec, *a, ctx, depth + 1)), b: Box::new(resolve_profile_2d(doc, rec, *b, ctx, depth + 1)), radius: r }
        }
        RawNode::SmoothIntersect { a, b, radius } => {
            let r = eval_scalar(doc, *radius, ctx);
            if !r.is_finite() {
                return opaque("non-finite smooth-intersect radius");
            }
            Profile2D::SmoothIntersect { a: Box::new(resolve_profile_2d(doc, rec, *a, ctx, depth + 1)), b: Box::new(resolve_profile_2d(doc, rec, *b, ctx, depth + 1)), radius: r }
        }
        RawNode::SmoothSubtract { a, b, radius } => {
            let r = eval_scalar(doc, *radius, ctx);
            if !r.is_finite() {
                return opaque("non-finite smooth-subtract radius");
            }
            Profile2D::SmoothSubtract { a: Box::new(resolve_profile_2d(doc, rec, *a, ctx, depth + 1)), b: Box::new(resolve_profile_2d(doc, rec, *b, ctx, depth + 1)), radius: r }
        }
        RawNode::Fillet { boolean, a, b, radius, angle_deg, cap } => {
            let (r, ang) = (eval_scalar(doc, *radius, ctx), eval_scalar(doc, *angle_deg, ctx));
            if !r.is_finite() || !ang.is_finite() {
                return opaque("non-finite fillet parameters");
            }
            Profile2D::Fillet {
                boolean: *boolean,
                a: Box::new(resolve_profile_2d(doc, rec, *a, ctx, depth + 1)),
                b: Box::new(resolve_profile_2d(doc, rec, *b, ctx, depth + 1)),
                radius: r,
                angle_deg: ang,
                cap: cap.map(|c| Box::new(resolve_profile_2d(doc, rec, c, ctx, depth + 1))),
            }
        }
        RawNode::Chamfer { boolean, a, b, radius, cap } => {
            let r = eval_scalar(doc, *radius, ctx);
            if !r.is_finite() {
                return opaque("non-finite chamfer radius");
            }
            Profile2D::Chamfer {
                boolean: *boolean,
                a: Box::new(resolve_profile_2d(doc, rec, *a, ctx, depth + 1)),
                b: Box::new(resolve_profile_2d(doc, rec, *b, ctx, depth + 1)),
                radius: r,
                cap: cap.map(|c| Box::new(resolve_profile_2d(doc, rec, c, ctx, depth + 1))),
            }
        }
        RawNode::Offset { child, radius } => {
            let r = eval_scalar(doc, *radius, ctx);
            if !r.is_finite() {
                return opaque("non-finite offset radius");
            }
            Profile2D::Offset { child: Box::new(resolve_profile_2d(doc, rec, *child, ctx, depth + 1)), radius: r }
        }
        RawNode::FieldShift { child, delta } => {
            let d = eval_scalar(doc, *delta, ctx);
            if !d.is_finite() {
                return opaque("non-finite field shift");
            }
            Profile2D::FieldShift { child: Box::new(resolve_profile_2d(doc, rec, *child, ctx, depth + 1)), delta: d }
        }
        RawNode::Opening { child, radius, cell } => {
            let r = eval_scalar(doc, *radius, ctx);
            let c = cell.map(|s| eval_scalar(doc, s, ctx));
            if !r.is_finite() || c.is_some_and(|v| !v.is_finite()) {
                return opaque("non-finite opening parameters");
            }
            Profile2D::Opening { child: Box::new(resolve_profile_2d(doc, rec, *child, ctx, depth + 1)), radius: r, cell: c }
        }
        RawNode::Tag { name, opaque, child } => Profile2D::Tag { name: name.clone(), opaque: *opaque, child: Box::new(resolve_profile_2d(doc, rec, *child, ctx, depth + 1)) },
        RawNode::Opaque { node_id, reason } => Profile2D::OpaqueField { node_id: Some(*node_id), reason: (*reason).to_string() },
        _ => opaque("3D operation used as 2D profile"),
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_planar_transform_2d(doc: &Doc, rec: &Recorder, id: RecipeId, child: RecipeId, m: Mat4, ctx: &mut Scalars, depth: usize, non_planar_reason: &str) -> Profile2D {
    let opaque = |reason: &str| Profile2D::OpaqueField { node_id: rec.graph_node(id), reason: reason.into() };
    if !m.iter().flatten().all(|v| v.is_finite()) {
        return opaque("non-finite transform on 2D profile");
    }
    if m[0][2].abs() > 1e-12 || m[1][2].abs() > 1e-12 || m[2][0].abs() > 1e-12 || m[2][1].abs() > 1e-12 {
        return opaque(non_planar_reason);
    }
    let mut resolved_child = resolve_profile_2d(doc, rec, child, ctx, depth + 1);
    if recipe_depends_on_z(doc, rec, child) {
        if (m[2][2] - 1.0).abs() > 1e-12 {
            return opaque("Z-scaling or Z-mirroring transform on Z-dependent 2D profile");
        }
        if m[2][3].abs() > 1e-12 {
            let Some(shifted) = shift_profile_z(resolved_child, m[2][3]) else {
                return opaque("Z-shifting transform on Z-dependent 2D profile");
            };
            resolved_child = shifted;
        }
    }
    Profile2D::Transform2d { child: Box::new(resolved_child), matrix: [[m[0][0], m[0][1], m[0][3]], [m[1][0], m[1][1], m[1][3]], [0.0, 0.0, 1.0]] }
}

// An infinite field may mean an absent end or tool. Follow its selected
// inputs back to infinity, so a pole or overflow from finite inputs
// cannot silently remove a cut. Dimensions and placements stay finite.
fn field_infinity(doc: &Doc, id: NodeId, ctx: &mut Scalars) -> bool {
    let mut pending = vec![id];
    let mut seen = HashSet::new();
    while let Some(n) = pending.pop() {
        if !seen.insert(n) {
            continue;
        }
        let mut value = |i| scalar_result(doc, ScalarRef::Node(i), ctx).0;
        match doc.g.nodes[n as usize] {
            Node::Const(v) if v.is_infinite() => {}
            Node::Select(c, a, b) => pending.push(if value(c) < 0. { a } else { b }),
            Node::Un(_, a) | Node::Tag(_, a) | Node::Real(a) if value(a).is_infinite() => pending.push(a),
            Node::Bin(_, a, b) => {
                let before = pending.len();
                pending.extend([a, b].into_iter().filter(|&i| value(i).is_infinite()));
                if pending.len() == before {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

// Catalog end cuts and edge breaks are often written as e.g.
// abs(x) - (w - k*z) or (rho - r) + (c - min(z, h-z)). Preserve the
// order and metric of the field, including non-unit slopes. Never infer a
// plane by sampling. Bound both recursion and expansion of shared subtrees.
fn analytic_clip(doc: &Doc, id: NodeId, ctx: &mut Scalars, budget: &mut usize) -> Option<Box<AnalyticField>> {
    use AnalyticField as F;
    *budget = budget.checked_sub(1)?;
    let g = &doc.g;
    let axis = |n: NodeId| match g.nodes[n as usize] {
        Node::Var(v) => v.axis(),
        _ => None,
    };
    let axes = [Axis::X, Axis::Y, Axis::Z];
    let mut child = |n| analytic_clip(doc, n, ctx, budget).filter(|f| !matches!(**f, F::PositiveInfinity));
    Some(Box::new(match g.nodes[id as usize] {
        Node::Var(v) if v.axis().is_some() => F::Coordinate(axes[v.axis()?]),
        Node::Tag(_, a) => return child(a),
        Node::Lipschitz(a, k, _) if g.as_const(k) == Some(1.) => return child(a),
        _ if !g.depends_on_spatial(id) => {
            let (v, issue) = scalar_result(doc, ScalarRef::Node(id), ctx);
            if v.is_infinite() && issue.is_none() && field_infinity(doc, id, ctx) {
                return (v > 0.).then(|| Box::new(F::PositiveInfinity));
            }
            F::Constant(require_finite((v, issue), ctx))
        }
        Node::Un(UnOp::Neg, a) => F::Neg(child(a)?),
        Node::Un(UnOp::Abs, a) => F::Abs(child(a)?),
        Node::Un(UnOp::Sqrt, a) => {
            let Node::Bin(BinOp::Add, u, v) = g.nodes[a as usize] else { return None };
            let (Node::Un(UnOp::Square, x), Node::Un(UnOp::Square, y)) = (g.nodes[u as usize], g.nodes[v as usize]) else { return None };
            let (i, j) = (axis(x)?, axis(y)?);
            if i == j {
                return None;
            }
            F::Radius(axes[3 - i - j])
        }
        Node::Bin(BinOp::Div, a, b) => {
            let divisor = ScalarRef::from_non_spatial(g, b)?;
            let field = child(a)?;
            let k = eval_scalar(doc, divisor, ctx);
            if k == 0. {
                ctx.warnings.push("undefined construction scalar: division by zero".into());
                return None;
            }
            F::Divide(field, k)
        }
        Node::Bin(BinOp::Mul, a, b) => {
            let (s, f) = if g.depends_on_spatial(a) { (b, a) } else { (a, b) };
            let k = ScalarRef::from_non_spatial(g, s)?;
            let field = child(f)?;
            F::Scale(eval_scalar(doc, k, ctx), field)
        }
        Node::Bin(BinOp::Add, a, b) => F::Add(child(a)?, child(b)?),
        Node::Bin(BinOp::Sub, a, b) => F::Sub(child(a)?, child(b)?),
        Node::Bin(BinOp::Min, a, b) => F::Min(child(a)?, child(b)?),
        Node::Bin(BinOp::Max, a, b) => F::Max(child(a)?, child(b)?),
        _ => return None,
    }))
}

fn resolve_shape_node(doc: &Doc, rec: &Recorder, id: RecipeId, ctx: &mut Scalars, depth: usize) -> ShapeNode {
    let opaque = |reason: &str| ShapeNode::OpaqueField { analytic: None, node_id: rec.graph_node(id), reason: reason.into() };
    if depth > MAX_RESOLVE_DEPTH {
        return opaque("shape nesting depth exceeded");
    }
    let shape = match &rec.nodes[id.0 as usize] {
        RawNode::Box { size, center } => {
            let (sz, c) = (eval_vec3(doc, *size, ctx), eval_vec3(doc, *center, ctx));
            if all_finite(&sz) && all_finite(&c) && sz.iter().all(|&v| v >= 0.0) { ShapeNode::Box { size: sz, center: c } } else { opaque("degenerate box") }
        }
        RawNode::BoxBounds { x, y, z } => {
            let (x0, x1) = (eval_scalar(doc, x[0], ctx), eval_scalar(doc, x[1], ctx));
            let (y0, y1) = (eval_scalar(doc, y[0], ctx), eval_scalar(doc, y[1], ctx));
            let (z0, z1) = (eval_scalar(doc, z[0], ctx), eval_scalar(doc, z[1], ctx));
            if !all_finite(&[x0, x1, y0, y1, z0, z1]) {
                return opaque("non-finite box-bounds");
            }
            ShapeNode::Box {
                size: [clean_f64((x1 - x0).abs()), clean_f64((y1 - y0).abs()), clean_f64((z1 - z0).abs())],
                center: [clean_f64(0.5 * (x0 + x1)), clean_f64(0.5 * (y0 + y1)), clean_f64(0.5 * (z0 + z1))],
            }
        }
        RawNode::RoundedBox { size, radius } => {
            let (sz, r) = (eval_vec3(doc, *size, ctx), eval_scalar(doc, *radius, ctx));
            if all_finite(&sz) && r.is_finite() && r >= 0.0 && sz.iter().all(|&v| v >= 2.0 * r) {
                ShapeNode::RoundedBox { size: sz, radius: r }
            } else {
                opaque("degenerate rounded-box")
            }
        }
        RawNode::Cylinder { axis, radius, height } => {
            let (r, h) = (eval_scalar(doc, *radius, ctx), eval_scalar(doc, *height, ctx));
            if r.is_finite() && h.is_finite() && r >= 0.0 && h >= 0.0 { ShapeNode::Cylinder { axis: *axis, radius: r, height: h } } else { opaque("degenerate cylinder") }
        }
        RawNode::Sphere { radius } => {
            let r = eval_scalar(doc, *radius, ctx);
            if r.is_finite() && r >= 0.0 { ShapeNode::Sphere { radius: r } } else { opaque("degenerate sphere") }
        }
        RawNode::Cone { axis, r0, r1, z0, z1 } => {
            let (r0, r1, z0, z1) = (eval_scalar(doc, *r0, ctx), eval_scalar(doc, *r1, ctx), eval_scalar(doc, *z0, ctx), eval_scalar(doc, *z1, ctx));
            if all_finite(&[r0, r1, z0, z1]) && z0 < z1 && r0 >= 0.0 && r1 >= 0.0 { ShapeNode::Cone { axis: *axis, r0, r1, z0, z1 } } else { opaque("degenerate cone") }
        }
        RawNode::Torus { axis, major_radius, minor_radius } => {
            let (maj, min) = (eval_scalar(doc, *major_radius, ctx), eval_scalar(doc, *minor_radius, ctx));
            if maj.is_finite() && min.is_finite() && maj >= 0.0 && min >= 0.0 {
                ShapeNode::Torus { axis: *axis, major_radius: maj, minor_radius: min }
            } else {
                opaque("degenerate torus")
            }
        }
        RawNode::Capsule { axis, height, radius } => {
            let (h, r) = (eval_scalar(doc, *height, ctx), eval_scalar(doc, *radius, ctx));
            if h.is_finite() && r.is_finite() && r >= 0.0 { ShapeNode::Capsule { axis: *axis, height: h, radius: r } } else { opaque("degenerate capsule") }
        }
        RawNode::HalfSpace { normal, offset } => {
            let (n, off) = (eval_vec3(doc, *normal, ctx), eval_scalar(doc, *offset, ctx));
            if all_finite(&n) && off.is_finite() { ShapeNode::HalfSpace { normal: n, offset: off } } else { opaque("non-finite half-space") }
        }
        RawNode::Slab { axis, lo, hi } => {
            let (lo, hi) = (eval_scalar(doc, *lo, ctx), eval_scalar(doc, *hi, ctx));
            if lo.is_finite() && hi.is_finite() && lo <= hi { ShapeNode::Slab { axis: *axis, lo, hi } } else { opaque("reversed or degenerate slab") }
        }
        RawNode::Extrude { profile, axis, start, end, end_treatment } => {
            let (s, e) = (eval_scalar(doc, *start, ctx), eval_scalar(doc, *end, ctx));
            if !(s.is_finite() && e.is_finite() && s < e) {
                return opaque("reversed or degenerate extrude span");
            }
            let treatment = match end_treatment {
                Some(RawExtrudeEnd::TopRound(r)) => {
                    let r = eval_scalar(doc, *r, ctx);
                    if !r.is_finite() {
                        return opaque("non-finite extrude round radius");
                    }
                    Some(ExtrudeEndTreatment::TopRound { radius: r })
                }
                Some(RawExtrudeEnd::TopChamfer(c)) => {
                    let c = eval_scalar(doc, *c, ctx);
                    if !c.is_finite() {
                        return opaque("non-finite extrude chamfer size");
                    }
                    Some(ExtrudeEndTreatment::TopChamfer { size: c })
                }
                Some(RawExtrudeEnd::ChamferEnds(a, b)) => {
                    let (a, b) = (eval_scalar(doc, *a, ctx), eval_scalar(doc, *b, ctx));
                    if !a.is_finite() || !b.is_finite() {
                        return opaque("non-finite extrude chamfer-ends sizes");
                    }
                    Some(ExtrudeEndTreatment::ChamferEnds { start: a, end: b })
                }
                None => None,
            };
            ShapeNode::Extrude { profile: resolve_profile_2d(doc, rec, *profile, ctx, depth + 1), axis: *axis, start: s, end: e, end_treatment: treatment }
        }
        RawNode::Revolve { profile, axis } => ShapeNode::Revolve { profile: resolve_profile_2d(doc, rec, *profile, ctx, depth + 1), axis: *axis },
        RawNode::Loft { profile0, profile1, z0, z1 } => {
            let (z0, z1) = (eval_scalar(doc, *z0, ctx), eval_scalar(doc, *z1, ctx));
            if !(z0.is_finite() && z1.is_finite() && z0 < z1) {
                return opaque("reversed or degenerate loft span");
            }
            ShapeNode::Loft { profile0: resolve_profile_2d(doc, rec, *profile0, ctx, depth + 1), profile1: resolve_profile_2d(doc, rec, *profile1, ctx, depth + 1), z0, z1 }
        }
        RawNode::Sweep { profile, path, up, section_kind } => ShapeNode::Sweep {
            profile: profile.map(|p| resolve_profile_2d(doc, rec, p, ctx, depth + 1)),
            path: path.iter().map(|pt| eval_vec3(doc, *pt, ctx)).collect(),
            up: up.map(|u| eval_vec3(doc, u, ctx)),
            section_kind: match *section_kind {
                RawSweepKind::Profile => SweepKind::Profile,
                RawSweepKind::Tube(r) => SweepKind::Tube { radius: eval_scalar(doc, r, ctx) },
                RawSweepKind::Pipe { outer_radius, wall } => SweepKind::Pipe { outer_radius: eval_scalar(doc, outer_radius, ctx), wall: eval_scalar(doc, wall, ctx) },
            },
        },
        RawNode::RoutedCable { pieces, section } => ShapeNode::RoutedCable {
            pieces: pieces
                .iter()
                .map(|p| match *p {
                    RawCablePiece::Line { start, end } => CablePiece::Line { start: eval_vec3(doc, start, ctx), end: eval_vec3(doc, end, ctx) },
                    RawCablePiece::Arc { center, axis, radius, start_dir, sweep_rad } => CablePiece::Arc {
                        center: eval_vec3(doc, center, ctx),
                        axis: eval_vec3(doc, axis, ctx),
                        radius: eval_scalar(doc, radius, ctx),
                        start_dir: eval_vec3(doc, start_dir, ctx),
                        sweep_rad: eval_scalar(doc, sweep_rad, ctx),
                    },
                    RawCablePiece::Helix { center, axis, radius, start_dir, sweep_rad, climb } => CablePiece::Helix {
                        center: eval_vec3(doc, center, ctx),
                        axis: eval_vec3(doc, axis, ctx),
                        radius: eval_scalar(doc, radius, ctx),
                        start_dir: eval_vec3(doc, start_dir, ctx),
                        sweep_rad: eval_scalar(doc, sweep_rad, ctx),
                        climb: eval_scalar(doc, climb, ctx),
                    },
                })
                .collect(),
            section: match *section {
                RawCableSection::Round { radius } => CableSection::Round { radius: eval_scalar(doc, radius, ctx) },
                RawCableSection::Ribbon { width, thickness, initial_row, end_row, folded } => CableSection::Ribbon {
                    width: eval_scalar(doc, width, ctx),
                    thickness: eval_scalar(doc, thickness, ctx),
                    initial_row: eval_vec3(doc, initial_row, ctx),
                    end_row: end_row.map(|e| eval_vec3(doc, e, ctx)),
                    folded,
                },
            },
        },
        RawNode::Translate { child, offset } => {
            let off = eval_vec3(doc, *offset, ctx);
            if !all_finite(&off) {
                return opaque("non-finite translation");
            }
            ShapeNode::Translate { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), offset: off }
        }
        RawNode::Rotate { child, axis, angle_deg } => {
            let deg = eval_scalar(doc, *angle_deg, ctx);
            if !deg.is_finite() {
                return opaque("non-finite rotation");
            }
            ShapeNode::Rotate { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), axis: *axis, angle_deg: deg }
        }
        RawNode::Scale { child, factor } => {
            let s = eval_scalar(doc, *factor, ctx);
            if !s.is_finite() || s == 0.0 {
                return opaque("degenerate scale");
            }
            ShapeNode::Scale { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), factor: s }
        }
        RawNode::Mirror { child, axis } => ShapeNode::Mirror { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), axis: *axis },
        RawNode::TransformXf { child, xf } => {
            let m = eval_raw_xf_mat4(doc, xf, ctx);
            if !m.iter().flatten().all(|v| v.is_finite()) {
                return opaque("non-finite frame transform");
            }
            ShapeNode::Transform4x4 { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), matrix: m }
        }
        RawNode::TransformMat4 { child, matrix } => {
            let m = matrix.map(|row| row.map(|s| eval_scalar(doc, s, ctx)));
            if !m.iter().flatten().all(|v| v.is_finite()) {
                return opaque("non-finite matrix transform");
            }
            ShapeNode::Transform4x4 { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), matrix: m }
        }
        RawNode::Symmetric { child, axis } => ShapeNode::Symmetric { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), axis: *axis },
        RawNode::RepeatLinear { child, count, step } => {
            let c_raw = eval_scalar(doc, *count, ctx);
            let step_v = eval_vec3(doc, *step, ctx);
            let step_sq = step_v[0] * step_v[0] + step_v[1] * step_v[1] + step_v[2] * step_v[2];
            let Some(c) = parse_positive_int_count(c_raw) else {
                return opaque("non-positive or non-integer repeat-linear count");
            };
            if !(all_finite(&step_v) && step_sq > 0.0 && step_sq.is_finite()) {
                return opaque("degenerate repeat-linear step");
            }
            ShapeNode::RepeatLinear { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), count: c, step: step_v }
        }
        RawNode::RepeatPolar { child, count } => {
            let Some(c) = parse_positive_int_count(eval_scalar(doc, *count, ctx)) else {
                return opaque("non-positive or non-integer repeat-polar count");
            };
            ShapeNode::RepeatPolar { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), count: c }
        }
        RawNode::Union(children) => {
            let leaves = collect_union_leaves(rec, children);
            ShapeNode::Union { children: leaves.into_iter().map(|c| resolve_shape_node(doc, rec, c, ctx, depth + 1)).collect() }
        }
        RawNode::Intersect { children, euclidean } => {
            let leaves = collect_intersect_leaves(rec, children, *euclidean);
            ShapeNode::Intersect { children: leaves.into_iter().map(|c| resolve_shape_node(doc, rec, c, ctx, depth + 1)).collect(), euclidean: *euclidean }
        }
        RawNode::Subtract { base, tools } => {
            let (root_base, all_tools) = collect_subtract_chain(rec, *base, tools);
            ShapeNode::Subtract {
                base: Box::new(resolve_shape_node(doc, rec, root_base, ctx, depth + 1)),
                tools: all_tools.into_iter().map(|t| resolve_shape_node(doc, rec, t, ctx, depth + 1)).collect(),
            }
        }
        RawNode::SmoothUnion { a, b, radius } => {
            let r = eval_scalar(doc, *radius, ctx);
            if !r.is_finite() {
                return opaque("non-finite smooth-union radius");
            }
            ShapeNode::SmoothUnion { a: Box::new(resolve_shape_node(doc, rec, *a, ctx, depth + 1)), b: Box::new(resolve_shape_node(doc, rec, *b, ctx, depth + 1)), radius: r }
        }
        RawNode::SmoothIntersect { a, b, radius } => {
            let r = eval_scalar(doc, *radius, ctx);
            if !r.is_finite() {
                return opaque("non-finite smooth-intersect radius");
            }
            ShapeNode::SmoothIntersect { a: Box::new(resolve_shape_node(doc, rec, *a, ctx, depth + 1)), b: Box::new(resolve_shape_node(doc, rec, *b, ctx, depth + 1)), radius: r }
        }
        RawNode::SmoothSubtract { a, b, radius } => {
            let r = eval_scalar(doc, *radius, ctx);
            if !r.is_finite() {
                return opaque("non-finite smooth-subtract radius");
            }
            ShapeNode::SmoothSubtract { a: Box::new(resolve_shape_node(doc, rec, *a, ctx, depth + 1)), b: Box::new(resolve_shape_node(doc, rec, *b, ctx, depth + 1)), radius: r }
        }
        RawNode::Offset { child, radius } => {
            let r = eval_scalar(doc, *radius, ctx);
            if !r.is_finite() {
                return opaque("non-finite offset radius");
            }
            ShapeNode::Offset { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), radius: r }
        }
        RawNode::FieldShift { child, delta } => {
            let d = eval_scalar(doc, *delta, ctx);
            if !d.is_finite() {
                return opaque("non-finite field shift");
            }
            ShapeNode::FieldShift { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), delta: d }
        }
        RawNode::Shell { child, thickness } => {
            let t = eval_scalar(doc, *thickness, ctx);
            if !t.is_finite() || t < 0.0 {
                return opaque("degenerate shell thickness");
            }
            ShapeNode::Shell { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), thickness: t }
        }
        RawNode::Fillet { boolean, a, b, radius, angle_deg, cap } => {
            let (r, ang) = (eval_scalar(doc, *radius, ctx), eval_scalar(doc, *angle_deg, ctx));
            if !r.is_finite() || !ang.is_finite() {
                return opaque("non-finite fillet parameters");
            }
            ShapeNode::Fillet {
                boolean: *boolean,
                a: Box::new(resolve_shape_node(doc, rec, *a, ctx, depth + 1)),
                b: Box::new(resolve_shape_node(doc, rec, *b, ctx, depth + 1)),
                radius: r,
                angle_deg: ang,
                cap: cap.map(|c| Box::new(resolve_shape_node(doc, rec, c, ctx, depth + 1))),
            }
        }
        RawNode::Chamfer { boolean, a, b, radius, cap } => {
            let r = eval_scalar(doc, *radius, ctx);
            if !r.is_finite() {
                return opaque("non-finite chamfer radius");
            }
            ShapeNode::Chamfer {
                boolean: *boolean,
                a: Box::new(resolve_shape_node(doc, rec, *a, ctx, depth + 1)),
                b: Box::new(resolve_shape_node(doc, rec, *b, ctx, depth + 1)),
                radius: r,
                cap: cap.map(|c| Box::new(resolve_shape_node(doc, rec, c, ctx, depth + 1))),
            }
        }
        RawNode::Opening { child, radius, cell } => {
            let r = eval_scalar(doc, *radius, ctx);
            let c = cell.map(|s| eval_scalar(doc, s, ctx));
            if !r.is_finite() || c.is_some_and(|v| !v.is_finite()) {
                return opaque("non-finite opening parameters");
            }
            ShapeNode::Opening { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)), radius: r, cell: c }
        }
        RawNode::Neg(child) => ShapeNode::Complement { child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)) },
        RawNode::Tag { name, opaque, child } => ShapeNode::Tag { name: name.clone(), opaque: *opaque, child: Box::new(resolve_shape_node(doc, rec, *child, ctx, depth + 1)) },
        RawNode::VaryingRect { width, height } => {
            let (Some(width), Some(height)) = (analytic_clip(doc, *width, ctx, &mut 32), analytic_clip(doc, *height, ctx, &mut 32)) else {
                return opaque("space-varying rectangle");
            };
            ShapeNode::OpaqueField { node_id: rec.graph_node(id), reason: "space-varying rectangle".into(), analytic: Some(Box::new(AnalyticField::VaryingRect { width, height })) }
        }
        RawNode::ThreadIso { diameter, pitch, file } => {
            ctx.has_threads = true;
            let (diameter, pitch) = (eval_scalar(doc, *diameter, ctx), eval_scalar(doc, *pitch, ctx));
            if pitch == 0. {
                ctx.warnings.push("undefined construction scalar: division by zero in thread-iso".into());
            }
            if !(diameter > 0. && pitch > 0.) {
                return opaque("invalid ISO thread");
            }
            ShapeNode::OpaqueField {
                node_id: rec.graph_node(id),
                reason: "helical thread".into(),
                analytic: Some(Box::new(AnalyticField::ThreadIso { diameter, pitch, file: file.clone() })),
            }
        }
        RawNode::CornerFillet { u, v, radius } => {
            let radius = eval_scalar(doc, *radius, ctx);
            let (Some(u), Some(v)) = (analytic_clip(doc, *u, ctx, &mut 32), analytic_clip(doc, *v, ctx, &mut 32)) else { return opaque("custom corner fillet") };
            ShapeNode::OpaqueField { node_id: rec.graph_node(id), reason: "corner fillet".into(), analytic: Some(Box::new(AnalyticField::CornerFillet { u, v, radius })) }
        }
        RawNode::Opaque { node_id, reason } => {
            let analytic = match *reason {
                "custom field" => analytic_clip(doc, *node_id, ctx, &mut 32),
                _ => None,
            };
            ShapeNode::OpaqueField { analytic, node_id: Some(*node_id), reason: (*reason).to_string() }
        }
        // Any bare 2D profile (including a drafted polygon, which continues straight beyond [z0, z1])
        // used directly in 3D is an unbounded Z-prism.
        RawNode::Rect2d { .. }
        | RawNode::Circle2d { .. }
        | RawNode::RoundedRect2d { .. }
        | RawNode::Ring2d { .. }
        | RawNode::Hexagon2d { .. }
        | RawNode::Slot2d { .. }
        | RawNode::Polygon { .. } => ShapeNode::InfinitePrism { profile: resolve_profile_2d(doc, rec, id, ctx, depth + 1) },
    };
    // Only the feature reader requests names. Keep the public construction
    // tree faithful to explicit tags and leave the graph itself untouched.
    if depth > 0
        && let Some(names) = &ctx.feature_names
        && let Some(name) = names.get(&id)
    {
        ShapeNode::Tag { name: (*name).to_owned(), opaque: false, child: Box::new(shape) }
    } else {
        shape
    }
}

// A function can cross the construction boundary without serializing the
// environment only when every operand is a literal or one of its parameters.
fn arithmetic(expr: &crate::Sexp, params: &[String]) -> bool {
    use crate::SK;
    match &expr.k {
        SK::Num(n, None, _) => n.is_finite(),
        SK::Sym(name) => params.contains(name),
        SK::List(items) => items.split_first().is_some_and(|(op, operands)| matches!(op.sym(), Some("+" | "-" | "*" | "/")) && operands.iter().all(|e| arithmetic(e, params))),
        _ => false,
    }
}

fn body_argument(doc: &Doc, v: &Value, ctx: &Ctx) -> Option<BodyArgument> {
    Some(match v {
        Value::Field(id, unit) if !doc.g.depends_on_spatial(*id) => {
            let number = doc.scalar(*id, ctx);
            if !number.is_finite() {
                return None;
            }
            BodyArgument::Number(number, matches!(unit, Some(s) if s.unit.quantity == crate::units::Quantity::Angle))
        }
        Value::Fn(crate::Callable::Closure(f)) if !f.rest && arithmetic(&f.body, &f.params) => BodyArgument::Lambda(f.params.clone(), f.body.to_string()),
        Value::Vec(vs) => BodyArgument::Vector(vs.iter().map(|x| body_argument(doc, x, ctx)).collect::<Option<_>>()?),
        _ => BodyArgument::Data(attr_to_json(doc, v, ctx)?),
    })
}

fn attr_to_json(doc: &Doc, v: &Value, ctx: &Ctx) -> Option<serde_json::Value> {
    match v {
        Value::Field(id, _) if !doc.g.depends_on_spatial(*id) => {
            let val = clean_f64(doc.scalar(*id, ctx));
            serde_json::Number::from_f64(val).map(serde_json::Value::Number)
        }
        Value::Str(s) => Some(serde_json::Value::String(s.clone())),
        Value::Vec(vs) => {
            let arr: Option<Vec<serde_json::Value>> = vs.iter().map(|x| attr_to_json(doc, x, ctx)).collect();
            arr.map(serde_json::Value::Array)
        }
        Value::Data(d) => Some(d.value().clone()),
        _ => None,
    }
}

fn resolve_material(doc: &Doc, attrs: &[(String, Value)], ctx: &Ctx) -> Option<MaterialInfo> {
    let name = attrs.iter().find(|(k, _)| k == "material").and_then(|(_, v)| match v {
        Value::Str(s) => Some(s.clone()),
        Value::Data(d) => d.value().get("name").and_then(|n| n.as_str()).map(str::to_string),
        _ => None,
    });
    let density = attrs
        .iter()
        .find(|(k, _)| k == "density")
        .and_then(|(_, v)| match v {
            Value::Field(id, _) if !doc.g.depends_on_spatial(*id) => {
                let d = clean_f64(doc.scalar(*id, ctx));
                d.is_finite().then_some(d)
            }
            _ => None,
        })
        .or_else(|| crate::materials::material_property(attrs, "density").filter(|d| d.is_finite()));
    let color = attrs.iter().find(|(k, _)| k == "color").and_then(|(_, v)| attr_to_json(doc, v, ctx));
    if name.is_none() && density.is_none() && color.is_none() { None } else { Some(MaterialInfo { name, density, color }) }
}

fn resolve_threads(body: &Body) -> (Vec<ThreadAnnotation>, Option<String>) {
    let Some((_, val)) = body.attrs.iter().find(|(k, _)| k == "threads") else {
        return (Vec::new(), None);
    };
    let frame_names: Vec<&str> = body.frames.iter().map(|(n, _)| n.as_str()).collect();
    match crate::threads::parse_entries(val, &body.name, &frame_names) {
        Ok(entries) => (
            entries
                .into_iter()
                .map(|(frame, e)| ThreadAnnotation {
                    frame,
                    pattern: e.pattern,
                    spec: e.spec,
                    metric: e.metric.map(|m| MetricThreadInfo { major_mm: m.major_mm, pitch_mm: m.pitch_mm, depth_mm: m.depth_mm, thru: m.thru }),
                })
                .collect(),
            None,
        ),
        Err(err) => (Vec::new(), Some(err)),
    }
}

fn resolve_body(doc: &Doc, body: &Body, ctx: &mut Scalars) -> BodyConstruction {
    let start = ctx.warnings.len();
    let shape = doc.resolve_shape(body.shape, ctx);
    let frames = body.frames.iter().map(|(name, xf)| FrameConstruction { name: name.clone(), local: eval_xf_mat4(doc, xf, ctx) }).collect();
    ctx.locate(start, &body.name);
    let (threads, threads_error) = resolve_threads(body);
    let material = resolve_material(doc, &body.attrs, ctx.pose);
    let mut attrs = BTreeMap::new();
    for (k, v) in body.attrs.iter() {
        if let Some(j) = attr_to_json(doc, v, ctx.pose) {
            attrs.insert(k.clone(), j);
        }
    }
    let is_routed_cable = shape.has_routed_cable();
    BodyConstruction {
        arguments: doc
            .construction
            .as_ref()
            .and_then(|r| r.arguments.get(&body.name))
            .map(|args| args.iter().map(|v| body_argument(doc, v, ctx.pose).unwrap_or(BodyArgument::Unsupported)).collect()),
        belt: doc.construction.as_ref().and_then(|r| r.belts.get(&body.name)).and_then(|args| attr_to_json(doc, args, ctx.pose)),
        name: body.name.clone(),
        of: body.of.clone(),
        file: body.file.to_string(),
        shape,
        frames,
        threads,
        threads_error,
        material,
        attrs,
        is_routed_cable,
        folded_sheet: body.folded,
    }
}

impl Doc {
    /// Whether this document was loaded with construction recording enabled.
    pub fn has_construction(&self) -> bool {
        self.construction.is_some()
    }

    /// Resolve the recorded construction tree for a single graph `NodeId` at `(ctx, t)`.
    /// Returns `ShapeNode::OpaqueField` if recording was not enabled or if the field is custom math.
    pub fn shape_construction(&self, node_id: NodeId, ctx: &Ctx) -> ShapeNode {
        self.resolve_shape(node_id, &mut Scalars::new(ctx))
    }

    /// Feature hints include the nearest named definition (or explicit tag).
    /// Suppress aliases: the same graph node can have several local names.
    pub fn shape_features(&self, node: NodeId, ctx: &Ctx, placement: ink_kernel::rigid::Rigid) -> Vec<super::Feature> {
        let mut scalars = Scalars::new(ctx);
        let Some(rec) = &self.construction else { return Vec::new() };
        let mut names = FxMap::default();
        for (name, value) in &self.defs {
            if let Value::Field(id, _) = value
                && let Some(&recipe) = rec.by_node.get(id)
            {
                names.entry(recipe).and_modify(|n| *n = "").or_insert(name.as_str());
            }
        }
        names.retain(|_, name| !name.is_empty());
        scalars.feature_names = Some(names);
        self.resolve_shape(node, &mut scalars).features(placement)
    }

    fn resolve_shape(&self, node_id: NodeId, ctx: &mut Scalars) -> ShapeNode {
        let Some(rec) = &self.construction else {
            return ShapeNode::OpaqueField { analytic: None, node_id: Some(node_id), reason: "construction recording disabled".into() };
        };
        if let Some(&recipe) = rec.by_node.get(&node_id) {
            let before = ctx.warnings.len();
            let shape = resolve_shape_node(self, rec, recipe, ctx, 0);
            if let Some(reason) = ctx.warnings.get(before) {
                return ShapeNode::OpaqueField { analytic: None, node_id: Some(node_id), reason: reason.clone() };
            }
            shape
        } else {
            ShapeNode::OpaqueField { analytic: None, node_id: Some(node_id), reason: "custom math field".into() }
        }
    }

    /// Resolve construction for a single named `body` at `(ctx, t)`.
    pub fn body_construction(&self, name: &str, ctx: &Ctx) -> Option<BodyConstruction> {
        let body = self.body(name)?;
        Some(resolve_body(self, body, &mut Scalars::new(ctx)))
    }

    fn import_assignments(&self, ctx: &Ctx) -> BTreeMap<String, serde_json::Value> {
        let numbers = self.set_at.keys().map(|&i| {
            let p = &self.params[i];
            (p.name.clone(), serde_json::Value::from(ctx.params.get(i).copied().unwrap_or(p.default)))
        });
        let texts = self.texts.iter().filter(|p| p.set_at.is_some()).map(|p| (p.name.clone(), serde_json::Value::String(p.value.clone())));
        numbers.chain(texts).collect()
    }

    /// Resolve construction for the entire document (all bodies, default placed instances, and assemblies) at `(ctx, t)`.
    /// Propagates any error from resolving the document's default target rather than returning empty instances.
    pub fn construction(&mut self, ctx: &Ctx) -> Result<DocConstruction, String> {
        let items = self.default_items()?;
        let mut scalars = Scalars::new(ctx);
        let bodies: Vec<BodyConstruction> = self.bodies.iter().map(|b| resolve_body(self, b, &mut scalars)).collect();
        let instances = self.resolve_instances(&items, &mut scalars);
        let assemblies = self.resolve_assemblies(&mut scalars, None);
        let thread_sources = self.thread_sources(&scalars);
        let warnings = scalars.finish(&bodies);
        Ok(DocConstruction {
            assignments: self.import_assignments(ctx),
            imports: self.construction.as_ref().map(|r| r.imports.clone()).unwrap_or_default(),
            schema_version: CONSTRUCTION_SCHEMA_VERSION,
            units: "mm".into(),
            pose_s: clean_f64(ctx.t),
            thread_sources,
            bodies,
            instances,
            assemblies,
            warnings,
        })
    }

    /// Resolve construction for a specific target (body, assembly, or instance path) at `(ctx, t)`.
    /// Only bodies and assemblies actually referenced by `target` are included.
    pub fn construction_for(&mut self, target: &str, ctx: &Ctx) -> Result<DocConstruction, String> {
        let items = self.items(target)?;
        let mut scalars = Scalars::new(ctx);
        let instances = self.resolve_instances(&items, &mut scalars);
        let mut seen = HashSet::new();
        let mut bodies = Vec::new();
        for inst in &instances {
            if seen.insert(inst.body.clone())
                && let Some(b) = self.body(&inst.body)
            {
                bodies.push(resolve_body(self, b, &mut scalars));
            }
        }
        let needed_assemblies = self.collect_target_assemblies(target);
        let assemblies = self.resolve_assemblies(&mut scalars, Some(&needed_assemblies));
        let thread_sources = self.thread_sources(&scalars);
        let warnings = scalars.finish(&bodies);
        Ok(DocConstruction {
            assignments: self.import_assignments(ctx),
            imports: self.construction.as_ref().map(|r| r.imports.clone()).unwrap_or_default(),
            schema_version: CONSTRUCTION_SCHEMA_VERSION,
            units: "mm".into(),
            pose_s: clean_f64(ctx.t),
            thread_sources,
            bodies,
            instances,
            assemblies,
            warnings,
        })
    }

    fn thread_sources(&self, scalars: &Scalars) -> Vec<String> {
        if !scalars.has_threads {
            return vec![];
        }
        let modules = self.files.iter().skip(1).map(|f| f.member.as_ref().map_or(&f.path, |m| &m.family));
        // A read-json above the modules' common directory changes the
        // root of the verification copy. Include physical reads only.
        // Generated members have no file of their own, just their index.
        let data = self
            .files_read()
            .iter()
            .filter_map(|(path, hash)| (hash.is_some() && (path.extension().is_some_and(|ext| ext == "json") || self.json.contains_key(path))).then_some(path));
        modules.chain(data).filter_map(|p| p.to_str().map(str::to_owned)).collect()
    }

    fn collect_target_assemblies(&mut self, target: &str) -> HashSet<String> {
        let mut needed = HashSet::new();
        let Some(t) = self.target(target) else {
            return needed;
        };
        let mut stack = Vec::new();
        if self.assembly(&t.def).is_some() {
            stack.push(t.def);
        }
        while let Some(name) = stack.pop() {
            if !needed.insert(name.clone()) {
                continue;
            }
            if let Some(a) = self.assembly(&name) {
                for inst in &a.instances {
                    if self.assembly(&inst.child).is_some() {
                        stack.push(inst.child.clone());
                    }
                }
            }
        }
        needed
    }

    fn resolve_instances(&self, items: &[crate::Item], ctx: &mut Scalars) -> Vec<InstanceConstruction> {
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let start = ctx.warnings.len();
            let (body_name, world) = match &item.instance {
                Some((b, xf)) => (b.clone(), eval_xf_mat4(self, xf, ctx)),
                None => (item.label.clone(), super::ir::mat4_identity()),
            };
            let (frames, threads, threads_error, material) = if let Some(b) = self.body(&body_name) {
                let frames = b
                    .frames
                    .iter()
                    .map(|(name, xf)| {
                        let local = eval_xf_mat4(self, xf, ctx);
                        let world_f = mat4_mul(&world, &local);
                        PlacedFrameConstruction { name: name.clone(), local, world: world_f }
                    })
                    .collect();
                let (threads, threads_error) = resolve_threads(b);
                (frames, threads, threads_error, resolve_material(self, &b.attrs, ctx.pose))
            } else {
                (Vec::new(), Vec::new(), None, None)
            };
            ctx.locate(start, &item.label);
            out.push(InstanceConstruction { path: item.label.clone(), body: body_name, transform: world, frames, threads, threads_error, material });
        }
        out
    }

    fn resolve_assemblies(&self, ctx: &mut Scalars, filter: Option<&HashSet<String>>) -> Vec<AssemblyConstruction> {
        self.assemblies
            .iter()
            .filter(|a| filter.is_none_or(|f| f.contains(&a.name)))
            .map(|a| {
                let start = ctx.warnings.len();
                let assembly = AssemblyConstruction {
                    harness: self.construction.as_ref().is_some_and(|r| r.harnesses.contains(&a.name)),
                    name: a.name.clone(),
                    of: a.of.clone(),
                    file: a.file.to_string(),
                    frames: a.frames.iter().map(|(n, xf)| FrameConstruction { name: n.clone(), local: eval_xf_mat4(self, xf, ctx) }).collect(),
                    children: a
                        .instances
                        .iter()
                        .map(|i| AssemblyChildConstruction { name: i.name.clone(), child: i.child.clone(), transform: eval_xf_mat4(self, &i.at, ctx) })
                        .collect(),
                };
                ctx.locate(start, &a.name);
                assembly
            })
            .collect()
    }
}
