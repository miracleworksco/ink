use super::super::kinematics::xf_entries;
use super::super::{ROUNDING, V3};
use ink_core::graph::{Graph, Node, NodeId, Var};
use ink_lang::view::ModelView;
use ink_lang::{Doc, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub(super) fn path_placement(v: &mut ModelView, items: &[ink_lang::Item], path: &str) -> Option<ink_lang::Xf> {
    let (it, i) = items.iter().find_map(|it| Some((it, it.links.iter().position(|l| l.path == path)?)))?;
    let mut x = v.doc.identity();
    for l in &it.links[..=i] {
        x = v.doc.compose(&l.at, &x);
    }
    Some(x)
}

pub(super) fn end_outside_joint(v: &mut ModelView, items: &[ink_lang::Item], path: &str, jp: &str) -> Option<([NodeId; 12], [NodeId; 12])> {
    let (it, k) = items.iter().find_map(|it| Some((it, it.links.iter().position(|l| l.path == path)?)))?;
    let i = it.links[..=k].iter().position(|l| l.path == jp)?;
    let j = it.links[i].joint.as_ref()?;
    let mut above = v.doc.identity();
    for l in &it.links[..i] {
        above = v.doc.compose(&l.at, &above);
    }
    let base = v.doc.compose(&j.anchor, &above);
    let mut below = j.below;
    for l in &it.links[i + 1..=k] {
        below = v.doc.compose(&l.at, &below);
    }
    Some((xf_entries(&base), xf_entries(&below)))
}

pub(in crate::model) fn path_frame(v: &mut ModelView, items: &[ink_lang::Item], target: &str, path: &str) -> Option<[NodeId; 12]> {
    if path == target {
        let id = v.doc.identity();
        return Some(xf_entries(&id));
    }
    let (it, i) = items.iter().find_map(|it| Some((it, it.links.iter().position(|l| l.path == path)?)))?;
    let mut above = v.doc.identity();
    for l in &it.links[..i] {
        above = v.doc.compose(&l.at, &above);
    }
    let l = &it.links[i];
    let own = match &l.joint {
        Some(j) => {
            let back = v.doc.inverse(&j.below);
            v.doc.compose(&back, &l.at)
        }
        None => l.at,
    };
    let x = v.doc.compose(&own, &above);
    Some(xf_entries(&x))
}

pub(crate) fn joint_axis(v: &mut ModelView, items: &[ink_lang::Item], target: &str, path: &str) -> Option<(bool, V3, V3)> {
    let joint = items.iter().flat_map(|it| &it.links).find(|l| l.path == path)?.joint.as_ref()?;
    let (turn, axis) = (joint.turn, joint.axis);
    let frame = path_frame(v, items, target, path)?.map(|n| v.doc.scalar(n, &v.ctx));
    Some((turn, [frame[9], frame[10], frame[11]], [frame[axis], frame[3 + axis], frame[6 + axis]]))
}

/// The joint `path` rides on under `target`, of the target's `items` (`Doc::items`, flattened once for every path asked).
pub fn riding(items: &[ink_lang::Item], target: &str, path: &str) -> Option<String> {
    rides(items, path, target).0.map(|(joint, _)| joint)
}

pub(in crate::model) fn rides(items: &[ink_lang::Item], path: &str, target: &str) -> (Option<(String, NodeId)>, HashSet<String>) {
    rides_in(&links_of(items), path, target)
}

/// Each link of `items` by its path (`rides_in`).
pub(super) fn links_of(items: &[ink_lang::Item]) -> HashMap<&str, &ink_lang::Link> {
    items.iter().flat_map(|it| &it.links).map(|l| (l.path.as_str(), l)).collect()
}

/// `rides`, of the links `links_of` gives.
pub(super) fn rides_in(links: &HashMap<&str, &ink_lang::Link>, path: &str, target: &str) -> (Option<(String, NodeId)>, HashSet<String>) {
    let (mut drive, mut supports, mut todo) = (None, HashSet::new(), vec![path.to_string()]);
    while let Some(q) = todo.pop() {
        if q == target || !supports.insert(q.clone()) {
            continue;
        }
        let Some(l) = links.get(q.as_str()) else { continue };
        if drive.is_none() {
            drive = l.joint.as_ref().map(|j| (q.clone(), j.drive));
        }
        let parent = q.rsplit_once('/').map_or(String::new(), |x| x.0.to_string());
        todo.push(parent.clone());
        todo.extend(l.reads.iter().map(|o| format!("{parent}/{o}")));
    }
    supports.remove(path);
    (drive, supports)
}

pub(crate) fn carried(items: &[ink_lang::Item], paths: &[String]) -> (Vec<HashSet<String>>, Vec<Vec<String>>) {
    let mut links: Vec<(&str, &[String])> = Vec::new();
    let mut seen = HashSet::new();
    for l in items.iter().flat_map(|it| &it.links) {
        if seen.insert(l.path.as_str()) {
            links.push((&l.path, &l.reads));
        }
    }
    paths
        .iter()
        .map(|p| {
            let below = format!("{p}/");
            let mut set: HashSet<String> =
                items.iter().map(|it| it.label.as_str()).chain(links.iter().map(|l| l.0)).filter(|q| *q == p || q.starts_with(&below)).map(String::from).collect();
            loop {
                let before = set.len();
                for &(q, on) in &links {
                    let parent = q.rsplit_once('/').map_or("", |x| x.0);
                    if !set.contains(q) && (set.contains(parent) || (!on.is_empty() && on.iter().all(|o| set.contains(&format!("{parent}/{o}"))))) {
                        set.insert(q.to_string());
                    }
                }
                if set.len() == before {
                    break;
                }
            }
            for it in items {
                if !set.contains(&it.label) && it.links.iter().any(|l| set.contains(&l.path)) {
                    set.insert(it.label.clone());
                }
            }
            let partly = items
                .iter()
                .filter(|it| {
                    !set.contains(&it.label)
                        && it.links.iter().any(|l| {
                            let parent = l.path.rsplit_once('/').map_or("", |x| x.0);
                            l.reads.iter().any(|o| set.contains(&format!("{parent}/{o}")))
                        })
                })
                .map(|it| it.label.clone())
                .collect();
            (set, partly)
        })
        .unzip()
}

/// `clean`: nodes an earlier walk over the same `through` found read no t, skipped (a walk
/// that finds none adds what it saw: all of that was walked).
pub(super) fn reads_t_besides(d: &Doc, n: NodeId, through: &HashSet<NodeId>, clean: &mut HashSet<NodeId>) -> bool {
    let mut seen = HashSet::new();
    let mut todo = vec![n];
    while let Some(raw) = todo.pop() {
        let x = d.g.numeric(raw);
        if through.contains(&x) || clean.contains(&x) || !seen.insert(x) {
            continue;
        }
        match d.g.nodes[x as usize] {
            Node::Var(Var::T) => return true,
            Node::Var(Var::Param(k)) => {
                if let Some(s) = d.solves.iter().find(|s| s.owns.contains(&(k as usize))) {
                    todo.extend(d.form_motion_inputs(&d.ext[s.ext]));
                }
            }
            node => {
                let (ch, k) = node.children();
                todo.extend(&ch[..k]);
            }
        }
    }
    clean.extend(seen);
    false
}

pub(super) fn published_reach(v: &ModelView, rho: NodeId) -> Option<f64> {
    let Node::Var(Var::Param(k)) = v.doc.g.nodes[rho as usize] else { return None };
    if !v.doc.published.iter().any(|p| p.0 == k as usize) {
        return None;
    }
    let value = v.ctx.params[k as usize];
    Some(match v.doc.provided_bounds(rho, &v.ctx) {
        Some(b) if value > 0.0 && b.lo.is_finite() && b.hi.is_finite() => (value - b.lo).max(b.hi - value) / value,
        _ => f64::INFINITY,
    })
}

pub(super) fn own_published_mass(v: &ModelView, it: &ink_lang::Item, attrs: &[(String, Value)], rho: NodeId) -> Option<f64> {
    let d = &v.doc;
    let Node::Var(Var::Param(k)) = d.g.nodes[rho as usize] else { return None };
    let (name, _) = it.instance.as_ref()?;
    let mass = attrs.iter().find_map(|(a, x)| match x {
        Value::Field(f, _) if a == "mass" => Some(*f),
        _ => None,
    })?;
    if d.body(name)?.shape != it.shape || d.params[k as usize].name != format!("{name}.mass-density") || d.g.depends_on(mass, |x| x == Var::T) {
        return None;
    }
    let given: Vec<(usize, f64)> = match attrs.iter().find(|(a, _)| a == "mass-params") {
        None => Vec::new(),
        Some((_, Value::Data(g))) => {
            let pairs = g.value().as_object()?.iter().map(|(n, x)| Some((d.params.iter().position(|p| p.name == *n).or_else(|| d.param_index(n))?, x.as_f64()?)));
            pairs.collect::<Option<_>>()?
        }
        Some(_) => return None,
    };
    let follows = d.params_read(&[mass]);
    let ranged = |p: usize| v.ctx.p_spans.get(p as u32).is_some();
    if follows.iter().any(|&p| ranged(p)) {
        return None;
    }
    for p in d.params_read(&[it.shape]).into_iter().filter(|p| !follows.contains(p) && !d.solves.iter().any(|s| s.owns.contains(p))) {
        let published = given.iter().rev().find(|g| g.0 == p).map_or(d.params[p].default, |g| g.1);
        if v.ctx.params[p] != published || ranged(p) {
            return None;
        }
    }
    let m = d.scalar(mass, &v.ctx);
    (m.is_finite() && m > 0.0).then_some(m)
}

/// The params each node depends on (`Graph::params_depended_on`): a node is walked once
/// however many params are asked of it. A node, once made, never changes, so what is
/// known of it holds as the graph grows.
#[derive(Default)]
pub(super) struct ParamDeps(RefCell<HashMap<NodeId, Rc<[u32]>>>);

impl ParamDeps {
    fn of(&self, g: &Graph, n: NodeId) -> Rc<[u32]> {
        if let Some(ks) = self.0.borrow().get(&n) {
            return ks.clone();
        }
        let ks: Rc<[u32]> = g.params_depended_on(n).into();
        self.0.borrow_mut().insert(n, ks.clone());
        ks
    }

    /// `g.depends_on(n, |x| x == Var::Param(k))`.
    pub(super) fn reads(&self, g: &Graph, n: NodeId, k: u32) -> bool {
        self.of(g, n).binary_search(&k).is_ok()
    }

    /// `g.depends_on(n, |x| matches!(x, Var::Param(k) if of(k)))`.
    pub(super) fn reads_any(&self, g: &Graph, n: NodeId, of: impl Fn(u32) -> bool) -> bool {
        self.of(g, n).iter().any(|&k| of(k))
    }
}

pub(super) fn depends_param(d: &Doc, deps: &ParamDeps, n: NodeId, param: usize) -> bool {
    deps.reads(&d.g, n, param as u32) || d.solves_read(&[n]).iter().any(|&i| d.solves[i].reads.contains(&param))
}

// Rejects stationary points (`100 + e^2` at e = 0), kinks and Ink's domain clamps (sqrt/ln/div/abs/pow
// evaluate to 0 off-domain), and atan2's branch cut on the negative x-axis.
pub(super) fn carried_length_invariant(v: &mut ModelView, deps: &ParamDeps, len: NodeId, param: usize, driven_params: &[u32]) -> bool {
    use ink_core::eval::{Ctx, eval_interval_scope};
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::interval::I;
    use ink_core::tape::Tape;

    if !depends_param(&v.doc, deps, len, param) {
        return true;
    }
    if !v.doc.solves_read(&[len]).is_empty() {
        return false;
    }
    let e = Var::Param(param as u32);
    let Some(&e0) = v.ctx.params.get(param) else { return false };
    if !e0.is_finite() {
        return false;
    }
    let reach = v.doc.g.reachable(&[len]);
    let mut dep: HashMap<NodeId, bool> = HashMap::with_capacity(reach.len());
    let mut positive: Vec<NodeId> = Vec::new();
    let mut nonzero: Vec<NodeId> = Vec::new();
    let mut atan2_args: Vec<(NodeId, NodeId)> = Vec::new();
    for &id in &reach {
        let node = v.doc.g.nodes[id as usize];
        let d = match node {
            Node::Var(var) => var == e,
            _ => {
                let (ch, k) = node.children();
                ch[..k].iter().any(|c| dep.get(c).copied().unwrap_or(false))
            }
        };
        dep.insert(id, d);
        if !d {
            continue;
        }
        match node {
            Node::Select(..)
            | Node::Bin(BinOp::Min | BinOp::Max | BinOp::Emax, _, _)
            | Node::Un(UnOp::Floor, _)
            | Node::Grid(..)
            | Node::Read(..)
            | Node::Within(..)
            | Node::CornerReach(..) => return false,
            Node::Un(UnOp::Abs, a) => nonzero.push(a),
            Node::Un(UnOp::Sqrt | UnOp::Ln, a) => positive.push(a),
            Node::Bin(BinOp::Div, _, b) if dep.get(&b).copied().unwrap_or(false) => nonzero.push(b),
            Node::Bin(BinOp::Atan2, y, x) => atan2_args.push((y, x)),
            Node::Bin(BinOp::Pow, a, b) => {
                let nonneg_int = !dep.get(&b).copied().unwrap_or(false) && v.doc.g.as_const(b).is_some_and(|p| p >= 0.0 && p.fract() == 0.0);
                if !nonneg_int {
                    positive.push(a);
                }
            }
            _ => {}
        }
    }
    let h = 1e-3 * (1.0 + e0.abs());
    let mut base = v.ctx.clone();
    if let Some((t0, t1)) = v.doc.t_span {
        if !base.t.is_finite() {
            return false;
        }
        let (lo, hi) = match base.t_span {
            Some((a, b)) => (a.min(t0).min(base.t), b.max(t1).max(base.t)),
            None => (t0.min(base.t), t1.max(base.t)),
        };
        if !(lo.is_finite() && hi.is_finite() && lo <= hi) {
            return false;
        }
        base.t_span = Some((lo, hi));
        base.t = 0.5 * (lo + hi);
    } else if base.t_span.is_none_or(|(a, b)| a == b) && v.doc.g.depends_on(len, |x| x == Var::T) {
        if !base.t.is_finite() {
            return false;
        }
        let ht = 1e-3 * (1.0 + base.t.abs());
        base.t_span = Some((base.t - ht, base.t + ht));
    }
    for &(k, span) in &v.doc.ranged {
        if k != param && base.p_spans.get(k as u32).is_none() && deps.reads(&v.doc.g, len, k as u32) {
            if !(span.0.is_finite() && span.1.is_finite()) {
                return false;
            }
            base = base.with_band(k as u32, span);
        }
    }
    for (k, p) in v.doc.params.iter().enumerate() {
        if k != param && p.tol.is_some() && base.p_spans.get(k as u32).is_none() && deps.reads(&v.doc.g, len, k as u32) {
            let Some(&val) = base.params.get(k) else { return false };
            let Some(span) = p.band(val) else { return false };
            base = base.with_band(k as u32, span);
        }
    }
    for &(k, allow) in &v.doc.allowances {
        if k != param && allow > 0.0 && base.p_spans.get(k as u32).is_none() && deps.reads(&v.doc.g, len, k as u32) {
            if !allow.is_finite() {
                return false;
            }
            base = base.with_band(k as u32, (-allow, allow));
        }
    }
    for &dp in driven_params {
        if dp as usize != param && base.p_spans.get(dp).is_none() && deps.reads(&v.doc.g, len, dp) {
            let Some(&d0) = base.params.get(dp as usize) else { return false };
            if !d0.is_finite() {
                return false;
            }
            let hd = 1e-3 * (1.0 + d0.abs());
            base = base.with_band(dp, (d0 - hd, d0 + hd));
        }
    }
    let band = base.with_band(param as u32, (e0 - h, e0 + h));
    let iv_of = |g: &Graph, n: NodeId, ctx: &Ctx| eval_interval_scope(&Tape::new(g, n), ctx, [I::point(0.0); 3], None);
    let finite = |iv: I| iv.lo.is_finite() && iv.hi.is_finite();
    let len_iv = iv_of(&v.doc.g, len, &band);
    if !finite(len_iv) {
        return false;
    }
    if positive.iter().any(|&a| {
        let iv = iv_of(&v.doc.g, a, &band);
        !(finite(iv) && iv.lo > 0.0)
    }) {
        return false;
    }
    if nonzero.iter().any(|&a| {
        let iv = iv_of(&v.doc.g, a, &band);
        !(finite(iv) && (iv.lo > 0.0 || iv.hi < 0.0))
    }) {
        return false;
    }
    if atan2_args.iter().any(|&(y, x)| {
        let (iy, ix) = (iv_of(&v.doc.g, y, &band), iv_of(&v.doc.g, x, &band));
        !(finite(iy) && finite(ix)) || (ix.lo <= 0.0 && iy.lo <= 0.0 && iy.hi >= 0.0)
    }) {
        return false;
    }
    let dl = v.doc.g.diff(len, e);
    if v.doc.g.constant_value(dl) == Some(0.0) {
        return true;
    }
    let d2l = v.doc.g.diff(dl, e);
    let tape_dl = Tape::new(&v.doc.g, dl);
    let tape_d2l = Tape::new(&v.doc.g, d2l);
    let len_scale = 1.0 + len_iv.lo.abs().max(len_iv.hi.abs());
    let tol_d1 = ROUNDING * len_scale;
    let tol_d2 = 1e-6 * len_scale;
    let tight_zero = |iv: I, tol: f64| finite(iv) && iv.lo <= 0.0 && iv.hi >= 0.0 && iv.lo.abs().max(iv.hi.abs()) <= tol;
    let check_zero = |ctx: &Ctx| -> bool {
        let d1 = eval_interval_scope(&tape_dl, ctx, [I::point(0.0); 3], None);
        if !tight_zero(d1, tol_d1) {
            return false;
        }
        let d2 = eval_interval_scope(&tape_d2l, ctx, [I::point(0.0); 3], None);
        tight_zero(d2, tol_d2)
    };
    // Also at asymmetric points, so tiny higher-order terms cannot slip through the band's enclosure.
    if !check_zero(&band) {
        return false;
    }
    for &off in &[0.0, 0.37 * h, -0.73 * h, h, -h] {
        let e_pt = e0 + off;
        let pt = base.with_band(param as u32, (e_pt, e_pt));
        if !check_zero(&pt) {
            return false;
        }
    }
    true
}

pub(super) fn left_out(label: &str, mass: Option<f64>) -> String {
    match mass {
        Some(m) => format!("{label} ({m:.4} g)"),
        None => format!("{label} (no mass)"),
    }
}
