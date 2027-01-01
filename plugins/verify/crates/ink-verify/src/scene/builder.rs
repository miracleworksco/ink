//! Programmatic exact-SDF test scenes and multi-hundred-part benchmarks.

use super::{AssemblyScene, LocalShape, PlacedPart};
use crate::fields::Fields;
use crate::rigid::RigidTransform;
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, Graph, NodeId, UnOp, Var};
use ink_core::tape::{Names, Tape};
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// Programmatic builder for exact-SDF test scenes and multi-hundred-part benchmarks.
pub struct SceneBuilder {
    source: String,
    pub graph: Graph,
    shapes: Vec<LocalShape>,
    nodes: Vec<NodeId>,
    parts: Vec<PlacedPart>,
}

impl SceneBuilder {
    pub fn new(source: impl Into<String>) -> Self {
        Self { source: source.into(), graph: Graph::new(), shapes: Vec::new(), nodes: Vec::new(), parts: Vec::new() }
    }

    /// Exact sphere SDF centered at origin with radius `r`.
    pub fn sphere(&mut self, r: f64) -> (NodeId, Aabb) {
        let x = self.graph.var(Var::X);
        let y = self.graph.var(Var::Y);
        let z = self.graph.var(Var::Z);
        let xx = self.graph.bin(BinOp::Mul, x, x);
        let yy = self.graph.bin(BinOp::Mul, y, y);
        let zz = self.graph.bin(BinOp::Mul, z, z);
        let xy = self.graph.bin(BinOp::Add, xx, yy);
        let r2 = self.graph.bin(BinOp::Add, xy, zz);
        let rad = self.graph.un(UnOp::Sqrt, r2);
        let rc = self.graph.constant(r);
        let node = self.graph.bin(BinOp::Sub, rad, rc);
        (node, Aabb::new([-r, -r, -r], [r, r, r]))
    }

    fn slab(&mut self, var: Var, half: f64) -> NodeId {
        let v = self.graph.var(var);
        let av = self.graph.un(UnOp::Abs, v);
        let h = self.graph.constant(half);
        self.graph.bin(BinOp::Sub, av, h)
    }

    fn radial_z(&mut self) -> NodeId {
        let (x, y) = (self.graph.var(Var::X), self.graph.var(Var::Y));
        let (xx, yy) = (self.graph.bin(BinOp::Mul, x, x), self.graph.bin(BinOp::Mul, y, y));
        let r2 = self.graph.bin(BinOp::Add, xx, yy);
        self.graph.un(UnOp::Sqrt, r2)
    }

    /// Exact axis-aligned box SDF centered at origin with half-extents `[hx, hy, hz]`
    /// (slope-1 Euclidean max of slabs, matching Ink's built-in `box` primitive).
    pub fn box_centered(&mut self, half: V3) -> (NodeId, Aabb) {
        let dx = self.slab(Var::X, half[0]);
        let dy = self.slab(Var::Y, half[1]);
        let dz = self.slab(Var::Z, half[2]);
        let xy = self.graph.bin(BinOp::Emax, dx, dy);
        let node = self.graph.bin(BinOp::Emax, xy, dz);
        (node, Aabb::new([-half[0], -half[1], -half[2]], half))
    }

    /// Exact Z-axis cylinder SDF centered at origin with `radius` and `half_height`
    /// (slope-1 Euclidean max, matching Ink's built-in `cylinder` primitive).
    pub fn cylinder_z(&mut self, radius: f64, half_height: f64) -> (NodeId, Aabb) {
        let r = self.radial_z();
        let rc = self.graph.constant(radius);
        let dr = self.graph.bin(BinOp::Sub, r, rc);
        let dz = self.slab(Var::Z, half_height);
        let node = self.graph.bin(BinOp::Emax, dr, dz);
        (node, Aabb::new([-radius, -radius, -half_height], [radius, radius, half_height]))
    }

