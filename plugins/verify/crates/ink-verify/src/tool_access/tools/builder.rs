//! Unions of exact cylinders and boxes, with holes, built into one tool field.

use crate::scene::{LocalShape, SceneBuilder};
use crate::types::Aabb;
use ink::v3::{add, cross, dot, norm, scale, sub};
use ink_core::V3;
use ink_core::graph::{BinOp, NodeId, UnOp, Var};

/// Outward slack (mm) on an envelope's bounding box, far above the float error of building it.
const AABB_PAD_MM: f64 = 1e-9;

/// Unions of cylinders and boxes, with holes, as one exact field and its bounding box.
pub(super) struct Builder {
    scene: SceneBuilder,
    grow: f64,
    node: Option<NodeId>,
    aabb: Aabb,
}

impl Builder {
    pub(super) fn new(grow: f64) -> Self {
        Self { scene: SceneBuilder::new("tool"), grow, node: None, aabb: Aabb::empty() }
    }

    /// `axis . (p - origin)`, leaving out the terms a coordinate axis makes trivial.
    fn coordinate(&mut self, axis: V3, origin: V3) -> NodeId {
        let g = &mut self.scene.graph;
        let mut sum: Option<NodeId> = None;
        for (k, var) in [Var::X, Var::Y, Var::Z].into_iter().enumerate() {
            if axis[k] == 0.0 {
                continue;
            }
            let v = g.var(var);
            let term = if axis[k] == 1.0 {
                v
            } else {
                let c = g.constant(axis[k]);
                g.mul(c, v)
            };
            sum = Some(match sum {
                Some(s) => g.add(s, term),
                None => term,
            });
        }
        let sum = sum.unwrap_or_else(|| g.constant(0.0));
        let offset = dot(axis, origin);
        if offset == 0.0 {
            sum
        } else {
            let c = g.constant(offset);
            g.sub(sum, c)
        }
    }

    /// Capped cylinder from `a` to `b`, as the exact distance field.
    fn cylinder_node(&mut self, a: V3, b: V3, radius: f64) -> (NodeId, Aabb) {
        let d = sub(b, a);
        let len = norm(d);
        let u = d.map(|c| c / len);
        let centre = scale(add(a, b), 0.5);
        // Two axes across the cylinder: exact coordinate axes when `u` is one.
        let k = (0..3).min_by(|&i, &j| u[i].abs().total_cmp(&u[j].abs())).unwrap_or(0);
        let mut e = [0.0; 3];
        e[k] = 1.0;
        let v = sub(e, scale(u, dot(e, u)));
        let vn = norm(v);
        let v = v.map(|c| c / vn);
        let w = cross(u, v);

        let (t, cv, cw) = (self.coordinate(u, centre), self.coordinate(v, centre), self.coordinate(w, centre));
        let g = &mut self.scene.graph;
        let (v2, w2) = (g.un(UnOp::Square, cv), g.un(UnOp::Square, cw));
        let r2 = g.add(v2, w2);
        let r = g.un(UnOp::Sqrt, r2);
        let rc = g.constant(radius);
        let side = g.sub(r, rc);
        let at = g.un(UnOp::Abs, t);
        let hc = g.constant(0.5 * len);
        let cap = g.sub(at, hc);
        let node = g.bin(BinOp::Emax, side, cap);
        let reach: V3 = std::array::from_fn(|i| 0.5 * len * u[i].abs() + radius * (1.0 - u[i] * u[i]).max(0.0).sqrt());
        (node, centred(centre, reach))
    }

    /// Box with its sides along three orthonormal `axes`, as the exact distance field.
    fn box_node(&mut self, centre: V3, axes: [V3; 3], half: V3) -> (NodeId, Aabb) {
        let slabs: [NodeId; 3] = std::array::from_fn(|j| {
            let c = self.coordinate(axes[j], centre);
            let g = &mut self.scene.graph;
            let a = g.un(UnOp::Abs, c);
            let h = g.constant(half[j]);
            g.sub(a, h)
        });
        let g = &mut self.scene.graph;
        let xy = g.bin(BinOp::Emax, slabs[0], slabs[1]);
        let node = g.bin(BinOp::Emax, xy, slabs[2]);
        let reach: V3 = std::array::from_fn(|i| (0..3).map(|j| half[j] * axes[j][i].abs()).sum());
        (node, centred(centre, reach))
    }

