//! Simplified metric thread depiction. Trace both cylindrical envelopes through
//! the same booleans and visibility tests as the helix. Only the root's axial
//! edges and short-of-full end arcs are added to the crest view. The original
//! placed fields still supply dimensions, checks, section areas and mass.
use crate::fit::{Curve, FitTol};
use crate::geom::{Prim, dist, polar};
use crate::model::Model;
use crate::trace::Camera;
use crate::view::View;
use ink_core::V3;
use ink_core::eval::{eval_grad, eval_point};
use ink_core::graph::{BinOp, Node, NodeId, UnOp, Var};
use ink_core::tape::Tape;
use ink_kernel::rigid::Rigid;
use ink_lang::construction::FeatureKind;
use ink_lang::view::ModelView;
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_4, TAU};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct PartDisplay {
    crests: Arc<Tape>,
    roots: Arc<Tape>,
    pub threads: Vec<Thread>,
}

#[derive(Clone)]
pub(crate) struct Thread {
    ends: [V3; 2],
    axis: usize,
    root: f64,
    major: f64,
}

pub(crate) fn prepare(view: &mut ModelView, shape: NodeId, placed: NodeId, placement: Rigid, tape: &Tape, lo: V3, hi: V3) -> Option<PartDisplay> {
    let construction = view.doc.shape_construction(shape, &view.ctx);
    let mut threads = Vec::new();
    let (mut crests, mut roots) = (HashMap::new(), HashMap::new());
    let g = &mut view.doc.g;
    let mut frames = None;
    for f in construction.features(placement) {
        let FeatureKind::Thread { node, diameter, minor, pitch, internal, shift } = f.kind else { continue };
        let Some(axis) = f.cardinal_axis() else { continue };
        let Some(span) = f.clipped_span(lo, hi) else { continue };
        if !f.exposed_thread(tape, &view.ctx, span) {
            continue;
        }
        // The std thread field is a Lipschitz node. Inside a move, rotation
        // or instance it has been rewritten in the placed frame. Match the
        // complete expression and the placement before replacing anything.
        let frames = frames.get_or_insert_with(|| {
            g.reachable(&[placed])
                .into_iter()
                .filter_map(|id| {
                    let Node::Lipschitz(_, _, frame) = g.nodes[id as usize] else { return None };
                    let Node::Frame(xyz) = g.nodes[frame as usize] else { return None };
                    Some((id, xyz))
                })
                .collect::<Vec<_>>()
        });
        let Some(&(id, [x, y, _])) = frames.iter().find(|&&(id, [x, y, z])| {
            if g.subst(node, &[(Var::X, x), (Var::Y, y), (Var::Z, z)]) != id {
                return false;
            }
            [x, y, z].into_iter().enumerate().all(|(i, n)| {
                let t = Tape::new(g, n);
                [[0.; 3], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].iter().all(|&p| (eval_point(&t, &view.ctx, f.at.apply(p)) - p[i]).abs() < 1e-8)
            })
        }) else {
            continue;
        };
        // Radii of the flats in std.ink's thread-iso. The caller's clearance
        // remains in the graph, so apply it only to the root we look for.
        let major = diameter * 0.5;
        let minor = minor * 0.5;
        if minor - shift <= 0. || !(-0.2 * pitch..=0.1 * pitch).contains(&shift) {
            continue;
        }
        let (crest, root) = if internal { (minor, major) } else { (major, minor) };
        let xx = g.un(UnOp::Square, x);
        let yy = g.un(UnOp::Square, y);
        let rr = g.bin(BinOp::Add, xx, yy);
        let r = g.un(UnOp::Sqrt, rr);
        let mut cylinder = |radius| {
            let radius = g.constant(radius);
            g.bin(BinOp::Sub, r, radius)
        };
        let replacement = cylinder(crest);
        if crests.insert(id, replacement).is_some_and(|old| old != replacement) {
            return None; // shared by a solid and a void
        }
        roots.insert(id, cylinder(root));
        threads.push(Thread { ends: span.map(|z| f.at.apply([0., 0., z])), axis, root: root - shift, major: major - shift });
    }
    if threads.is_empty() {
        return None;
    }
    let c = g.replace(placed, &crests);
    let r = g.replace(placed, &roots);
    Some(PartDisplay { crests: view.clipped(c), roots: view.clipped(r), threads })
}

pub(crate) struct Display {
    pub crests: Model,
    roots: Model,
}

impl Display {
    pub fn new(model: &Model) -> Option<Self> {
        if !model.parts.iter().any(|p| p.thread_display.is_some()) {
            return None;
        }
        let (mut crests, mut roots) = (model.clone(), model.clone());
        for (i, p) in model.parts.iter().enumerate() {
            if let Some(d) = &p.thread_display {
                crests.parts[i].tape = d.crests.clone();
                roots.parts[i].tape = d.roots.clone();
            }
        }
        Some(Self { crests, roots })
    }

