//! Opt-in zero-cost-when-off construction recorder attached to `Doc`.
//!
//! When recording is active, canonical `std` operations suppress inner SDF math recording
//! via `suppress_depth`, recording a single structured `RawNode` per geometric operation.

use super::ir::{Axis, BlendBoolean};
use crate::graph::{BinOp, Graph, Node, NodeId, UnOp, Var};
use crate::{Doc, FxMap, Value, Xf};

/// Arena index into `Recorder::nodes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RecipeId(pub(crate) u32);

/// Non-spatial scalar captured during evaluation: constants are stored inline so `par_import`
/// needs no extra graph root remapping and resolution needs no tape evaluation.
/// Space-varying expressions (reading `x`, `y`, or `z`) are rejected at capture time so the
/// IR never collapses spatially varying parameters to their origin value.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ScalarRef {
    Const(f64),
    Node(NodeId),
}

impl ScalarRef {
    #[inline]
    pub(crate) fn from_non_spatial(g: &Graph, id: NodeId) -> Option<Self> {
        if let Some(v) = g.as_const(id) {
            return Some(Self::Const(v));
        }
        if g.depends_on_spatial(id) {
            return None;
        }
        Some(Self::Node(id))
    }

    #[inline]
    pub(crate) fn push_root(&self, roots: &mut Vec<NodeId>) {
        if let Self::Node(id) = *self {
            roots.push(id);
        }
    }

    #[inline]
    pub(crate) fn remap(&mut self, map: &impl Fn(NodeId) -> NodeId) {
        if let Self::Node(id) = self {
            *id = map(*id);
        }
    }
}

/// Parametric non-spatial rigid/affine frame captured from `Xf`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RawXf {
    pub(crate) r: [[ScalarRef; 3]; 3],
    pub(crate) t: [ScalarRef; 3],
}

impl RawXf {
    pub(crate) fn from_xf(g: &Graph, xf: &Xf) -> Option<Self> {
        let mut r = [[ScalarRef::Const(0.0); 3]; 3];
        for (i, row) in xf.r.iter().enumerate() {
            for (j, &n) in row.iter().enumerate() {
                r[i][j] = ScalarRef::from_non_spatial(g, n)?;
            }
        }
        let t = [ScalarRef::from_non_spatial(g, xf.t[0])?, ScalarRef::from_non_spatial(g, xf.t[1])?, ScalarRef::from_non_spatial(g, xf.t[2])?];
        Some(Self { r, t })
    }

    pub(crate) fn push_roots(&self, roots: &mut Vec<NodeId>) {
        for row in &self.r {
            for s in row {
                s.push_root(roots);
            }
        }
        for s in &self.t {
            s.push_root(roots);
        }
    }

