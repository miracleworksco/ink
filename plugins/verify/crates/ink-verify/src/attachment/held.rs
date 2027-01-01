//! Whether a part that nothing ties to another still cannot leave it, for what stands in its way: a ring in its groove, a
//! bearing between a shoulder and that ring, a shaft between two of them.
//!
//! Moved a little one way, a part pushes what it runs into, that pushes what it runs into, and all of them go
//! together. It cannot leave the ones that go with it whichever way it is moved. So two loose parts
//! that hold only each other are not held, nor is one held by what is loose itself.
//!
//! Only one straight move of all of them at once is looked for: a bayonet's turn, or a lid slid from under a lip and then
//! lifted, is not seen, and is told.
use super::field;
use crate::rigid::RigidTransform;
use crate::scene::AssemblyScene;
use crate::types::Aabb;
use ink::v3::{add, direction as unit, dot, scale};
use ink_core::V3;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::Mutex;

/// How far each is moved, mm: play of more than this is a way out.
pub(super) const MOVED_MM: f64 = 1.0;
/// How much deeper into the other than where it stood a point of one goes where it pushes, mm: a small ring's groove is
/// some six times as deep (DIN 471, 0.25 mm on a 12 mm shaft).
const PUSHES_MM: f64 = 0.04;
/// The points taken on each part's surface.
const POINTS: usize = 1024;
/// How many of the ways tried are followed along what is in them, and how many turns each is given to get nearer out.
const FOLLOWED: usize = 8;
const TURNS: usize = 3;

/// The points of one part that a move may bring into another, and how deep in it each stands, as placed.
type Near = Vec<(V3, f64)>;
/// A part, the other, and the way it is moved, in ten thousandths.
type Push = (usize, usize, [i32; 3]);

pub(super) struct Held<'a> {
    scene: &'a AssemblyScene,
    /// Each part's group, tied into one body.
    groups: &'a [usize],
    members: FxHashMap<usize, Vec<usize>>,
    /// By part and the other it may run into.
    near: FxHashMap<(usize, usize), Near>,
    /// Each part with those it may run into, or that may run into it.
    beside: Vec<Vec<(usize, usize)>>,
    /// What was found of a part moved a way beside another: most of a machine stands along the same few ways.
    known: Mutex<FxHashMap<Push, bool>>,
}

impl<'a> Held<'a> {
    pub(super) fn new(scene: &'a AssemblyScene, groups: &'a [usize]) -> Self {
        let mut members: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
        groups.iter().enumerate().for_each(|(k, &g)| members.entry(g).or_default().push(k));
        let points: Vec<Vec<V3>> = scene.shapes.par_iter().map(|s| crate::wall::surface_points(s, &scene.ctx, POINTS)).collect();
        let (parts, n) = (&scene.parts, scene.parts.len());
        // (What bends stops nothing: a belt, a wire, a chain's links.)
        let bends = |i: usize| parts[i].flexible_cable || parts[i].link_of.is_some();
        let pairs = (0..n * n).into_par_iter().map(|k| (k / n, k % n)).filter(|&(i, j)| groups[i] != groups[j] && !bends(i) && !bends(j));
        let near = pairs.filter_map(|(i, j)| {
            let b = &parts[j].world_aabb;
            let about = Aabb::new(b.lo.map(|x| x - MOVED_MM), b.hi.map(|x| x + MOVED_MM));
            parts[i].world_aabb.intersect(&about)?;
            let within = |p: &V3| (0..3).all(|k| about.lo[k] <= p[k] && p[k] <= about.hi[k]);
            let near: Near = points[parts[i].shape_id]
                .iter()
                .map(|&p| parts[i].pose.apply_point(p))
                .filter(within)
                .map(|p| (p, field(scene, j, p)))
                .filter(|&(_, f)| f <= MOVED_MM)
                .map(|(p, f)| (p, f.min(0.0)))
                .collect();
            (!near.is_empty()).then_some(((i, j), near))
        });
        let mut near: FxHashMap<(usize, usize), Near> = near.collect();
        // Two drawn one inside the other (a screw in a plain hole for its thread) tell nothing of what stops them.
        let inside: Vec<_> = near.iter().filter(|(_, near)| near.iter().any(|p| p.1 < -PUSHES_MM)).map(|(&(i, j), _)| [(i, j), (j, i)]).collect();
        inside.iter().flatten().for_each(|pair| drop(near.remove(pair)));
        let beside = (0..n).map(|i| (0..n).filter(|&j| near.contains_key(&(i, j)) || near.contains_key(&(j, i))).map(|j| (i, j)).collect()).collect();
        Self { scene, groups, members, near, beside, known: Mutex::default() }
    }