    /// An oblique chord across the thread would not show its true diameters.
    pub fn can_section(&self, axis: usize, at: f64) -> bool {
        self.crests.parts.iter().filter_map(|p| p.thread_display.as_ref()).flat_map(|d| &d.threads).all(|t| {
            let offset = (at - t.ends[0][axis]).abs();
            t.axis == axis || offset <= FitTol::line_tolerance(self.crests.extent()) || offset >= t.major
        })
    }

    pub fn ortho(&self, cam: Camera, hidden: bool, h: f64) -> View {
        let mut v = View::new(&self.crests, cam, None, hidden, h, None, false);
        self.add_roots(&mut v, hidden);
        v
    }

    pub fn add_roots(&self, view: &mut View, hidden: bool) {
        let roots = View::without_tangents(&self.roots, view.cam, view.cut, hidden, view.h, None, false);
        let eps = FitTol::line_tolerance(self.roots.extent());
        for edge in roots.curves {
            let Some(display) = self.roots.parts.get(edge.part as usize).and_then(|p| p.thread_display.as_ref()) else {
                continue;
            };
            for t in &display.threads {
                for prim in t.root_edges(&edge.prim, view.cam, eps) {
                    let curve = Curve { prim, ..edge };
                    if edge.visible { view.tangents.push(curve) } else { view.curves.push(curve) }
                }
            }
        }
        // In an end view the end chamfer can land directly on the thin
        // thread arc. Omit only its projected rim. The chamfer remains on
        // the side and section views, as do independent concentric holes.
        if view.cut.is_none() {
            view.curves.retain(|edge| {
                let Prim::Circle { c, r } = edge.prim else { return true };
                let Some(part) = self.crests.parts.get(edge.part as usize) else { return true };
                let Some(display) = &part.thread_display else { return true };
                !edge.visible
                    || !display.threads.iter().any(|t| {
                        let cam = view.cam;
                        if cam.d[t.axis] == 0. || t.root >= t.major || r >= t.major - eps {
                            return false;
                        }
                        let [(centre, a), (_, b)] = t.ends.map(|p| cam.project(p));
                        if dist(c, centre) > eps
                            || !view.tangents.iter().any(|k| k.part == edge.part && matches!(k.prim,Prim::Arc {c:o,r:q,..} if dist(o,c)<eps && (q-t.root).abs()<eps))
                        {
                            return false;
                        }
                        // At the end of the thread, check for a flat face on
                        // the inside and a taper facing the observer just beyond.
                        let depth = a.min(b);
                        (0..8).all(|i| {
                            let angle = TAU * i as f64 / 8.;
                            let p = cam.point(polar(c, r - 8. * eps, angle), depth + eps);
                            let q = cam.point(polar(c, r + 8. * eps, angle), depth);
                            let [d, x, y, z] = eval_grad(&part.tape, &self.crests.ctx, q);
                            let (v, w) = cam.project([x, y, z]);
                            eval_point(&part.tape, &self.crests.ctx, p) < 0. && d > 0. && w < 0. && crate::geom::dot(v, polar([0.; 2], 1., angle)) > 0.
                        })
                    })
            });
        }
    }
}

impl Thread {
    fn root_edges(&self, edge: &Prim, cam: Camera, eps: f64) -> Vec<Prim> {
        let [a, b] = self.ends.map(|p| cam.project(p).0);
        if cam.d[self.axis] != 0. {
            let (c, r, start, end) = match *edge {
                Prim::Circle { c, r } => (c, r, 0., TAU),
                Prim::Arc { c, r, a0, a1 } => (c, r, a0, a1),
                _ => return Vec::new(),
            };
            if dist(c, a) > eps || (r - self.root).abs() > eps {
                return Vec::new();
            }
            // Keep existing gaps (e.g. a slotted nut), and omit one quadrant.
            let length = end - start;
            let start = start.rem_euclid(TAU);
            return [0., TAU]
                .into_iter()
                .filter_map(|turn| {
                    let a0 = start.max(turn + FRAC_PI_4);
                    let a1 = (start + length).min(turn + TAU - FRAC_PI_4);
                    (a1 > a0 + eps / r).then_some(Prim::Arc { c, r, a0, a1 })
                })
                .collect();
        }
        let Prim::Line { a: p, b: q } = *edge else { return Vec::new() };
        let along = usize::from(cam.v[self.axis] != 0.);
        let cross = 1 - along;
        if (p[cross] - q[cross]).abs() > eps || ((p[cross] - a[cross]).abs() - self.root).abs() > eps {
            return Vec::new();
        }
        let lo = a[along].min(b[along]).max(p[along].min(q[along]));
        let hi = a[along].max(b[along]).min(p[along].max(q[along]));
        if hi <= lo + eps {
            return Vec::new();
        }
        let (mut p, mut q) = (p, q);
        p[along] = lo;
        q[along] = hi;
        vec![Prim::Line { a: p, b: q }]
    }
}
