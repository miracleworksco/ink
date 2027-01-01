//! Shape-local SDF interval octree. Each boundary cell can narrow the tape for queries inside it.

use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval_in};
use ink_core::interval::I;
use ink_core::tape::{BOTH, Tape};
use rayon::prelude::*;
use std::sync::Arc;

/// Classification of an octree cell relative to the zero level set `f(p) = 0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CellSign {
    /// Proven strictly outside (`f.lo > 0`).
    Outside = 0,
    /// Proven strictly inside (`f.hi < 0`).
    Inside = 1,
    /// May contain the surface (`f.lo <= 0 && f.hi >= 0`).
    Boundary = 2,
}

/// Result of classifying a single local point against an `SdfOctree`.
#[derive(Clone, Copy)]
pub enum PointClass<'a> {
    /// Proven strictly outside (`f(p) > 0`).
    Outside,
    /// Proven strictly inside (`f(p) < 0` and finite).
    Inside,
    /// May lie near the surface; evaluate the returned tightest narrowed tape.
    Boundary(&'a Arc<Tape>),
}

/// Children occupy a contiguous range in the flat node array.
#[derive(Clone, Debug)]
pub struct OctreeNode {
    pub aabb: Aabb,
    pub sdf_lo: f64,
    pub sdf_hi: f64,
    pub sign: CellSign,
    pub depth: u8,
    /// Index of first child in `nodes` (`u32::MAX` if leaf).
    pub first_child: u32,
    /// Number of children (0..=8; empty outside children are omitted).
    pub child_count: u8,
    /// Tape valid throughout `aabb`. Use [Self::local] for the last narrowing at a leaf.
    tape: Option<Arc<Tape>>,
    leaf: Option<Box<Leaf>>,
}

// Most boundary leaves are never visited. Keep the interval choices that give the
// leaf its exact sub-tape, and build that tape only on its first query.
#[derive(Clone, Debug)]
struct Leaf {
    choices: Box<[u8]>,
    narrowed: std::sync::OnceLock<Arc<Tape>>,
}

impl OctreeNode {
    /// The most specific tape for this node. For a leaf, narrow its stored parent once on demand.
    pub fn local(&self) -> Option<&Arc<Tape>> {
        let parent = self.tape.as_ref()?;
        Some(match &self.leaf {
            Some(leaf) => leaf.narrowed.get_or_init(|| parent.narrowed(&leaf.choices)),
            None => parent,
        })
    }

    #[inline]
    pub fn is_leaf(&self) -> bool {
        self.child_count == 0
    }
}

/// Compact local-space SDF interval octree built once per unique shape.
#[derive(Clone, Debug)]
pub struct SdfOctree {
    pub nodes: Vec<OctreeNode>,
    pub boundary_leaves: Vec<u32>,
    pub inside_leaves: Vec<u32>,
}

