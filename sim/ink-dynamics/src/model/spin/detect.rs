use crate::model::{M3, ROUNDING, V3, mv, tr};
use ink_core::eval::Ctx;
use ink_core::graph::{Graph, NodeId, UnOp, Var};
use ink_core::v3::norm;
use ink_lang::view::ModelView;
use ink_lang::{Value, Xf};
use std::collections::HashSet;

pub(in crate::model) struct Spin {
    pub(in crate::model) rest: [NodeId; 12],
    pub(in crate::model) angle: NodeId,
    pub(in crate::model) radians: f64,
    pub(in crate::model) axis: (V3, V3),
    pub(in crate::model) round: bool,
    pub(in crate::model) link: String,
    pub(in crate::model) frame: Xf,
    pub(in crate::model) turn_axis: usize,
    pub(in crate::model) within: (M3, V3),
    pub(in crate::model) slack: f64,
}

pub(in crate::model) struct Turning {
    path: String,
    axis: usize,
    reads: Vec<NodeId>,
    angle: NodeId,
    radians: f64,
    below: Xf,
    child: Xf,
    frame: Xf,
    slack: f64,
}

pub(super) fn entries(x: &Xf) -> [NodeId; 12] {
    std::array::from_fn(|k| if k < 9 { x.r[k / 3][k % 3] } else { x.t[k - 9] })
}

// Read as polynomials a solved value is a fixed number, so nothing through a solve is shown to turn.
fn reads_solved(g: &Graph, es: &[NodeId], solved: &[u32]) -> bool {
    es.iter().any(|&e| g.depends_on(e, |x| matches!(x, Var::Param(k) if solved.contains(&k))))
}

fn with_coordinates(v: &ModelView, eps: &[u32]) -> Ctx {
    eps.iter().fold(v.ctx.clone(), |c, &k| if c.p_spans.get(k).is_some() { c } else { c.with_band(k, (v.ctx.params[k as usize], v.ctx.params[k as usize])) })
}

fn chain(v: &mut ModelView, links: &[ink_lang::Link]) -> Xf {
    let mut above = v.doc.identity();
    for l in links {
        above = v.doc.compose(&l.at, &above);
    }
    above
}

// Joints first, so a body on a frame of both a joint and a WHERE's own turn rides the joint.
pub(in crate::model) fn turning(v: &mut ModelView, items: &[ink_lang::Item], changes: &dyn Fn(&Graph, NodeId) -> bool, eps: &[u32], solved: &[u32]) -> Vec<Turning> {
    let mut out: Vec<Turning> = Vec::new();
    for own_turns in [false, true] {
        // A link's path is one link, with one chain above it, under every item it carries: asked once a pass.
        let mut asked: HashSet<&str> = HashSet::new();
        for it in items {
            for (i, l) in it.links.iter().enumerate() {
                if !asked.insert(l.path.as_str()) || out.iter().any(|t| t.path == l.path) {
                    continue;
                }
                let above = chain(v, &it.links[..i]);
                let child = v.doc.compose(&l.at, &above);
                let t = match (&l.joint, own_turns) {
                    (Some(j), false) if j.turn && changes(&v.doc.g, j.drive) => Turning {
                        path: l.path.clone(),
                        axis: j.axis,
                        reads: vec![j.drive],
                        angle: j.drive,
                        radians: std::f64::consts::PI / 180.0,
                        below: j.below,
                        child,
                        frame: v.doc.compose(&j.anchor, &above),
                        slack: 0.0,
                    },
                    (None, true) => {
                        let Some(o) = own(v, &l.at, changes, eps, solved) else { continue };
                        let frame = v.doc.compose(&o.frame, &above);
                        Turning { path: l.path.clone(), axis: o.axis, reads: o.reads, angle: o.angle, radians: 1.0, below: v.doc.identity(), child, frame, slack: o.slack }
                    }
                    _ => continue,
                };
                out.push(t);
            }
        }
    }
    out
}