    /// The groups that `from` cannot leave, moved any way tried. None of them can leave another either: what one pushes
    /// pushes it back, and pushes on what it pushes.
    pub(super) fn by(&self, from: usize) -> Vec<usize> {
        let ways = self.ways(&[from]);
        let mut on: Option<Vec<usize>> = None;
        // (Most have a way out among the first few.)
        for ways in ways.chunks(8) {
            for pushed in ways.par_iter().map(|&d| self.pushed(from, d, on.as_deref())).collect::<Vec<_>>() {
                match &mut on {
                    Some(on) => on.retain(|g| pushed.contains(g)),
                    None => on = Some(pushed),
                }
            }
            if on.as_ref().is_some_and(Vec::is_empty) {
                return Vec::new();
            }
        }
        self.none_leaves(on.unwrap_or_default().into_iter().chain([from]).collect(), from)
    }

    /// Those of `all` that `from` cannot leave. What holds two of them each to a third holds them together, so one is
    /// asked of another beside it: most often what stops it.
    fn none_leaves(&self, mut all: Vec<usize>, from: usize) -> Vec<usize> {
        let mut held: Vec<[usize; 2]> = Vec::new();
        loop {
            // A tree of them from `from`, each by one it stands beside where there is one.
            let (mut tree, mut rest) = (vec![[from; 2]], all.iter().copied().filter(|&g| g != from).collect::<Vec<_>>());
            let beside = |a: usize, b: usize| self.members[&a].iter().flat_map(|i| &self.beside[*i]).any(|x| self.groups[x.1] == b);
            while !rest.is_empty() {
                let next = tree.iter().find_map(|&[_, a]| Some((a, rest.iter().position(|&b| beside(a, b))?)));
                let (a, k) = next.unwrap_or((from, 0));
                tree.push([a, rest.remove(k)]);
            }
            let ask: Vec<[usize; 2]> = tree.into_iter().skip(1).filter(|pair| !held.contains(pair)).collect();
            if ask.is_empty() {
                all.retain(|&g| g != from);
                return all;
            }
            for (pair, out) in ask.par_iter().map(|&[a, b]| ([a, b], self.way_out(a, b))).collect::<Vec<_>>() {
                match out {
                    // What goes with one leaves all that does not.
                    Some(out) => {
                        let goes = |g: usize| g == pair[0] || out.contains(&g);
                        all.retain(|&g| goes(g) == goes(from));
                    }
                    None => held.push(pair),
                }
            }
        }
    }

    /// The ways a part is commonly free: along the world's axes and those of `groups`, and halfway between, the axes first.
    fn ways(&self, groups: &[usize]) -> Vec<V3> {
        let mut ways: Vec<V3> = Vec::new();
        for n in 1..=3 {
            for p in std::iter::once(RigidTransform::IDENTITY).chain(groups.iter().map(|g| self.scene.parts[self.members[g][0]].pose)) {
                let all = (0..27).map(|k| [k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1].map(f64::from));
                for d in all.filter(|d| dot(*d, *d) == f64::from(n)).filter_map(unit).map(|d| p.apply_vec(d)) {
                    if ways.iter().all(|x| dot(*x, d) < 0.9999) {
                        ways.push(d);
                    }
                }
            }
        }
        ways
    }

    /// What goes with `from` on a way it leaves `held`. The ways least in its way are followed: each turned off the face
    /// of `held` that is met, until it runs along it, or out.
    fn way_out(&self, from: usize, held: usize) -> Option<Vec<usize>> {
        let mut tried = Vec::new();
        for ways in self.ways(&[from, held]).chunks(8) {
            for (d, met) in ways.par_iter().map(|&d| (d, self.leaves(from, d, held))).collect::<Vec<_>>() {
                match met {
                    Ok(pushed) => return Some(pushed),
                    Err(met) => tried.push((d, met)),
                }
            }
        }
        tried.sort_by(|a, b| a.1.0.total_cmp(&b.1.0));
        tried.truncate(FOLLOWED);
        tried.into_par_iter().find_map_first(|(mut d, (mut deep, mut face))| {
            // (Not out while it still gets nearer to: each face it is turned off may bring it onto another.)
            let (mut least, mut since) = (deep, 0);
            while since < TURNS {
                d = unit(add(d, scale(face, deep)))?;
                match self.leaves(from, d, held) {
                    Ok(pushed) => return Some(pushed),
                    Err(met) => (deep, face) = met,
                }
                since = if deep < 0.95 * least { 0 } else { since + 1 };
                least = least.min(deep);
            }
            None
        })
    }