impl SdfOctree {
    /// Build a compact local SDF octree inside `root_aabb`.
    ///
    /// - `max_depth`: typical default `4` (up to `16^3` boundary resolution) for fast startup;
    ///   higher depths refine boundary cells further.
    /// - `max_nodes`: cap to guarantee fast bounded construction even on huge fractal shapes.
    pub fn build(tape: &Arc<Tape>, ctx: &Ctx, root_aabb: Aabb, max_depth: u8, max_nodes: usize) -> Self {
        let mut slots: Vec<I> = Vec::new();
        let mut choices: Vec<u8> = vec![BOTH; tape.len()];
        let root_val = eval_interval_in(tape, ctx, root_aabb.to_intervals(), Some(&mut choices), &mut slots);
        let root_sign = classify(root_val);
        let root_tape = if tape.len() > 64 { Some(tape.narrowed(&choices)) } else { Some(Arc::clone(tape)) };

        let mut nodes = Vec::with_capacity(64.min(max_nodes.max(1)));
        nodes.push(OctreeNode {
            aabb: root_aabb,
            sdf_lo: root_val.lo,
            sdf_hi: root_val.hi,
            sign: root_sign,
            depth: 0,
            first_child: u32::MAX,
            child_count: 0,
            tape: root_tape,
            leaf: None,
        });

        let mut level = Vec::new();
        if root_sign == CellSign::Boundary && max_depth > 0 {
            level.push(0usize);
        }

        let eval_octant = |parent_aabb: Aabb, parent_depth: u8, parent_tape: &Arc<Tape>, oct: usize, slots: &mut Vec<I>, choices: &mut Vec<u8>| -> Option<OctreeNode> {
            let mid = parent_aabb.center();
            let lo = [
                if (oct & 1) == 0 { parent_aabb.lo[0] } else { mid[0] },
                if (oct & 2) == 0 { parent_aabb.lo[1] } else { mid[1] },
                if (oct & 4) == 0 { parent_aabb.lo[2] } else { mid[2] },
            ];
            let hi = [
                if (oct & 1) == 0 { mid[0] } else { parent_aabb.hi[0] },
                if (oct & 2) == 0 { mid[1] } else { parent_aabb.hi[1] },
                if (oct & 4) == 0 { mid[2] } else { parent_aabb.hi[2] },
            ];
            let child_aabb = Aabb::new(lo, hi);
            choices.resize(parent_tape.len(), BOTH);
            choices.fill(BOTH);
            let val = eval_interval_in(parent_tape, ctx, child_aabb.to_intervals(), Some(choices), slots);
            let sign = classify(val);
            if sign == CellSign::Outside {
                return None;
            }
            let mut leaf = None;
            let child_tape = if sign != CellSign::Boundary {
                None
            } else if parent_tape.len() <= 64 {
                Some(Arc::clone(parent_tape))
            } else if parent_depth + 1 < max_depth {
                Some(parent_tape.narrowed(choices))
            } else {
                if choices.iter().any(|&c| c != BOTH) {
                    leaf = Some(Box::new(Leaf { choices: choices.as_slice().into(), narrowed: Default::default() }));
                }
                Some(Arc::clone(parent_tape))
            };
            Some(OctreeNode { aabb: child_aabb, sdf_lo: val.lo, sdf_hi: val.hi, sign, depth: parent_depth + 1, first_child: u32::MAX, child_count: 0, tape: child_tape, leaf })
        };

        let expand = |parent: &OctreeNode, slots: &mut Vec<I>, choices: &mut Vec<u8>| {
            let local = parent.tape.as_ref().unwrap_or(tape);
            let mut children = Vec::with_capacity(8);
            for oct in 0..8 {
                if let Some(child) = eval_octant(parent.aabb, parent.depth, local, oct, slots, choices) {
                    children.push(child);
                }
            }
            children
        };

        while !level.is_empty() {
            // Reserve eight slots per parallel parent. Pruned octants can leave room for another batch.
            let batch_len = level.len().min(max_nodes.saturating_sub(nodes.len()) / 8);
            if batch_len == 0 {
                break;
            }
            let batch = &level[..batch_len];
            let total_work: usize = batch.iter().map(|&idx| nodes[idx].tape.as_ref().map_or(tape.len(), |t| t.len())).sum();
            let mut next_level = Vec::new();
            let mut append = |nodes: &mut Vec<OctreeNode>, idx: usize, children: Vec<OctreeNode>| {
                if children.is_empty() {
                    return;
                }
                nodes[idx].first_child = nodes.len() as u32;
                nodes[idx].child_count = children.len() as u8;
                for child in children {
                    if child.sign == CellSign::Boundary && child.depth < max_depth {
                        next_level.push(nodes.len());
                    }
                    nodes.push(child);
                }
            };
            if total_work >= 4_096 {
                let expanded: Vec<_> = batch.par_iter().map(|&idx| expand(&nodes[idx], &mut Vec::new(), &mut Vec::new())).collect();
                for (&idx, children) in batch.iter().zip(expanded) {
                    append(&mut nodes, idx, children);
                }
                if batch_len < level.len() && nodes.len() + 8 <= max_nodes {
                    let mut rest = level.split_off(batch_len);
                    rest.extend(next_level);
                    level = rest;
                    continue;
                }
            } else {
                for &idx in &level {
                    if nodes.len() + 8 > max_nodes {
                        break;
                    }
                    let children = expand(&nodes[idx], &mut slots, &mut choices);
                    append(&mut nodes, idx, children);
                }
            }
            level = next_level;
        }

        let mut boundary_leaves = Vec::new();
        let mut inside_leaves = Vec::new();
        for (i, n) in nodes.iter().enumerate() {
            if n.is_leaf() {
                match n.sign {
                    CellSign::Boundary => boundary_leaves.push(i as u32),
                    CellSign::Inside => inside_leaves.push(i as u32),
                    CellSign::Outside => {}
                }
            }
        }

        Self { nodes, boundary_leaves, inside_leaves }
    }

    /// Return the tightest narrowed sub-tape containing local point `p` (falls back to `fallback`).
    #[inline]
    pub fn tape_at<'a>(&'a self, p: V3, fallback: &'a Arc<Tape>) -> &'a Arc<Tape> {
        self.tape_over(&Aabb::new(p, p), fallback)
    }