struct Spins {
    link: String,
    axis: usize,
    frame: Xf,
    within: Xf,
    angle: NodeId,
    radians: f64,
    slack: f64,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::model) fn spin(
    v: &mut ModelView,
    it: &ink_lang::Item,
    density: Option<NodeId>,
    balanced: bool,
    changes: &dyn Fn(&Graph, NodeId) -> bool,
    turning: &[Turning],
    eps: &[u32],
    solved: &[u32],
) -> Option<Spin> {
    use ink_core::symmetry::{Order, turn_symmetry};
    let moves = |g: &Graph, x: &Xf| entries(x).iter().any(|&e| changes(g, e));
    let i = (0..it.links.len()).rev().find(|&k| moves(&v.doc.g, &it.links[k].at))?;
    let link = &it.links[i];
    let above = chain(v, &it.links[..i]);
    let mut c = v.doc.identity();
    for l in it.links[i + 1..].iter().rev() {
        c = v.doc.compose(&c, &l.at);
    }
    let Spins { link: path, axis, frame, within: c, angle, radians, slack } = match &link.joint {
        Some(j) if j.turn => Spins {
            link: link.path.clone(),
            axis: j.axis,
            frame: v.doc.compose(&j.anchor, &above),
            within: v.doc.compose(&c, &j.below),
            angle: j.drive,
            radians: std::f64::consts::PI / 180.0,
            slack: 0.0,
        },
        Some(_) => return None,
        None => match ride(v, &it.instance.as_ref()?.1, turning, eps, solved) {
            Some(t) => t,
            None => {
                let o = own(v, &link.at, changes, eps, solved)?;
                let frame = v.doc.compose(&o.frame, &above);
                Spins { link: link.path.clone(), axis: o.axis, frame, within: c, angle: o.angle, radians: 1.0, slack: o.slack }
            }
        },
    };
    if moves(&v.doc.g, &c) || !ink_kernel::rigid::turn_bounds(&v.doc.g, &c.r, &v.ctx).is_some_and(|b| b.skew <= ROUNDING) {
        return None;
    }
    let at = |n: NodeId| v.doc.scalar(n, &v.ctx);
    let (r, t): (M3, V3) = (std::array::from_fn(|i| std::array::from_fn(|j| at(c.r[i][j]))), std::array::from_fn(|i| at(c.t[i])));
    let point = mv(&tr(&r), &t).map(|x| -x);
    let near = ROUNDING * (1.0 + norm(t));
    let balanced_about = balanced && [r[axis][0], r[axis][1], point[0], point[1]].iter().all(|x| x.abs() <= near);
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|k| v.doc.g.var(k));
    let onto_z = match axis {
        0 => [(Var::X, z), (Var::Y, x), (Var::Z, y)],
        1 => [(Var::X, y), (Var::Y, z), (Var::Z, x)],
        _ => [(Var::X, x), (Var::Y, y), (Var::Z, z)],
    };
    let mut round = |f: NodeId| {
        let Value::Field(h, _) = v.doc.to_world(&Value::Field(f, None), &c) else { return false };
        let h = v.doc.g.subst(h, &onto_z);
        matches!(turn_symmetry(&v.doc.g, h).order, Order::Every | Order::Of(3..))
    };
    let round = balanced_about || (round(it.shape) && density.is_none_or(round));
    let rest = entries(&v.doc.compose(&c, &frame));
    Some(Spin { rest, angle, radians, axis: (point, r[axis]), round, link: path, frame, turn_axis: axis, within: (r, t), slack })
}

struct Own {
    axis: usize,
    frame: Xf,
    angle: NodeId,
    reads: Vec<NodeId>,
    slack: f64,
}