    /// What goes with `from` moved along `d`, or how deep the first of them to run into `held` does, and the way that faces there.
    fn leaves(&self, from: usize, d: V3, held: usize) -> Result<Vec<usize>, (f64, V3)> {
        let (mut moved, mut next) = (vec![from], 0);
        while let Some(&g) = moved.get(next) {
            next += 1;
            let beside = || self.members[&g].iter().flat_map(|i| &self.beside[*i]);
            let met = beside().filter(|b| self.groups[b.1] == held).filter_map(|&(i, j)| self.deepest(i, j, d)).max_by(|a, b| a.0.total_cmp(&b.0));
            if let Some(met) = met {
                return Err(met);
            }
            for &(i, j) in beside() {
                if !moved.contains(&self.groups[j]) && self.groups[j] != held && self.pushes(i, j, d) {
                    moved.push(self.groups[j]);
                }
            }
        }
        moved.remove(0);
        Ok(moved)
    }

    /// The groups that go with `from` moved along `d`, pushed by it or by what it pushes, of `among` where that is all that is asked of.
    fn pushed(&self, from: usize, d: V3, among: Option<&[usize]>) -> Vec<usize> {
        let (mut moved, mut next) = (vec![from], 0);
        while let Some(&g) = moved.get(next) {
            next += 1;
            for &(i, j) in self.members[&g].iter().flat_map(|i| &self.beside[*i]) {
                if moved.contains(&self.groups[j]) || !self.pushes(i, j, d) {
                    continue;
                }
                moved.push(self.groups[j]);
                if among.is_some_and(|all| all.iter().all(|g| moved.contains(g))) {
                    return moved;
                }
            }
        }
        moved.remove(0);
        moved
    }

    /// Whether part `i` moved along `d` runs into part `j`: a point of one is seen to go into the other.
    fn pushes(&self, i: usize, j: usize, d: V3) -> bool {
        let key = (i, j, d.map(|x| (x * 1e4).round() as i32));
        if let Some(&known) = self.known.lock().unwrap().get(&key) {
            return known;
        }
        let met = self.goes_in(i, j, d).next().is_some();
        let mut known = self.known.lock().unwrap();
        known.insert(key, met);
        known.insert((j, i, key.2.map(|x| -x)), met);
        met
    }

    /// Where part `i` moved a millimetre along `d` runs into part `j` deepest: by how much, and the way `j` faces there.
    fn deepest(&self, i: usize, j: usize, d: V3) -> Option<(f64, V3)> {
        let (deep, p, j, way) = self.goes_in(i, j, d).max_by(|a, b| a.0.total_cmp(&b.0))?;
        let part = &self.scene.parts[j];
        let g = self.scene.shapes[part.shape_id].eval_world_grad(p, &part.pose, &self.scene.ctx);
        Some((deep, unit([g[1], g[2], g[3]].map(|x| x * way))?))
    }

    /// The points of either that go into the other as `i` is moved along `d`, half the way and all of it: by how much
    /// for a millimetre moved, where, into which, and whether that is `j` (1) or `i` (-1).
    fn goes_in(&self, i: usize, j: usize, d: V3) -> impl Iterator<Item = (f64, V3, usize, f64)> {
        // It is the same to move the other back.
        [(i, j, 1.0), (j, i, -1.0)].into_iter().flat_map(move |(i, j, way)| {
            let near = self.near.get(&(i, j)).into_iter().flatten();
            [0.5, 1.0].into_iter().flat_map(move |far| {
                let by = scale(d, way * far * MOVED_MM);
                near.clone().filter_map(move |&(p, rest)| {
                    let p = add(p, by);
                    let deep = rest - field(self.scene, j, p);
                    (deep > PUSHES_MM).then_some((deep / far, p, j, way))
                })
            })
        })
    }
}