    /// Classify a local point `p` against the octree, short-circuiting proven `Inside` leaves
    /// and omitted `Outside` octants without evaluating any tape.
    #[inline]
    pub fn classify_point<'a>(&'a self, p: V3, fallback: &'a Arc<Tape>) -> PointClass<'a> {
        if self.nodes.is_empty() || !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
            return PointClass::Boundary(fallback);
        }
        let root = &self.nodes[0].aabb;
        if p[0] < root.lo[0] || p[0] > root.hi[0] || p[1] < root.lo[1] || p[1] > root.hi[1] || p[2] < root.lo[2] || p[2] > root.hi[2] {
            return PointClass::Boundary(fallback);
        }
        let mut idx = 0usize;
        let mut best: &'a Arc<Tape> = self.nodes[0].tape.as_ref().unwrap_or(fallback);
        loop {
            let n = &self.nodes[idx];
            match n.sign {
                CellSign::Outside => return PointClass::Outside,
                CellSign::Inside => return PointClass::Inside,
                CellSign::Boundary => {}
            }
            if let Some(t) = n.local() {
                best = t;
            }
            if n.is_leaf() {
                return PointClass::Boundary(best);
            }
            let first = n.first_child as usize;
            let count = n.child_count as usize;
            let mut next = None;
            for c in first..(first + count) {
                let b = &self.nodes[c].aabb;
                if p[0] >= b.lo[0] && p[0] <= b.hi[0] && p[1] >= b.lo[1] && p[1] <= b.hi[1] && p[2] >= b.lo[2] && p[2] <= b.hi[2] {
                    next = Some(c);
                    break;
                }
            }
            match next {
                Some(c) => idx = c,
                // Non-leaf nodes partition their box into 8 exact octants and omit only proven Outside ones.
                None => return PointClass::Outside,
            }
        }
    }

    /// Return the tightest narrowed sub-tape enclosing a local `aabb`.
    pub fn tape_over<'a>(&'a self, query: &Aabb, fallback: &'a Arc<Tape>) -> &'a Arc<Tape> {
        if self.nodes.is_empty() {
            return fallback;
        }
        let root = &self.nodes[0].aabb;
        if query.lo[0] < root.lo[0] || query.hi[0] > root.hi[0] || query.lo[1] < root.lo[1] || query.hi[1] > root.hi[1] || query.lo[2] < root.lo[2] || query.hi[2] > root.hi[2] {
            return fallback;
        }
        let mut idx = 0usize;
        let mut best: &'a Arc<Tape> = self.nodes[0].tape.as_ref().unwrap_or(fallback);
        loop {
            let n = &self.nodes[idx];
            if let Some(t) = n.local() {
                best = t;
            }
            if n.is_leaf() {
                return best;
            }
            let first = n.first_child as usize;
            let count = n.child_count as usize;
            let mut next = None;
            for c in first..(first + count) {
                let b = &self.nodes[c].aabb;
                if query.lo[0] >= b.lo[0] && query.hi[0] <= b.hi[0] && query.lo[1] >= b.lo[1] && query.hi[1] <= b.hi[1] && query.lo[2] >= b.lo[2] && query.hi[2] <= b.hi[2] {
                    next = Some(c);
                    break;
                }
            }
            match next {
                Some(c) => idx = c,
                None => return best,
            }
        }
    }

    /// Tight union of all non-outside leaf AABBs (often much tighter than the initial root box).
    pub fn tight_aabb(&self) -> Option<Aabb> {
        let mut acc = Aabb::empty();
        let mut any = false;
        for &idx in self.boundary_leaves.iter().chain(self.inside_leaves.iter()) {
            let b = self.nodes[idx as usize].aabb;
            acc = if any { acc.union(&b) } else { b };
            any = true;
        }
        any.then_some(acc)
    }
}

#[inline]
fn classify(v: I) -> CellSign {
    if v.lo > 0.0 {
        CellSign::Outside
    } else if v.hi < 0.0 {
        CellSign::Inside
    } else {
        CellSign::Boundary
    }
}

#[test]
fn a_boundary_leaf_compiles_its_choices_only_when_visited() {
    use ink_core::graph::{Graph, UnOp, Var};
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let mut f = g.un(UnOp::Abs, x);
    for i in -16..16 {
        let at = g.constant(i as f64);
        let dx = g.sub(x, at);
        let d = g.un(UnOp::Abs, dx);
        f = g.min(f, d);
    }
    let tape = Arc::new(Tape::new(&g, f));
    let ctx = Ctx::new(0., vec![]);
    let tree = SdfOctree::build(&tape, &ctx, Aabb::new([-16.; 3], [16.; 3]), 1, 9);
    let node = &tree.nodes[1];
    let leaf = node.leaf.as_ref().unwrap();
    assert!(leaf.narrowed.get().is_none());
    let got = tree.tape_at(node.aabb.center(), &tape);
    assert!(Arc::ptr_eq(got, leaf.narrowed.get().unwrap()));
    assert!(got.len() < node.tape.as_ref().unwrap().len());
    assert!(tree.nodes[2].leaf.as_ref().unwrap().narrowed.get().is_none());
}