    pub(super) fn add(&mut self, (node, aabb): (NodeId, Aabb)) {
        self.node = Some(match self.node {
            Some(n) => self.scene.union(n, node),
            None => node,
        });
        self.aabb = self.aabb.union(&aabb);
    }

    pub(super) fn cylinder(&mut self, a: V3, b: V3, radius: f64) {
        // Grown along its axis too: both ends move out.
        let g = self.grow;
        let d = sub(b, a);
        let s = g / norm(d);
        let (a, b) = (sub(a, scale(d, s)), add(b, scale(d, s)));
        let solid = self.cylinder_node(a, b, radius + g);
        self.add(solid);
    }

    pub(super) fn oriented_box(&mut self, centre: V3, axes: [V3; 3], half: V3) {
        let g = self.grow;
        let solid = self.box_node(centre, axes, [half[0] + g, half[1] + g, half[2] + g]);
        self.add(solid);
    }

    /// Inner-elbow gusset in XZ for an L-key bend meeting at `(0, 0, bend)`:
    /// `[0, R] x [-r, r] x [bend - R, bend]` minus the inner-fillet cylinder of radius `r_in`
    /// centred at `(R, 0, bend - R)` along Y, where `R = r + r_in`. Encloses every rounded
    /// quarter-torus bend with inside radius in `[0, r_in]` without growing the overall AABB.
    pub(super) fn inner_elbow_xz(&mut self, bend: f64, r: f64, r_in: f64) {
        if r_in <= 0.0 {
            return;
        }
        let g = self.grow;
        let big_r = r + r_in;
        let (box_node, box_aabb) = self.box_node([0.5 * big_r, 0.0, bend - 0.5 * big_r], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.5 * big_r, r + g, 0.5 * big_r]);
        let cut_r = (r_in - g).max(0.0);
        let node = if cut_r > 0.0 {
            let dx = self.coordinate([1.0, 0.0, 0.0], [big_r, 0.0, bend - big_r]);
            let dz = self.coordinate([0.0, 0.0, 1.0], [big_r, 0.0, bend - big_r]);
            let gr = &mut self.scene.graph;
            let dx2 = gr.un(UnOp::Square, dx);
            let dz2 = gr.un(UnOp::Square, dz);
            let sum = gr.add(dx2, dz2);
            let dist = gr.un(UnOp::Sqrt, sum);
            let rc = gr.constant(cut_r);
            let outside_cut = gr.sub(rc, dist);
            gr.bin(BinOp::Emax, box_node, outside_cut)
        } else {
            box_node
        };
        self.add((node, box_aabb));
    }

    /// Remove a cylinder from what has been added so far (nothing, if it has no size).
    pub(super) fn cut_cylinder(&mut self, a: V3, b: V3, radius: f64) {
        if let Some(n) = self.node
            && radius > 0.0
            && (0..3).any(|k| b[k] > a[k])
        {
            let (hole, _) = self.cylinder_node(a, b, radius);
            self.node = Some(self.scene.subtract(n, hole));
        }
    }

    /// Remove a box from what has been added so far (nothing, if it has no size).
    pub(super) fn cut_box(&mut self, centre: V3, axes: [V3; 3], half: V3) {
        if let Some(n) = self.node
            && half.iter().all(|&h| h > 0.0)
        {
            let (hole, _) = self.box_node(centre, axes, half);
            self.node = Some(self.scene.subtract(n, hole));
        }
    }

    pub(super) fn finish(mut self, label: &str) -> Result<LocalShape, String> {
        let node = self.node.ok_or_else(|| format!("{label}: empty tool envelope"))?;
        let aabb = self.aabb.expand(AABB_PAD_MM);
        if !aabb.is_valid() {
            return Err(format!("{label}: tool envelope is not finite"));
        }
        self.scene.add_shape(label, node, aabb);
        self.scene.build().shapes.pop().ok_or_else(|| format!("{label}: empty tool envelope"))
    }
}

fn centred(centre: V3, reach: V3) -> Aabb {
    Aabb::new(sub(centre, reach), add(centre, reach))
}