    pub(crate) fn remap(&mut self, map: &impl Fn(NodeId) -> NodeId) {
        for row in &mut self.r {
            for s in row {
                s.remap(map);
            }
        }
        for s in &mut self.t {
            s.remap(map);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum RawExtrudeEnd {
    TopRound(ScalarRef),
    TopChamfer(ScalarRef),
    ChamferEnds(ScalarRef, ScalarRef),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum RawSweepKind {
    Profile,
    Tube(ScalarRef),
    Pipe { outer_radius: ScalarRef, wall: ScalarRef },
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum RawCablePiece {
    Line { start: [ScalarRef; 3], end: [ScalarRef; 3] },
    Arc { center: [ScalarRef; 3], axis: [ScalarRef; 3], radius: ScalarRef, start_dir: [ScalarRef; 3], sweep_rad: ScalarRef },
    Helix { center: [ScalarRef; 3], axis: [ScalarRef; 3], radius: ScalarRef, start_dir: [ScalarRef; 3], sweep_rad: ScalarRef, climb: ScalarRef },
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum RawCableSection {
    Round { radius: ScalarRef },
    Ribbon { width: ScalarRef, thickness: ScalarRef, initial_row: [ScalarRef; 3], end_row: Option<[ScalarRef; 3]>, folded: bool },
}

/// Raw parametric construction node recorded during evaluation.
#[derive(Clone, Debug)]
pub(crate) enum RawNode {
    // --- 2D Primitives ---
    Rect2d { width: ScalarRef, height: ScalarRef },
    Circle2d { radius: ScalarRef },
    RoundedRect2d { width: ScalarRef, height: ScalarRef, radius: ScalarRef },
    Ring2d { inner_radius: ScalarRef, outer_radius: ScalarRef },
    Hexagon2d { across_flats: ScalarRef },
    Slot2d { width: ScalarRef, length: ScalarRef },
    Polygon { vertices: Vec<[f64; 4]>, draft: Option<(Vec<f64>, f64, f64)> },

    // --- 3D Primitives ---
    Box { size: [ScalarRef; 3], center: [ScalarRef; 3] },
    BoxBounds { x: [ScalarRef; 2], y: [ScalarRef; 2], z: [ScalarRef; 2] },
    RoundedBox { size: [ScalarRef; 3], radius: ScalarRef },
    Cylinder { axis: Axis, radius: ScalarRef, height: ScalarRef },
    Sphere { radius: ScalarRef },
    Cone { axis: Axis, r0: ScalarRef, r1: ScalarRef, z0: ScalarRef, z1: ScalarRef },
    Torus { axis: Axis, major_radius: ScalarRef, minor_radius: ScalarRef },
    Capsule { axis: Axis, height: ScalarRef, radius: ScalarRef },
    HalfSpace { normal: [ScalarRef; 3], offset: ScalarRef },
    Slab { axis: Axis, lo: ScalarRef, hi: ScalarRef },
    Extrude { profile: RecipeId, axis: Axis, start: ScalarRef, end: ScalarRef, end_treatment: Option<RawExtrudeEnd> },
    Revolve { profile: RecipeId, axis: Axis },
    Loft { profile0: RecipeId, profile1: RecipeId, z0: ScalarRef, z1: ScalarRef },
    Sweep { profile: Option<RecipeId>, path: Vec<[ScalarRef; 3]>, up: Option<[ScalarRef; 3]>, section_kind: RawSweepKind },
    RoutedCable { pieces: Vec<RawCablePiece>, section: RawCableSection },

    // --- Transforms ---
    Translate { child: RecipeId, offset: [ScalarRef; 3] },
    Rotate { child: RecipeId, axis: Axis, angle_deg: ScalarRef },
    Scale { child: RecipeId, factor: ScalarRef },
    Mirror { child: RecipeId, axis: Axis },
    TransformXf { child: RecipeId, xf: RawXf },
    TransformMat4 { child: RecipeId, matrix: [[ScalarRef; 4]; 4] },
    Symmetric { child: RecipeId, axis: Axis },
    RepeatLinear { child: RecipeId, count: ScalarRef, step: [ScalarRef; 3] },
    RepeatPolar { child: RecipeId, count: ScalarRef },

    // --- Booleans & modifiers ---
    Union(Vec<RecipeId>),
    Intersect { children: Vec<RecipeId>, euclidean: bool },
    Subtract { base: RecipeId, tools: Vec<RecipeId> },
    SmoothUnion { a: RecipeId, b: RecipeId, radius: ScalarRef },
    SmoothIntersect { a: RecipeId, b: RecipeId, radius: ScalarRef },
    SmoothSubtract { a: RecipeId, b: RecipeId, radius: ScalarRef },
    Offset { child: RecipeId, radius: ScalarRef },
    FieldShift { child: RecipeId, delta: ScalarRef },
    Shell { child: RecipeId, thickness: ScalarRef },
    Fillet { boolean: BlendBoolean, a: RecipeId, b: RecipeId, radius: ScalarRef, angle_deg: ScalarRef, cap: Option<RecipeId> },
    Chamfer { boolean: BlendBoolean, a: RecipeId, b: RecipeId, radius: ScalarRef, cap: Option<RecipeId> },
    Opening { child: RecipeId, radius: ScalarRef, cell: Option<ScalarRef> },
    Neg(RecipeId),
    Tag { name: String, opaque: bool, child: RecipeId },
    Opaque { node_id: NodeId, reason: &'static str },
}

impl RawNode {
    fn push_scalar_roots(&self, roots: &mut Vec<NodeId>) {
        fn p3(roots: &mut Vec<NodeId>, a: &[ScalarRef; 3]) {
            for s in a {
                s.push_root(roots);
            }
        }
        match self {
            Self::Rect2d { width, height } => {
                width.push_root(roots);
                height.push_root(roots);
            }
            Self::Circle2d { radius } | Self::Sphere { radius } | Self::Hexagon2d { across_flats: radius } => radius.push_root(roots),
            Self::RoundedRect2d { width, height, radius } => {
                width.push_root(roots);
                height.push_root(roots);
                radius.push_root(roots);
            }
            Self::Ring2d { inner_radius, outer_radius } => {
                inner_radius.push_root(roots);
                outer_radius.push_root(roots);
            }
            Self::Slot2d { width, length } => {
                width.push_root(roots);
                length.push_root(roots);
            }
            Self::Polygon { .. }
            | Self::Revolve { .. }
            | Self::Mirror { .. }
            | Self::Symmetric { .. }
            | Self::Union(_)
            | Self::Intersect { .. }
            | Self::Subtract { .. }
            | Self::Neg(_)
            | Self::Tag { .. } => {}
            Self::Box { size, center } => {
                p3(roots, size);
                p3(roots, center);
            }
            Self::BoxBounds { x, y, z } => {
                for s in x.iter().chain(y).chain(z) {
                    s.push_root(roots);
                }
            }
            Self::RoundedBox { size, radius } => {
                p3(roots, size);
                radius.push_root(roots);
            }
            Self::Cylinder { radius, height, .. } | Self::Capsule { height, radius, .. } => {
                radius.push_root(roots);
                height.push_root(roots);
            }
            Self::Cone { r0, r1, z0, z1, .. } => {
                r0.push_root(roots);
                r1.push_root(roots);
                z0.push_root(roots);
                z1.push_root(roots);
            }
            Self::Torus { major_radius, minor_radius, .. } => {
                major_radius.push_root(roots);
                minor_radius.push_root(roots);
            }
            Self::HalfSpace { normal, offset } => {
                p3(roots, normal);
                offset.push_root(roots);
            }
            Self::Slab { lo, hi, .. } => {
                lo.push_root(roots);
                hi.push_root(roots);
            }
            Self::Extrude { start, end, end_treatment, .. } => {
                start.push_root(roots);
                end.push_root(roots);
                match end_treatment {
                    Some(RawExtrudeEnd::TopRound(r)) | Some(RawExtrudeEnd::TopChamfer(r)) => r.push_root(roots),
                    Some(RawExtrudeEnd::ChamferEnds(a, b)) => {
                        a.push_root(roots);
                        b.push_root(roots);
                    }
                    None => {}
                }
            }
            Self::Loft { z0, z1, .. } => {
                z0.push_root(roots);
                z1.push_root(roots);
            }
            Self::Sweep { path, up, section_kind, .. } => {
                for pt in path {
                    p3(roots, pt);
                }
                if let Some(u) = up {
                    p3(roots, u);
                }
                match section_kind {
                    RawSweepKind::Profile => {}
                    RawSweepKind::Tube(r) => r.push_root(roots),
                    RawSweepKind::Pipe { outer_radius, wall } => {
                        outer_radius.push_root(roots);
                        wall.push_root(roots);
                    }
                }
            }
            Self::RoutedCable { pieces, section } => {
                for piece in pieces {
                    match piece {
                        RawCablePiece::Line { start, end } => {
                            p3(roots, start);
                            p3(roots, end);
                        }
                        RawCablePiece::Arc { center, axis, radius, start_dir, sweep_rad } => {
                            p3(roots, center);
                            p3(roots, axis);
                            radius.push_root(roots);
                            p3(roots, start_dir);
                            sweep_rad.push_root(roots);
                        }
                        RawCablePiece::Helix { center, axis, radius, start_dir, sweep_rad, climb } => {
                            p3(roots, center);
                            p3(roots, axis);
                            radius.push_root(roots);
                            p3(roots, start_dir);
                            sweep_rad.push_root(roots);
                            climb.push_root(roots);
                        }
                    }
                }
                match section {
                    RawCableSection::Round { radius } => radius.push_root(roots),
                    RawCableSection::Ribbon { width, thickness, initial_row, end_row, .. } => {
                        width.push_root(roots);
                        thickness.push_root(roots);
                        p3(roots, initial_row);
                        if let Some(er) = end_row {
                            p3(roots, er);
                        }
                    }
                }
            }
            Self::Translate { offset, .. } => p3(roots, offset),
            Self::Rotate { angle_deg, .. } => angle_deg.push_root(roots),
            Self::Scale { factor, .. } => factor.push_root(roots),
            Self::TransformXf { xf, .. } => xf.push_roots(roots),
            Self::TransformMat4 { matrix, .. } => {
                for row in matrix {
                    for s in row {
                        s.push_root(roots);
                    }
                }
            }
            Self::RepeatLinear { count, step, .. } => {
                count.push_root(roots);
                p3(roots, step);
            }
            Self::RepeatPolar { count, .. } => count.push_root(roots),
            Self::SmoothUnion { radius, .. }
            | Self::SmoothIntersect { radius, .. }
            | Self::SmoothSubtract { radius, .. }
            | Self::Offset { radius, .. }
            | Self::Chamfer { radius, .. } => radius.push_root(roots),
            Self::FieldShift { delta, .. } => delta.push_root(roots),
            Self::Opening { radius, cell, .. } => {
                radius.push_root(roots);
                if let Some(c) = cell {
                    c.push_root(roots);
                }
            }
            Self::Shell { thickness, .. } => thickness.push_root(roots),
            Self::Fillet { radius, angle_deg, .. } => {
                radius.push_root(roots);
                angle_deg.push_root(roots);
            }
            Self::Opaque { node_id, .. } => roots.push(*node_id),
        }
    }

    fn remap(&mut self, recipe_offset: u32, map_node: &impl Fn(NodeId) -> NodeId) {
        let mr = |r: &mut RecipeId| r.0 += recipe_offset;
        let m3 = |a: &mut [ScalarRef; 3]| {
            for s in a {
                s.remap(map_node);
            }
        };
        match self {
            Self::Rect2d { width, height } => {
                width.remap(map_node);
                height.remap(map_node);
            }
            Self::Circle2d { radius } | Self::Sphere { radius } | Self::Hexagon2d { across_flats: radius } => radius.remap(map_node),
            Self::RoundedRect2d { width, height, radius } => {
                width.remap(map_node);
                height.remap(map_node);
                radius.remap(map_node);
            }
            Self::Ring2d { inner_radius, outer_radius } => {
                inner_radius.remap(map_node);
                outer_radius.remap(map_node);
            }
            Self::Slot2d { width, length } => {
                width.remap(map_node);
                length.remap(map_node);
            }
            Self::Polygon { .. } => {}
            Self::Box { size, center } => {
                m3(size);
                m3(center);
            }
            Self::BoxBounds { x, y, z } => {
                for s in x.iter_mut().chain(y).chain(z) {
                    s.remap(map_node);
                }
            }
            Self::RoundedBox { size, radius } => {
                m3(size);
                radius.remap(map_node);
            }
            Self::Cylinder { radius, height, .. } | Self::Capsule { height, radius, .. } => {
                radius.remap(map_node);
                height.remap(map_node);
            }
            Self::Cone { r0, r1, z0, z1, .. } => {
                r0.remap(map_node);
                r1.remap(map_node);
                z0.remap(map_node);
                z1.remap(map_node);
            }
            Self::Torus { major_radius, minor_radius, .. } => {
                major_radius.remap(map_node);
                minor_radius.remap(map_node);
            }
            Self::HalfSpace { normal, offset } => {
                m3(normal);
                offset.remap(map_node);
            }
            Self::Slab { lo, hi, .. } => {
                lo.remap(map_node);
                hi.remap(map_node);
            }
            Self::Extrude { profile, start, end, end_treatment, .. } => {
                mr(profile);
                start.remap(map_node);
                end.remap(map_node);
                match end_treatment {
                    Some(RawExtrudeEnd::TopRound(r)) | Some(RawExtrudeEnd::TopChamfer(r)) => r.remap(map_node),
                    Some(RawExtrudeEnd::ChamferEnds(a, b)) => {
                        a.remap(map_node);
                        b.remap(map_node);
                    }
                    None => {}
                }
            }
            Self::Revolve { profile, .. } => mr(profile),
            Self::Loft { profile0, profile1, z0, z1 } => {
                mr(profile0);
                mr(profile1);
                z0.remap(map_node);
                z1.remap(map_node);
            }
            Self::Sweep { profile, path, up, section_kind } => {
                if let Some(p) = profile {
                    mr(p);
                }
                for pt in path {
                    m3(pt);
                }
                if let Some(u) = up {
                    m3(u);
                }
                match section_kind {
                    RawSweepKind::Profile => {}
                    RawSweepKind::Tube(r) => r.remap(map_node),
                    RawSweepKind::Pipe { outer_radius, wall } => {
                        outer_radius.remap(map_node);
                        wall.remap(map_node);
                    }
                }
            }
            Self::RoutedCable { pieces, section } => {
                for piece in pieces {
                    match piece {
                        RawCablePiece::Line { start, end } => {
                            m3(start);
                            m3(end);
                        }
                        RawCablePiece::Arc { center, axis, radius, start_dir, sweep_rad } => {
                            m3(center);
                            m3(axis);
                            radius.remap(map_node);
                            m3(start_dir);
                            sweep_rad.remap(map_node);
                        }
                        RawCablePiece::Helix { center, axis, radius, start_dir, sweep_rad, climb } => {
                            m3(center);
                            m3(axis);
                            radius.remap(map_node);
                            m3(start_dir);
                            sweep_rad.remap(map_node);
                            climb.remap(map_node);
                        }
                    }
                }
                match section {
                    RawCableSection::Round { radius } => radius.remap(map_node),
                    RawCableSection::Ribbon { width, thickness, initial_row, end_row, .. } => {
                        width.remap(map_node);
                        thickness.remap(map_node);
                        m3(initial_row);
                        if let Some(er) = end_row {
                            m3(er);
                        }
                    }
                }
            }
            Self::Translate { child, offset } => {
                mr(child);
                m3(offset);
            }
            Self::Rotate { child, angle_deg, .. } => {
                mr(child);
                angle_deg.remap(map_node);
            }
            Self::Scale { child, factor } => {
                mr(child);
                factor.remap(map_node);
            }
            Self::Mirror { child, .. } | Self::Symmetric { child, .. } => mr(child),
            Self::TransformXf { child, xf } => {
                mr(child);
                xf.remap(map_node);
            }
            Self::TransformMat4 { child, matrix } => {
                mr(child);
                for row in matrix {
                    for s in row {
                        s.remap(map_node);
                    }
                }
            }
            Self::RepeatLinear { child, count, step } => {
                mr(child);
                count.remap(map_node);
                m3(step);
            }
            Self::RepeatPolar { child, count } => {
                mr(child);
                count.remap(map_node);
            }
            Self::Union(children) | Self::Intersect { children, .. } => {
                for c in children {
                    mr(c);
                }
            }
            Self::Subtract { base, tools } => {
                mr(base);
                for t in tools {
                    mr(t);
                }
            }
            Self::SmoothUnion { a, b, radius } | Self::SmoothIntersect { a, b, radius } | Self::SmoothSubtract { a, b, radius } => {
                mr(a);
                mr(b);
                radius.remap(map_node);
            }
            Self::Offset { child, radius } => {
                mr(child);
                radius.remap(map_node);
            }
            Self::FieldShift { child, delta } => {
                mr(child);
                delta.remap(map_node);
            }
            Self::Opening { child, radius, cell } => {
                mr(child);
                radius.remap(map_node);
                if let Some(c) = cell {
                    c.remap(map_node);
                }
            }
            Self::Shell { child, thickness } => {
                mr(child);
                thickness.remap(map_node);
            }
            Self::Fillet { a, b, radius, angle_deg, cap, .. } => {
                mr(a);
                mr(b);
                radius.remap(map_node);
                angle_deg.remap(map_node);
                if let Some(c) = cap {
                    mr(c);
                }
            }
            Self::Chamfer { a, b, radius, cap, .. } => {
                mr(a);
                mr(b);
                radius.remap(map_node);
                if let Some(c) = cap {
                    mr(c);
                }
            }
            Self::Neg(child) | Self::Tag { child, .. } => mr(child),
            Self::Opaque { node_id, .. } => *node_id = map_node(*node_id),
        }
    }
}

/// Per-document opt-in construction recorder.
#[derive(Clone, Default)]
pub(crate) struct Recorder {
    pub(crate) nodes: Vec<RawNode>,
    /// Original graph `NodeId` for each `RecipeId`, when the node has a direct graph representation.
    pub(crate) graph_nodes: Vec<Option<NodeId>>,
    pub(crate) by_node: FxMap<NodeId, RecipeId>,
    pub(crate) suppress_depth: u32,
}

impl Recorder {
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.by_node.is_empty()
    }

    #[inline]
    pub(crate) fn active(&self) -> bool {
        self.suppress_depth == 0
    }

    #[inline]
    pub(crate) fn graph_node(&self, id: RecipeId) -> Option<NodeId> {
        self.graph_nodes[id.0 as usize]
    }

    #[inline]
    pub(crate) fn push(&mut self, node: RawNode, graph_node: Option<NodeId>) -> RecipeId {
        let id = RecipeId(self.nodes.len() as u32);
        self.nodes.push(node);
        self.graph_nodes.push(graph_node);
        id
    }

    #[inline]
    pub(crate) fn bind(&mut self, graph_node: NodeId, raw: RawNode) -> RecipeId {
        let id = self.push(raw, Some(graph_node));
        self.by_node.insert(graph_node, id);
        id
    }

    /// Look up the recorded recipe for `graph_node`, or synthesize an explicit `Opaque` node.
    pub(crate) fn recipe_or_opaque(&mut self, graph_node: NodeId, reason: &'static str) -> RecipeId {
        if let Some(&id) = self.by_node.get(&graph_node) { id } else { self.push(RawNode::Opaque { node_id: graph_node, reason }, Some(graph_node)) }
    }

    /// Collect all scalar / opaque `NodeId`s referenced by recorded recipes for `par_import`.
    pub(crate) fn collect_roots(&self, roots: &mut Vec<NodeId>) {
        for n in &self.nodes {
            n.push_scalar_roots(roots);
        }
    }

    /// Merge another `Recorder` from a parallel-imported child `Doc` into `self`.
    pub(crate) fn merge_from(&mut self, child: Recorder, map_node: &impl Fn(NodeId) -> NodeId, is_mapped: &impl Fn(NodeId) -> bool) {
        let offset = self.nodes.len() as u32;
        self.nodes.reserve(child.nodes.len());
        self.graph_nodes.reserve(child.graph_nodes.len());
        for (mut n, gn) in child.nodes.into_iter().zip(child.graph_nodes) {
            n.remap(offset, map_node);
            self.nodes.push(n);
            self.graph_nodes.push(gn.filter(|&id| is_mapped(id)).map(map_node));
        }
        self.by_node.reserve(child.by_node.len());
        for (old_graph_id, old_recipe) in child.by_node {
            if is_mapped(old_graph_id) {
                let new_graph_id = map_node(old_graph_id);
                self.by_node.entry(new_graph_id).or_insert(RecipeId(old_recipe.0 + offset));
            }
        }
    }
}

/// Whether `name` (in `Scope::STD`) is a canonical leaf/structural op whose internal
/// SDF math body should be suppressed while recording.
#[inline]
pub(crate) fn is_canonical_std_op(name: &str) -> bool {
    matches!(
        name,
        "box"
            | "rounded-box"
            | "box-bounds"
            | "sphere"
            | "cylinder-x"
            | "cylinder-y"
            | "cylinder-z"
            | "cone-z"
            | "torus-z"
            | "capsule-z"
            | "half-space"
            | "slab-x"
            | "slab-y"
            | "slab-z"
            | "circle-2d"
            | "rect-2d"
            | "rounded-rect-2d"
            | "ring-2d"
            | "hexagon-2d"
            | "slot-2d"
            | "opening-2d"
            | "extrude-x"
            | "extrude-y"
            | "extrude-z"
            | "extrude-z-round"
            | "extrude-z-chamfer"
            | "extrude-z-chamfer-ends"
            | "loft-z"
            | "sweep"
            | "tube"
            | "pipe"
            | "routed-wire"
            | "folded-sweep"
            | "ribbon-sweep"
            | "move"
            | "rotate-x"
            | "rotate-y"
            | "rotate-z"
            | "scale"
            | "mirror-x"
            | "mirror-y"
            | "mirror-z"
            | "symmetric-x"
            | "symmetric-y"
            | "symmetric-z"
            | "repeat-linear"
            | "repeat-polar"
            | "subtract"
            | "smooth-union"
            | "smooth-subtract"
            | "smooth-intersect"
            | "fillet-union"
            | "fillet-intersect"
            | "chamfer-union"
            | "chamfer-intersect"
            | "shell"
            | "opening"
    )
}

fn scalar_arg(g: &Graph, args: &[Value], idx: usize) -> Option<ScalarRef> {
    match args.get(idx)? {
        Value::Field(id, _) => ScalarRef::from_non_spatial(g, *id),
        _ => None,
    }
}

fn field_arg(args: &[Value], idx: usize) -> Option<NodeId> {
    match args.get(idx)? {
        Value::Field(id, _) => Some(*id),
        _ => None,
    }
}

fn vec3_scalar(g: &Graph, v: &Value) -> Option<[ScalarRef; 3]> {
    let Value::Vec(items) = v else { return None };
    if items.len() != 3 {
        return None;
    }
    Some([scalar_arg(g, items, 0)?, scalar_arg(g, items, 1)?, scalar_arg(g, items, 2)?])
}

fn polyline_scalars(g: &Graph, v: &Value) -> Option<Vec<[ScalarRef; 3]>> {
    let Value::Vec(pts) = v else { return None };
    let mut out = Vec::with_capacity(pts.len());
    for pt in pts.iter() {
        out.push(vec3_scalar(g, pt)?);
    }
    Some(out)
}

fn cable_pieces_from_path(g: &Graph, path: &Value) -> Option<(Vec<RawCablePiece>, Option<[ScalarRef; 3]>)> {
    let Value::Vec(path_items) = path else { return None };
    let Value::Vec(pieces_val) = path_items.first()? else { return None };
    let initial_row = path_items.get(1).and_then(|v| vec3_scalar(g, v));
    let mut pieces = Vec::with_capacity(pieces_val.len());
    for p in pieces_val.iter() {
        let Value::Vec(fields) = p else { return None };
        let kind_id = field_arg(fields, 0)?;
        let kind = g.as_const(kind_id)? as i64;
        match kind {
            0 => {
                // Line: [0, length, start, end]
                let start = vec3_scalar(g, fields.get(2)?)?;
                let end = vec3_scalar(g, fields.get(3)?)?;
                pieces.push(RawCablePiece::Line { start, end });
            }
            1 => {
                // Arc: [1, length, center, axis, radius, start_dir, sweep_rad, rho]
                let center = vec3_scalar(g, fields.get(2)?)?;
                let axis = vec3_scalar(g, fields.get(3)?)?;
                let radius = scalar_arg(g, fields, 4)?;
                let start_dir = vec3_scalar(g, fields.get(5)?)?;
                let sweep_rad = scalar_arg(g, fields, 6)?;
                pieces.push(RawCablePiece::Arc { center, axis, radius, start_dir, sweep_rad });
            }
            2 => {
                // Helix: [2, length, center, axis, radius, start_dir, sweep_rad, climb]
                let center = vec3_scalar(g, fields.get(2)?)?;
                let axis = vec3_scalar(g, fields.get(3)?)?;
                let radius = scalar_arg(g, fields, 4)?;
                let start_dir = vec3_scalar(g, fields.get(5)?)?;
                let sweep_rad = scalar_arg(g, fields, 6)?;
                let climb = scalar_arg(g, fields, 7)?;
                pieces.push(RawCablePiece::Helix { center, axis, radius, start_dir, sweep_rad, climb });
            }
            _ => return None,
        }
    }
    Some((pieces, initial_row))
}

/// Extract linear coefficients `a_x * x + a_y * y + a_z * z + c` for a warp coordinate expression.
/// Returns `None` if the expression is nonlinear in `(x, y, z)`.
fn extract_linear_coord(g: &Graph, id: NodeId) -> Option<[f64; 4]> {
    if let Some(c) = g.as_const(id) {
        return Some([0.0, 0.0, 0.0, c]);
    }
    match g.nodes[id as usize] {
        Node::Var(Var::X) => Some([1.0, 0.0, 0.0, 0.0]),
        Node::Var(Var::Y) => Some([0.0, 1.0, 0.0, 0.0]),
        Node::Var(Var::Z) => Some([0.0, 0.0, 1.0, 0.0]),
        Node::Un(UnOp::Neg, a) => {
            let l = extract_linear_coord(g, a)?;
            Some([-l[0], -l[1], -l[2], -l[3]])
        }
        Node::Bin(BinOp::Add, a, b) => {
            let la = extract_linear_coord(g, a)?;
            let lb = extract_linear_coord(g, b)?;
            Some([la[0] + lb[0], la[1] + lb[1], la[2] + lb[2], la[3] + lb[3]])
        }
        Node::Bin(BinOp::Sub, a, b) => {
            let la = extract_linear_coord(g, a)?;
            let lb = extract_linear_coord(g, b)?;
            Some([la[0] - lb[0], la[1] - lb[1], la[2] - lb[2], la[3] - lb[3]])
        }
        Node::Bin(BinOp::Mul, a, b) => {
            if let Some(k) = g.as_const(a) {
                let lb = extract_linear_coord(g, b)?;
                Some([k * lb[0], k * lb[1], k * lb[2], k * lb[3]])
            } else if let Some(k) = g.as_const(b) {
                let la = extract_linear_coord(g, a)?;
                Some([k * la[0], k * la[1], k * la[2], k * la[3]])
            } else {
                None
            }
        }
        Node::Bin(BinOp::Div, a, b) => {
            let k = g.as_const(b)?;
            if k == 0.0 || !k.is_finite() {
                return None;
            }
            let la = extract_linear_coord(g, a)?;
            Some([la[0] / k, la[1] / k, la[2] / k, la[3] / k])
        }
        Node::Real(a) | Node::Tag(_, a) => extract_linear_coord(g, a),
        _ => None,
    }
}

/// Invert a 3x3 matrix `a` and compute the forward 4x4 affine transform for inverse warp `p' = A p + b`.
fn invert_warp_affine(rows: [[f64; 4]; 3]) -> Option<[[f64; 4]; 4]> {
    let a = [[rows[0][0], rows[0][1], rows[0][2]], [rows[1][0], rows[1][1], rows[1][2]], [rows[2][0], rows[2][1], rows[2][2]]];
    let b = [rows[0][3], rows[1][3], rows[2][3]];
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    if !det.is_finite() || det.abs() <= 1e-12 {
        return None;
    }
    let inv_det = 1.0 / det;
    let inv = [
        [(a[1][1] * a[2][2] - a[1][2] * a[2][1]) * inv_det, (a[0][2] * a[2][1] - a[0][1] * a[2][2]) * inv_det, (a[0][1] * a[1][2] - a[0][2] * a[1][1]) * inv_det],
        [(a[1][2] * a[2][0] - a[1][0] * a[2][2]) * inv_det, (a[0][0] * a[2][2] - a[0][2] * a[2][0]) * inv_det, (a[0][2] * a[1][0] - a[0][0] * a[1][2]) * inv_det],
        [(a[1][0] * a[2][1] - a[1][1] * a[2][0]) * inv_det, (a[0][1] * a[2][0] - a[0][0] * a[2][1]) * inv_det, (a[0][0] * a[1][1] - a[0][1] * a[1][0]) * inv_det],
    ];
    let t = [
        -(inv[0][0] * b[0] + inv[0][1] * b[1] + inv[0][2] * b[2]),
        -(inv[1][0] * b[0] + inv[1][1] * b[1] + inv[1][2] * b[2]),
        -(inv[2][0] * b[0] + inv[2][1] * b[1] + inv[2][2] * b[2]),
    ];
    let clean = |v: f64| if v == 0.0 { 0.0 } else { v };
    Some([
        [clean(inv[0][0]), clean(inv[0][1]), clean(inv[0][2]), clean(t[0])],
        [clean(inv[1][0]), clean(inv[1][1]), clean(inv[1][2]), clean(t[1])],
        [clean(inv[2][0]), clean(inv[2][1]), clean(inv[2][2]), clean(t[2])],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// Recognize per-axis warp `(warp f c0 c1 c2)` where each `c_i` is either `var_i`, `(- var_i d_i)`,
/// `(abs var_i)`, or `(- (abs var_i) d_i)` (with at least one `abs` axis).
fn extract_symmetric_offset_warp(g: &Graph, coords: [NodeId; 3]) -> Option<(Vec<Axis>, [ScalarRef; 3])> {
    let vars = [Var::X, Var::Y, Var::Z];
    let ax_list = [Axis::X, Axis::Y, Axis::Z];
    let mut sym_axes = Vec::new();
    let mut offset = [ScalarRef::Const(0.0); 3];
    for i in 0..3 {
        let mut id = coords[i];
        while let Node::Real(a) | Node::Tag(_, a) = g.nodes[id as usize] {
            id = a;
        }
        let (base, d) = match g.nodes[id as usize] {
            Node::Bin(BinOp::Sub, a, b) => (a, ScalarRef::from_non_spatial(g, b)?),
            Node::Bin(BinOp::Add, a, b) if !g.depends_on_spatial(b) => {
                if let Some(v) = g.as_const(b) {
                    (a, ScalarRef::Const(-v))
                } else {
                    return None;
                }
            }
            _ => (id, ScalarRef::Const(0.0)),
        };
        let mut base = base;
        while let Node::Real(a) | Node::Tag(_, a) = g.nodes[base as usize] {
            base = a;
        }
        match g.nodes[base as usize] {
            Node::Var(v) if v == vars[i] => offset[i] = d,
            Node::Un(UnOp::Abs, inner) if matches!(g.nodes[inner as usize], Node::Var(v) if v == vars[i]) => {
                sym_axes.push(ax_list[i]);
                offset[i] = d;
            }
            _ => return None,
        }
    }
    (!sym_axes.is_empty()).then_some((sym_axes, offset))
}

impl Doc {
    #[inline]
    pub(crate) fn construction_active(&self) -> bool {
        self.construction.as_ref().is_some_and(|r| r.active())
    }

    #[inline]
    pub(crate) fn construction_suppress_push(&mut self) {
        if let Some(r) = &mut self.construction {
            r.suppress_depth += 1;
        }
    }

    #[inline]
    pub(crate) fn construction_suppress_pop(&mut self) {
        if let Some(r) = &mut self.construction {
            r.suppress_depth = r.suppress_depth.saturating_sub(1);
        }
    }

    /// Record a canonical `Scope::STD` call after its body returns.
    pub(crate) fn record_std_call(&mut self, name: &str, args: &[Value], out: &Value) {
        if !self.construction_active() {
            return;
        }
        // `ribbon-sweep` returns `(vec twist shape-field)`; all other canonical ops return `Value::Field`.
        let out_id = if name == "ribbon-sweep" {
            match out {
                Value::Vec(vs) => match vs.get(1) {
                    Some(Value::Field(id, _)) => *id,
                    _ => return,
                },
                _ => return,
            }
        } else {
            match out {
                Value::Field(id, _) => *id,
                _ => return,
            }
        };

        // Check signed-distance exactness for `shell` before borrowing `&self.g` immutably.
        let shell_exact = if name == "shell"
            && let Some(in_id) = field_arg(args, 0)
        {
            let f_ex = ink_core::distance::exact(&mut self.g, in_id);
            let reach = ink_core::distance::reach(&self.g, f_ex);
            [1.0, -1.0].into_iter().all(|d| reach.grows((d, d), f64::INFINITY) == ink_core::distance::Grows::Exact)
        } else {
            false
        };

        let g = &self.g;
        let rec = self.construction.as_mut().unwrap();
        let zero = ScalarRef::Const(0.0);
        let mut identity_passthrough = false;

        let raw: Option<RawNode> = (|| -> Option<RawNode> {
            match name {
                // --- 3D primitives ---
                "box" => Some(RawNode::Box { size: [scalar_arg(g, args, 0)?, scalar_arg(g, args, 1)?, scalar_arg(g, args, 2)?], center: [zero, zero, zero] }),
                "box-bounds" => Some(RawNode::BoxBounds {
                    x: [scalar_arg(g, args, 0)?, scalar_arg(g, args, 1)?],
                    y: [scalar_arg(g, args, 2)?, scalar_arg(g, args, 3)?],
                    z: [scalar_arg(g, args, 4)?, scalar_arg(g, args, 5)?],
                }),
                "rounded-box" => Some(RawNode::RoundedBox { size: [scalar_arg(g, args, 0)?, scalar_arg(g, args, 1)?, scalar_arg(g, args, 2)?], radius: scalar_arg(g, args, 3)? }),
                "sphere" => Some(RawNode::Sphere { radius: scalar_arg(g, args, 0)? }),
                "cylinder-x" => Some(RawNode::Cylinder { axis: Axis::X, radius: scalar_arg(g, args, 0)?, height: scalar_arg(g, args, 1)? }),
                "cylinder-y" => Some(RawNode::Cylinder { axis: Axis::Y, radius: scalar_arg(g, args, 0)?, height: scalar_arg(g, args, 1)? }),
                "cylinder-z" => Some(RawNode::Cylinder { axis: Axis::Z, radius: scalar_arg(g, args, 0)?, height: scalar_arg(g, args, 1)? }),
                "cone-z" => {
                    Some(RawNode::Cone { axis: Axis::Z, r0: scalar_arg(g, args, 0)?, r1: scalar_arg(g, args, 1)?, z0: scalar_arg(g, args, 2)?, z1: scalar_arg(g, args, 3)? })
                }
                "torus-z" => Some(RawNode::Torus { axis: Axis::Z, major_radius: scalar_arg(g, args, 0)?, minor_radius: scalar_arg(g, args, 1)? }),
                "capsule-z" => Some(RawNode::Capsule { axis: Axis::Z, height: scalar_arg(g, args, 0)?, radius: scalar_arg(g, args, 1)? }),
                "half-space" => Some(RawNode::HalfSpace { normal: [scalar_arg(g, args, 0)?, scalar_arg(g, args, 1)?, scalar_arg(g, args, 2)?], offset: scalar_arg(g, args, 3)? }),
                "slab-x" => Some(RawNode::Slab { axis: Axis::X, lo: scalar_arg(g, args, 0)?, hi: scalar_arg(g, args, 1)? }),
                "slab-y" => Some(RawNode::Slab { axis: Axis::Y, lo: scalar_arg(g, args, 0)?, hi: scalar_arg(g, args, 1)? }),
                "slab-z" => Some(RawNode::Slab { axis: Axis::Z, lo: scalar_arg(g, args, 0)?, hi: scalar_arg(g, args, 1)? }),

                // --- 2D primitives ---
                "circle-2d" => Some(RawNode::Circle2d { radius: scalar_arg(g, args, 0)? }),
                "rect-2d" => Some(RawNode::Rect2d { width: scalar_arg(g, args, 0)?, height: scalar_arg(g, args, 1)? }),
                "rounded-rect-2d" => Some(RawNode::RoundedRect2d { width: scalar_arg(g, args, 0)?, height: scalar_arg(g, args, 1)?, radius: scalar_arg(g, args, 2)? }),
                "ring-2d" => Some(RawNode::Ring2d { inner_radius: scalar_arg(g, args, 0)?, outer_radius: scalar_arg(g, args, 1)? }),
                "hexagon-2d" => Some(RawNode::Hexagon2d { across_flats: scalar_arg(g, args, 0)? }),
                "slot-2d" => Some(RawNode::Slot2d { width: scalar_arg(g, args, 0)?, length: scalar_arg(g, args, 1)? }),

                // --- Extrusions, lofts, sweeps, cables ---
                "extrude-x" | "extrude-y" | "extrude-z" => {
                    let axis = match name {
                        "extrude-x" => Axis::X,
                        "extrude-y" => Axis::Y,
                        _ => Axis::Z,
                    };
                    let start = scalar_arg(g, args, 1)?;
                    let end = scalar_arg(g, args, 2)?;
                    let profile = rec.recipe_or_opaque(field_arg(args, 0)?, "custom 2D profile");
                    Some(RawNode::Extrude { profile, axis, start, end, end_treatment: None })
                }
                "extrude-z-round" => {
                    let start = scalar_arg(g, args, 1)?;
                    let end = scalar_arg(g, args, 2)?;
                    let r = scalar_arg(g, args, 3)?;
                    let profile = rec.recipe_or_opaque(field_arg(args, 0)?, "custom 2D profile");
                    Some(RawNode::Extrude { profile, axis: Axis::Z, start, end, end_treatment: Some(RawExtrudeEnd::TopRound(r)) })
                }
                "extrude-z-chamfer" => {
                    let start = scalar_arg(g, args, 1)?;
                    let end = scalar_arg(g, args, 2)?;
                    let c = scalar_arg(g, args, 3)?;
                    let profile = rec.recipe_or_opaque(field_arg(args, 0)?, "custom 2D profile");
                    Some(RawNode::Extrude { profile, axis: Axis::Z, start, end, end_treatment: Some(RawExtrudeEnd::TopChamfer(c)) })
                }
                "extrude-z-chamfer-ends" => {
                    let start = scalar_arg(g, args, 1)?;
                    let end = scalar_arg(g, args, 2)?;
                    let c0 = scalar_arg(g, args, 3)?;
                    let c1 = scalar_arg(g, args, 4)?;
                    let profile = rec.recipe_or_opaque(field_arg(args, 0)?, "custom 2D profile");
                    Some(RawNode::Extrude { profile, axis: Axis::Z, start, end, end_treatment: Some(RawExtrudeEnd::ChamferEnds(c0, c1)) })
                }
                "loft-z" => {
                    let z0 = scalar_arg(g, args, 2)?;
                    let z1 = scalar_arg(g, args, 3)?;
                    let profile0 = rec.recipe_or_opaque(field_arg(args, 0)?, "custom 2D profile");
                    let profile1 = rec.recipe_or_opaque(field_arg(args, 1)?, "custom 2D profile");
                    Some(RawNode::Loft { profile0, profile1, z0, z1 })
                }
                "sweep" => {
                    let path = polyline_scalars(g, args.get(1)?)?;
                    let up = vec3_scalar(g, args.get(2)?)?;
                    let profile = rec.recipe_or_opaque(field_arg(args, 0)?, "custom 2D profile");
                    Some(RawNode::Sweep { profile: Some(profile), path, up: Some(up), section_kind: RawSweepKind::Profile })
                }
                "tube" => {
                    let path = polyline_scalars(g, args.first()?)?;
                    let r = scalar_arg(g, args, 1)?;
                    Some(RawNode::Sweep { profile: None, path, up: None, section_kind: RawSweepKind::Tube(r) })
                }
                "pipe" => {
                    let path = polyline_scalars(g, args.first()?)?;
                    let outer_radius = scalar_arg(g, args, 1)?;
                    let wall = scalar_arg(g, args, 2)?;
                    Some(RawNode::Sweep { profile: None, path, up: None, section_kind: RawSweepKind::Pipe { outer_radius, wall } })
                }
                "routed-wire" => {
                    let (pieces, _) = cable_pieces_from_path(g, args.first()?)?;
                    let radius = scalar_arg(g, args, 1)?;
                    Some(RawNode::RoutedCable { pieces, section: RawCableSection::Round { radius } })
                }
                "folded-sweep" => {
                    let (pieces, initial_row) = cable_pieces_from_path(g, args.first()?)?;
                    let width = scalar_arg(g, args, 1)?;
                    let thickness = scalar_arg(g, args, 2)?;
                    let initial_row = initial_row.unwrap_or([ScalarRef::Const(1.0), zero, zero]);
                    Some(RawNode::RoutedCable { pieces, section: RawCableSection::Ribbon { width, thickness, initial_row, end_row: None, folded: true } })
                }
                "ribbon-sweep" => {
                    let (pieces, initial_row) = cable_pieces_from_path(g, args.first()?)?;
                    let end_row = vec3_scalar(g, args.get(1)?);
                    let width = scalar_arg(g, args, 2)?;
                    let thickness = scalar_arg(g, args, 3)?;
                    let initial_row = initial_row.unwrap_or([ScalarRef::Const(1.0), zero, zero]);
                    Some(RawNode::RoutedCable { pieces, section: RawCableSection::Ribbon { width, thickness, initial_row, end_row, folded: false } })
                }

                // --- Transforms ---
                "move" => {
                    let in_id = field_arg(args, 0)?;
                    let offset = [scalar_arg(g, args, 1)?, scalar_arg(g, args, 2)?, scalar_arg(g, args, 3)?];
                    if out_id == in_id && matches!(offset, [ScalarRef::Const(0.0), ScalarRef::Const(0.0), ScalarRef::Const(0.0)]) {
                        identity_passthrough = true;
                        return None;
                    }
                    let child = rec.recipe_or_opaque(in_id, "custom field");
                    Some(RawNode::Translate { child, offset })
                }
                "rotate-x" | "rotate-y" | "rotate-z" => {
                    let axis = match name {
                        "rotate-x" => Axis::X,
                        "rotate-y" => Axis::Y,
                        _ => Axis::Z,
                    };
                    let in_id = field_arg(args, 0)?;
                    let angle_deg = scalar_arg(g, args, 1)?;
                    if out_id == in_id && matches!(angle_deg, ScalarRef::Const(a) if a == 0.0) {
                        identity_passthrough = true;
                        return None;
                    }
                    let child = rec.recipe_or_opaque(in_id, "custom field");
                    Some(RawNode::Rotate { child, axis, angle_deg })
                }
                "scale" => {
                    let in_id = field_arg(args, 0)?;
                    let factor = scalar_arg(g, args, 1)?;
                    if out_id == in_id && matches!(factor, ScalarRef::Const(s) if s == 1.0) {
                        identity_passthrough = true;
                        return None;
                    }
                    let child = rec.recipe_or_opaque(in_id, "custom field");
                    Some(RawNode::Scale { child, factor })
                }
                "mirror-x" | "mirror-y" | "mirror-z" => {
                    let axis = match name {
                        "mirror-x" => Axis::X,
                        "mirror-y" => Axis::Y,
                        _ => Axis::Z,
                    };
                    let child = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    Some(RawNode::Mirror { child, axis })
                }
                "symmetric-x" | "symmetric-y" | "symmetric-z" => {
                    let axis = match name {
                        "symmetric-x" => Axis::X,
                        "symmetric-y" => Axis::Y,
                        _ => Axis::Z,
                    };
                    let child = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    Some(RawNode::Symmetric { child, axis })
                }
                "repeat-linear" => {
                    let count = scalar_arg(g, args, 1)?;
                    let step = [scalar_arg(g, args, 2)?, scalar_arg(g, args, 3)?, scalar_arg(g, args, 4)?];
                    let child = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    Some(RawNode::RepeatLinear { child, count, step })
                }
                "repeat-polar" => {
                    let count = scalar_arg(g, args, 1)?;
                    let child = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    Some(RawNode::RepeatPolar { child, count })
                }

                // --- Booleans & modifiers ---
                "subtract" => {
                    let base = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    let mut tools = Vec::with_capacity(args.len().saturating_sub(1));
                    for v in &args[1..] {
                        if let Value::Field(id, _) = v {
                            tools.push(rec.recipe_or_opaque(*id, "custom field"));
                        }
                    }
                    if tools.is_empty() {
                        return None;
                    }
                    Some(RawNode::Subtract { base, tools })
                }
                "smooth-union" => {
                    let radius = scalar_arg(g, args, 2)?;
                    let a = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    let b = rec.recipe_or_opaque(field_arg(args, 1)?, "custom field");
                    Some(RawNode::SmoothUnion { a, b, radius })
                }
                "smooth-intersect" => {
                    let radius = scalar_arg(g, args, 2)?;
                    let a = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    let b = rec.recipe_or_opaque(field_arg(args, 1)?, "custom field");
                    Some(RawNode::SmoothIntersect { a, b, radius })
                }
                "smooth-subtract" => {
                    let radius = scalar_arg(g, args, 2)?;
                    let a = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    let b = rec.recipe_or_opaque(field_arg(args, 1)?, "custom field");
                    Some(RawNode::SmoothSubtract { a, b, radius })
                }
                "fillet-union" | "fillet-intersect" => {
                    let boolean = if name == "fillet-union" { BlendBoolean::Union } else { BlendBoolean::Intersect };
                    let radius = scalar_arg(g, args, 2)?;
                    let angle_deg = scalar_arg(g, args, 3)?;
                    let cap = if name == "fillet-union" && args.len() > 4 { Some(rec.recipe_or_opaque(field_arg(args, 4)?, "custom cap field")) } else { None };
                    let a = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    let b = rec.recipe_or_opaque(field_arg(args, 1)?, "custom field");
                    Some(RawNode::Fillet { boolean, a, b, radius, angle_deg, cap })
                }
                "chamfer-union" | "chamfer-intersect" => {
                    let boolean = if name == "chamfer-union" { BlendBoolean::Union } else { BlendBoolean::Intersect };
                    let radius = scalar_arg(g, args, 2)?;
                    let cap = if name == "chamfer-union" && args.len() > 3 { Some(rec.recipe_or_opaque(field_arg(args, 3)?, "custom cap field")) } else { None };
                    let a = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    let b = rec.recipe_or_opaque(field_arg(args, 1)?, "custom field");
                    Some(RawNode::Chamfer { boolean, a, b, radius, cap })
                }
                "shell" => {
                    if !shell_exact {
                        return Some(RawNode::Opaque { node_id: out_id, reason: "inexact shell" });
                    }
                    let thickness = scalar_arg(g, args, 1)?;
                    let child = rec.recipe_or_opaque(field_arg(args, 0)?, "custom field");
                    Some(RawNode::Shell { child, thickness })
                }
                "opening" | "opening-2d" => {
                    let in_id = field_arg(args, 0)?;
                    let radius = scalar_arg(g, args, 1)?;
                    let cell = if args.len() > 2 { Some(scalar_arg(g, args, 2)?) } else { None };
                    if out_id == in_id && matches!(radius, ScalarRef::Const(r) if r <= 0.0) {
                        identity_passthrough = true;
                        return None;
                    }
                    let child = rec.recipe_or_opaque(in_id, "custom field");
                    Some(RawNode::Opening { child, radius, cell })
                }
                _ => None,
            }
        })();

        if let Some(node) = raw {
            rec.bind(out_id, node);
        } else if !identity_passthrough && !rec.by_node.contains_key(&out_id) {
            rec.bind(out_id, RawNode::Opaque { node_id: out_id, reason: "space-varying or non-recordable std op" });
        }
    }

    pub(crate) fn record_builtin_neg(&mut self, arg: NodeId, out: NodeId) {
        if !self.construction_active() || !self.g.depends_on_spatial(out) {
            return;
        }
        let rec = self.construction.as_mut().unwrap();
        if let Some(&child) = rec.by_node.get(&arg) {
            rec.bind(out, RawNode::Neg(child));
        }
    }

    pub(crate) fn record_builtin_sub(&mut self, lhs: NodeId, rhs: NodeId, out: NodeId) {
        if !self.construction_active() || out == lhs || !self.g.depends_on_spatial(out) {
            return;
        }
        // Only lift `(- shape d)` to `FieldShift { delta: -d }` when `shape` is already a recorded
        // shape and `d` is non-spatial; raw custom math like `(- (len3 x y z) r)` stays opaque.
        if !self.g.depends_on_spatial(rhs) && self.g.depends_on_spatial(lhs) && self.construction.as_ref().unwrap().by_node.contains_key(&lhs) {
            let neg_d = match self.g.as_const(rhs) {
                Some(v) => ScalarRef::Const(-v),
                None => ScalarRef::Node(self.g.neg(rhs)),
            };
            let rec = self.construction.as_mut().unwrap();
            if let Some(&child) = rec.by_node.get(&lhs) {
                rec.bind(out, RawNode::FieldShift { child, delta: neg_d });
            }
        }
    }

    pub(crate) fn record_builtin_add(&mut self, a: NodeId, b: NodeId, out: NodeId) {
        if !self.construction_active() || !self.g.depends_on_spatial(out) {
            return;
        }
        let (shape, scalar) = if self.g.depends_on_spatial(a) && !self.g.depends_on_spatial(b) {
            (a, b)
        } else if self.g.depends_on_spatial(b) && !self.g.depends_on_spatial(a) {
            (b, a)
        } else {
            return;
        };
        if out == shape || !self.construction.as_ref().unwrap().by_node.contains_key(&shape) {
            return;
        }
        let Some(delta) = ScalarRef::from_non_spatial(&self.g, scalar) else {
            return;
        };
        let rec = self.construction.as_mut().unwrap();
        if let Some(&child) = rec.by_node.get(&shape) {
            rec.bind(out, RawNode::FieldShift { child, delta });
        }
    }

    pub(crate) fn record_builtin_min_max(&mut self, op: BinOp, operands: &[NodeId], out: NodeId) {
        if !self.construction_active() || operands.len() < 2 || !self.g.depends_on_spatial(out) {
            return;
        }
        let rec = self.construction.as_mut().unwrap();
        // Only lift `min`/`max`/`emax` into structured CSG if at least one operand is already a
        // recorded shape, so pure custom SDF math collapses into one clean `OpaqueField`.
        if !operands.iter().any(|id| rec.by_node.contains_key(id)) {
            return;
        }
        match op {
            BinOp::Min => {
                let children: Vec<RecipeId> = operands.iter().map(|&id| rec.recipe_or_opaque(id, "custom field")).collect();
                rec.bind(out, RawNode::Union(children));
            }
            BinOp::Emax => {
                let children: Vec<RecipeId> = operands.iter().map(|&id| rec.recipe_or_opaque(id, "custom field")).collect();
                rec.bind(out, RawNode::Intersect { children, euclidean: true });
            }
            BinOp::Max => {
                let mut positives = Vec::new();
                let mut tools = Vec::new();
                for &id in operands {
                    let r = rec.recipe_or_opaque(id, "custom field");
                    if let RawNode::Neg(inner) = rec.nodes[r.0 as usize] {
                        tools.push(inner);
                    } else {
                        positives.push(r);
                    }
                }
                let node = if !positives.is_empty() && !tools.is_empty() {
                    let base = if positives.len() == 1 { positives[0] } else { rec.push(RawNode::Intersect { children: positives, euclidean: false }, None) };
                    RawNode::Subtract { base, tools }
                } else if positives.is_empty() {
                    let all: Vec<RecipeId> = operands.iter().map(|&id| rec.recipe_or_opaque(id, "custom field")).collect();
                    RawNode::Intersect { children: all, euclidean: false }
                } else {
                    RawNode::Intersect { children: positives, euclidean: false }
                };
                rec.bind(out, node);
            }
            _ => {}
        }
    }

    pub(crate) fn record_offset_shape(&mut self, shape_orig: NodeId, shape_exact: NodeId, dist: NodeId, out: NodeId, exact: bool) {
        if !self.construction_active() {
            return;
        }
        let Some(radius) = ScalarRef::from_non_spatial(&self.g, dist) else {
            let rec = self.construction.as_mut().unwrap();
            rec.bind(out, RawNode::Opaque { node_id: out, reason: "space-varying offset distance" });
            return;
        };
        if exact {
            let rec = self.construction.as_mut().unwrap();
            let child = rec.recipe_or_opaque(shape_orig, "custom field");
            rec.bind(out, RawNode::Offset { child, radius });
        } else if shape_exact == shape_orig {
            // `distance::exact` made no rewrite, so `out` is literally `shape_orig - dist`.
            let neg_d = match self.g.as_const(dist) {
                Some(v) => ScalarRef::Const(-v),
                None => ScalarRef::Node(self.g.neg(dist)),
            };
            let rec = self.construction.as_mut().unwrap();
            let child = rec.recipe_or_opaque(shape_orig, "custom field");
            rec.bind(out, RawNode::FieldShift { child, delta: neg_d });
        } else {
            let rec = self.construction.as_mut().unwrap();
            rec.bind(out, RawNode::Opaque { node_id: out, reason: "inexact offset-shape" });
        }
    }

    pub(crate) fn record_polygon(&mut self, pts: &[[f64; 4]], draft: Option<(Vec<f64>, f64, f64)>, out: NodeId) {
        if !self.construction_active() {
            return;
        }
        let rec = self.construction.as_mut().unwrap();
        rec.bind(out, RawNode::Polygon { vertices: pts.to_vec(), draft });
    }

    pub(crate) fn record_revolve(&mut self, profile: NodeId, out: NodeId) {
        if !self.construction_active() {
            return;
        }
        let rec = self.construction.as_mut().unwrap();
        let profile = rec.recipe_or_opaque(profile, "custom 2D profile");
        rec.bind(out, RawNode::Revolve { profile, axis: Axis::Z });
    }

    pub(crate) fn record_tag(&mut self, name: &str, opaque: bool, inner: NodeId, out: NodeId) {
        if !self.construction_active() || !self.g.depends_on_spatial(out) {
            return;
        }
        let rec = self.construction.as_mut().unwrap();
        let child = rec.recipe_or_opaque(inner, "custom field");
        rec.bind(out, RawNode::Tag { name: name.to_string(), opaque, child });
    }

    pub(crate) fn record_transparent(&mut self, inner: NodeId, out: NodeId) {
        if inner == out || !self.construction_active() {
            return;
        }
        let rec = self.construction.as_mut().unwrap();
        if let Some(&r) = rec.by_node.get(&inner) {
            rec.by_node.insert(out, r);
        }
    }

    pub(crate) fn record_placed_xf(&mut self, local: NodeId, xf: &Xf, world: NodeId) {
        if world == local || !self.construction_active() {
            return;
        }
        let raw_xf = RawXf::from_xf(&self.g, xf);
        let rec = self.construction.as_mut().unwrap();
        if let Some(raw_xf) = raw_xf {
            let child = rec.recipe_or_opaque(local, "custom field");
            rec.bind(world, RawNode::TransformXf { child, xf: raw_xf });
        } else {
            rec.bind(world, RawNode::Opaque { node_id: world, reason: "space-varying transform" });
        }
    }

    pub(crate) fn record_warp(&mut self, inner: NodeId, map: &[(Var, NodeId)], out: NodeId) {
        if inner == out || !self.construction_active() || !self.g.depends_on_spatial(out) {
            return;
        }
        let fx = map.iter().find(|(v, _)| *v == Var::X).map(|(_, id)| *id);
        let fy = map.iter().find(|(v, _)| *v == Var::Y).map(|(_, id)| *id);
        let fz = map.iter().find(|(v, _)| *v == Var::Z).map(|(_, id)| *id);
        let affine = if map.len() == 3
            && let (Some(fx), Some(fy), Some(fz)) = (fx, fy, fz)
            && let (Some(rx), Some(ry), Some(rz)) = (extract_linear_coord(&self.g, fx), extract_linear_coord(&self.g, fy), extract_linear_coord(&self.g, fz))
        {
            invert_warp_affine([rx, ry, rz])
        } else {
            None
        };
        let rec = self.construction.as_mut().unwrap();
        if let Some(m) = affine {
            let child = rec.recipe_or_opaque(inner, "custom field");
            let matrix = m.map(|row| row.map(ScalarRef::Const));
            rec.bind(out, RawNode::TransformMat4 { child, matrix });
            return;
        }
        // Recognize symmetric-offset warps: e.g. `(warp f (- (abs x) 13.5) y z)` -> `Symmetric(Translate(f, [13.5, 0, 0]), X)`.
        if map.len() == 3
            && let (Some(fx), Some(fy), Some(fz)) = (fx, fy, fz)
            && let Some((axes, offset)) = extract_symmetric_offset_warp(&self.g, [fx, fy, fz])
        {
            let mut cur = rec.recipe_or_opaque(inner, "custom field");
            if offset.iter().any(|s| !matches!(s, ScalarRef::Const(v) if *v == 0.0)) {
                cur = rec.push(RawNode::Translate { child: cur, offset }, None);
            }
            for (i, axis) in axes.iter().copied().enumerate() {
                let gn = (i + 1 == axes.len()).then_some(out);
                cur = rec.push(RawNode::Symmetric { child: cur, axis }, gn);
            }
            rec.by_node.insert(out, cur);
            return;
        }
        rec.bind(out, RawNode::Opaque { node_id: out, reason: "nonlinear warp" });
    }

    pub(crate) fn record_opaque(&mut self, out: NodeId, reason: &'static str) {
        if !self.construction_active() {
            return;
        }
        let rec = self.construction.as_mut().unwrap();
        rec.bind(out, RawNode::Opaque { node_id: out, reason });
    }

    pub(crate) fn record_union_nodes(&mut self, shapes: &[NodeId], out: NodeId) {
        if shapes.len() < 2 || !self.construction_active() {
            return;
        }
        let rec = self.construction.as_mut().unwrap();
        let children: Vec<RecipeId> = shapes.iter().map(|&id| rec.recipe_or_opaque(id, "custom field")).collect();
        rec.bind(out, RawNode::Union(children));
    }
}