fn own(v: &mut ModelView, at: &Xf, changes: &dyn Fn(&Graph, NodeId) -> bool, eps: &[u32], solved: &[u32]) -> Option<Own> {
    let r = at.r;
    let g = &v.doc.g;
    if reads_solved(g, r.as_flattened(), solved) {
        return None;
    }
    let angle = |g: &mut Graph, wound: &[(NodeId, i32)]| {
        let mut angle = g.constant(0.0);
        for &(a, m) in wound {
            let m = g.constant(f64::from(m));
            let x = g.mul(m, a);
            angle = g.add(angle, x);
        }
        angle
    };
    let exact = ink_kernel::rigid::turn_bounds(g, &r, &v.ctx).is_some_and(|b| b.skew == 0.0 && b.det.lo == 1.0 && b.det.hi == 1.0);
    let about = (0..3).find(|&k| {
        let (a, b) = ((k + 1) % 3, (k + 2) % 3);
        g.constant_value(r[k][k]) == Some(1.0) && [r[k][a], r[k][b], r[a][k], r[b][k]].iter().all(|&e| g.constant_value(e) == Some(0.0)) && changes(g, r[a][a])
    });
    if let Some(k) = about.filter(|_| exact) {
        let (a, b) = ((k + 1) % 3, (k + 2) % 3);
        let wound = ink_kernel::rigid::winding(g, r[a][a], r[b][a], &v.ctx)?;
        let id = v.doc.identity();
        let reads = wound.iter().map(|w| w.0).collect();
        return Some(Own { axis: k, frame: Xf { r: id.r, t: at.t }, angle: angle(&mut v.doc.g, &wound), reads, slack: 0.0 });
    }
    // r = C R_z(th): each row's first two entries are (C_j0 + i C_j1) e^(-i th), so C's are them
    // turned back by th, and its third column is r's.
    let over = with_coordinates(v, eps);
    let wound = ink_kernel::rigid::own_turn(g, &r, &over, |n| changes(g, n)).filter(|w| !w.is_empty())?;
    let g = &mut v.doc.g;
    let mut c = r;
    for row in &mut c {
        let (mut x, mut y) = (row[0], row[1]);
        for &(a, m) in &wound {
            let (cos, sin) = (g.un(UnOp::Cos, a), g.un(UnOp::Sin, a));
            let sin = if m > 0 { g.neg(sin) } else { sin };
            for _ in 0..m.unsigned_abs() {
                let (xc, ys, xs, yc) = (g.mul(x, cos), g.mul(y, sin), g.mul(x, sin), g.mul(y, cos));
                (x, y) = (g.sub(xc, ys), g.add(xs, yc));
            }
        }
        (row[0], row[1]) = (x, y);
    }
    let fixed: Vec<(f64, f64)> = c.iter().flatten().map(|&e| ink_kernel::rigid::nearly_constant(g, e, &over)).collect::<Option<_>>()?;
    let slack = fixed.iter().map(|f| f.1).fold(0.0, f64::max);
    if !(slack <= ROUNDING) {
        return None;
    }
    let k: Vec<NodeId> = fixed.iter().map(|f| g.constant(f.0)).collect();
    let back: Vec<(NodeId, i32)> = wound.iter().map(|&(a, m)| (a, -m)).collect();
    let reads = wound.iter().map(|w| w.0).collect();
    Some(Own { axis: 2, frame: Xf { r: std::array::from_fn(|i| std::array::from_fn(|j| k[3 * i + j])), t: at.t }, angle: angle(g, &back), reads, slack })
}

fn ride(v: &mut ModelView, x: &Xf, turning: &[Turning], eps: &[u32], solved: &[u32]) -> Option<Spins> {
    if reads_solved(&v.doc.g, &entries(x), solved) {
        return None;
    }
    let reach: HashSet<NodeId> = v.doc.g.reachable(&entries(x)).into_iter().collect();
    let over = with_coordinates(v, eps);
    for t in turning.iter().filter(|t| t.reads.iter().any(|n| reach.contains(n))) {
        let back = v.doc.inverse(&t.child);
        let seen = entries(&v.doc.compose(x, &back));
        if reads_solved(&v.doc.g, &seen, solved) {
            continue;
        }
        let Some(fixed) = seen.iter().map(|&e| ink_kernel::rigid::nearly_constant(&v.doc.g, e, &over)).collect::<Option<Vec<(f64, f64)>>>() else { continue };
        let size = 1.0 + fixed[9..].iter().map(|f| f.0 * f.0).sum::<f64>().sqrt();
        let slack = fixed.iter().enumerate().map(|(k, f)| f.1 / if k < 9 { 1.0 } else { size }).fold(0.0, f64::max);
        if !(slack <= ROUNDING) {
            continue;
        }
        let g = &mut v.doc.g;
        let k: Vec<NodeId> = fixed.iter().map(|f| g.constant(f.0)).collect();
        let seen = Xf { r: std::array::from_fn(|i| std::array::from_fn(|j| k[3 * i + j])), t: [k[9], k[10], k[11]] };
        return Some(Spins {
            link: t.path.clone(),
            axis: t.axis,
            frame: t.frame,
            within: v.doc.compose(&seen, &t.below),
            angle: t.angle,
            radians: t.radians,
            slack: slack + t.slack,
        });
    }
    None
}