    /// Exact hollow cylinder / retaining ring / circlip along Z (`inner_r < outer_r`),
    /// slope-1 Euclidean max.
    pub fn hollow_cylinder_z(&mut self, inner_r: f64, outer_r: f64, half_height: f64) -> (NodeId, Aabb) {
        let r = self.radial_z();
        let r_mid = self.graph.constant(0.5 * (inner_r + outer_r));
        let r_half = self.graph.constant(0.5 * (outer_r - inner_r));
        let r_diff = self.graph.bin(BinOp::Sub, r, r_mid);
        let r_abs = self.graph.un(UnOp::Abs, r_diff);
        let dr = self.graph.bin(BinOp::Sub, r_abs, r_half);
        let dz = self.slab(Var::Z, half_height);
        let node = self.graph.bin(BinOp::Emax, dr, dz);
        (node, Aabb::new([-outer_r, -outer_r, -half_height], [outer_r, outer_r, half_height]))
    }

    /// CSG union `min(a, b)`.
    pub fn union(&mut self, a: NodeId, b: NodeId) -> NodeId {
        self.graph.min(a, b)
    }

    /// CSG subtraction `max(a, -b)`.
    pub fn subtract(&mut self, a: NodeId, b: NodeId) -> NodeId {
        let nb = self.graph.un(UnOp::Neg, b);
        self.graph.max(a, nb)
    }

    /// Register a local shape and return its `shape_id`.
    pub fn add_shape(&mut self, label: impl Into<String>, node: NodeId, local_aabb: Aabb) -> usize {
        let id = self.shapes.len();
        let tape = Arc::new(Tape::new(&self.graph, node));
        let depends_on_t = Names::of(&[&tape], &Ctx::new(0.0, Vec::new())).reads_t;
        self.shapes.push(LocalShape::new(id, label.into(), tape, local_aabb, true, depends_on_t));
        self.nodes.push(node);
        id
    }

    /// Place an instance of `shape_id` at `pose`.
    pub fn add_part(&mut self, name: impl Into<String>, shape_id: usize, pose: RigidTransform) -> usize {
        let id = self.parts.len();
        let world_aabb = pose.apply_aabb(&self.shapes[shape_id].local_aabb);
        let deforms = self.shapes[shape_id].depends_on_t;
        self.parts.push(PlacedPart {
            id,
            name: name.into(),
            shape_id,
            pose,
            world_aabb,
            is_moving: false,
            deforms,
            depends_on_time_solve: false,
            time_xf: None,
            catalog_name: None,
            material: None,
            record_material: None,
            process: None,
            print_plan: Default::default(),
            manufacturer: None,
            is_catalog: false,
            role: Default::default(),
            flexible_cable: false,
            tie: false,
            link_of: None,
            purchase_info: false,
            sheet: None,
            taps: Vec::new(),
            source_file: None,
            record_id: None,
            sourced_hardware: false,
            fit_family: None,
            fastener: None,
            drive: None,
            inferred_drive: None,
            thread_stud: None,
            sheet_mount: None,
            heat_set: None,
            snaps_in: None,
            bearing: None,
            shaft_hold: None,
            loaded: false,
            forces: Some(Vec::new()),
            adhesive: false,
            ranged_pose: false,
            adjustable_angle: false,
            contacts: None,
            receiver_kind: None,
            declared_fastener: false,
            drawn_from: None,
            unsized_fastener: false,
        });
        id
    }

    /// Give part `part` a catalog G 1/4 male stud (see [`crate::fastener::ThreadStud`]).
    pub fn set_thread_stud(&mut self, part: usize, stud: crate::fastener::ThreadStud) {
        self.parts[part].thread_stud = Some(stud);
    }

    pub fn build(self) -> AssemblyScene {
        let mut name_to_index = FxHashMap::default();
        for (i, p) in self.parts.iter().enumerate() {
            name_to_index.insert(p.name.clone(), i);
        }
        AssemblyScene {
            drives: Vec::new(),
            fields: Some(Fields::new(self.graph, self.nodes)),
            joints: Default::default(),
            not_laid: Vec::new(),
            spring_motion: None,
            unread_fasteners: Vec::new(),
            shaped_as_bolts: Vec::new(),
            loose: Vec::new(),
            source: self.source,
            shapes: self.shapes,
            parts: self.parts,
            name_to_index,
            contact_pairs: FxHashMap::default(),
            stated_threads: FxHashMap::default(),
            hanging: Vec::new(),
            holds: Vec::new(),
            ties: Vec::new(),
            wires: Vec::new(),
            ctx: Ctx::new(0.0, Vec::new()),
            t_span: None,
            load_ms: 0.0,
        }
    }
}
