//! What a silhouette does not show and no hole callout covers: openings at an edge (`Notch`) and bosses
//! behind a wall (`Post`). Each is lettered by one leader and placed in its view's row of positions,
//! but only where that costs the sheet nothing it gave already. What is still missing is told.

use super::notes::{aim_out, boundary_candidates};
use super::{Composer, Placed, Precision};
use crate::features::{Hole, Notch, Post, grouped};
use crate::geom::*;
use ink_core::V3;

/// A feature the sheet does not size or place whole.
#[derive(Clone, Debug)]
pub struct Undimensioned {
    /// `opening`, `boss` or `pocket`.
    pub feature: &'static str,
    pub view: String,
    /// A point of the first of them, in the model.
    pub at: V3,
    /// An opening's width, a boss's diameter.
    pub size: f64,
    pub count: usize,
    pub missing: Vec<&'static str>,
    pub why: &'static str,
}

pub(super) struct Extra {
    pub(super) view: usize,
    feature: &'static str,
    at: V3,
    size: f64,
    /// How it is lettered; nothing where it has no one size.
    lines: Vec<String>,
    /// Where a leader may meet it: anywhere on a rim, or at one of these.
    rim: Option<(P, f64)>,
    tips: Vec<P>,
    /// What its view's row of positions is to give, on the view's lower edges where that is nothing.
    pub(super) place: Option<P>,
    /// An opening's faces, each an axis of the model and a place along it: its walls, then its floors.
    faces: Vec<(usize, f64)>,
    missing: Vec<&'static str>,
    why: &'static str,
}

/// Most like features led to one by one.
const MOST_LED: usize = 8;
pub(super) const NO_ROOM: &str = "no clear room on this sheet";

/// The extras of a part's three views: openings first, which matter more where room is short.
pub(super) fn extras(views: &[Placed], called: &[(String, Hole)], precision: &Precision, ext: f64) -> Vec<Extra> {
    let tol = 1e-3 * ext;
    let mut out: Vec<Extra> = Vec::new();
    let mut boxes: Vec<(usize, V3, V3)> = Vec::new();
    let mut notches: Vec<(usize, &Notch)> = views.iter().enumerate().flat_map(|(view, v)| v.view.notches.iter().map(move |n| (view, n))).collect();
    // By the view that sizes it whole, where one does.
    notches.sort_by_key(|n| !n.1.square);
    for (view, n) in notches {
        let v = &views[view];
        let cam = v.view.cam;
        let u = n.across();
        let corner = |f: f64, p: P, t: f64| cam.point(add(p, mul(u, f * n.width)), t);
        let (a, b) = (corner(-0.5, n.floor, n.span.0), corner(0.5, n.mouth, n.span.1));
        let (lo, hi): (V3, V3) = (std::array::from_fn(|k| a[k].min(b[k])), std::array::from_fn(|k| a[k].max(b[k])));
        let turned = u[0].abs().max(u[1].abs()) < 1.0 - 1e-6;
        // The model's axis a way of the view runs along.
        let axis = |way: P| {
            let w = sub3(cam.point(way, 0.0), cam.point([0.0; 2], 0.0));
            (0..3).max_by(|&i, &j| w[i].abs().total_cmp(&w[j].abs())).unwrap()
        };
        let (across, along) = (axis(u), axis(perp(u)));
        // One open on two sides is seen from both, but for a chamfer at either mouth.
        let same = |k: usize, l: V3, h: V3| {
            if k == across { (l[k] - lo[k]).abs().max((h[k] - hi[k]).abs()) <= tol } else { h[k].min(hi[k]) - l[k].max(lo[k]) > 0.5 * (h[k] - l[k]).max(hi[k] - lo[k]) }
        };
        if !turned && boxes.iter().any(|&(k, l, h)| k == across && (0..3).all(|j| same(j, l, h))) {
            continue;
        }
        boxes.push((across, lo, hi));
        let reach = if n.near && n.far { " THRU".to_string() } else { format!(" \u{21a7}{}", precision.size(n.span.1 - n.span.0)) };
        let mut lines = vec![format!("{} \u{d7} {} NOTCH{reach}", precision.size(n.width), precision.size(n.depth()))];
        if !n.near {
            lines.push("FAR SIDE".into());
        }
        let mut faces = vec![(across, lo[across]), (across, hi[across]), (along, cam.point(n.floor, 0.0)[along])];
        if n.near != n.far {
            let deep = 3 - across - along;
            faces.push((deep, cam.point([0.0; 2], if n.near { n.span.1 } else { n.span.0 })[deep]));
        }
        let k = usize::from(u[1].abs() > 0.5);
        let mut place = v.view.lo;
        place[k] = n.walls()[0][k].min(n.walls()[1][k]);
        let mut extra = Extra::new(view, "opening", cam.point(n.centre(), 0.5 * (n.span.0 + n.span.1)), n.width, (!turned).then_some(place));
        extra.tips = [&[n.floor][..], &n.walls()[..]].concat();
        extra.faces = if turned { Vec::new() } else { faces };
        if n.square {
            extra.lines = lines;
        } else {
            extra.lacks("depth", "its floor or its mouth is not square to its walls");
        }
        if turned {
            extra.lacks("position", "it is turned to the views");
        }
        out.push(extra);
    }
    // A cavity an opening breaks into is called out with the rest: only its place is wanted here.
    for (view, v) in views.iter().enumerate() {
        out.extend(v.view.pockets.iter().filter(|p| p.broken).map(|p| Extra::new(view, "pocket", v.view.cam.point(p.centre, p.span.0), p.width, Some(p.centre))));
    }
    for (view, v) in views.iter().enumerate() {
        let hidden = |p: &Post| !seen(p, v, views);
        for p in &v.view.posts {
            // Like posts are lettered together: all of them where one is hidden, or where a side view
            // would give their heights without saying which is which.
            let alike = |o: &&Post| o.far == p.far && precision.same_diameter(2.0 * o.r, 2.0 * p.r);
            let same = |o: &Post| o.height.zip(p.height).map_or(o.height.is_none() == p.height.is_none(), |(a, b)| precision.same(a, b));
            if !v.view.posts.iter().filter(alike).any(|o| if same(o) { hidden(o) } else { o.height.is_some() && p.height.is_some() }) {
                continue;
            }
            // One about a hole stands where the hole does.
            let about = called.iter().any(|(on, h)| *on == v.name && h.at.iter().any(|q| dist(*q, p.c) <= 1e-4 * ext));
            let mut extra = Extra::new(view, "boss", v.view.cam.point(p.c, p.span.0), 2.0 * p.r, (!about).then_some(p.c));
            extra.rim = Some((p.c, p.r));
            if let Some(h) = p.height {
                extra.lines.push(format!("\u{d8}{} BOSS {} HIGH", precision.diameter(2.0 * p.r), precision.size(h)));
                extra.lines.extend(p.far.then(|| "FAR SIDE".into()));
            } else {
                extra.lacks("height", "it tapers, is undercut, or has no flat end and floor to measure between");
            }
            out.push(extra);
        }
    }
    out
}

fn sub3(a: V3, b: V3) -> V3 {
    std::array::from_fn(|k| a[k] - b[k])
}

/// Whether a side view draws both sides of a post's wall, where `dimension_steps` sizes it. What is
/// seen of one only through an opening is no silhouette of it.
fn seen(p: &Post, v: &Placed, views: &[Placed]) -> bool {
    // Just under its rim, for its wall may lean from there.
    let down = if p.height.is_some() { 0.1 } else { 0.02 };
    let rim = v.view.cam.point(p.c, p.span.0 + down * (p.span.1 - p.span.0));
    views.iter().filter(|side| side.name != v.name).any(|side| {
        let (c, d) = (side.view.cam.project(rim).0, side.view.cam.project(v.view.cam.d).0);
        [-p.r, p.r].iter().all(|r| {
            let at = add(c, mul(perp(d), *r));
            let through = |n: &Notch| dot(sub(at, n.centre()), n.across()).abs() <= 0.5 * n.width && dot(sub(at, n.centre()), perp(n.across())).abs() <= 0.5 * n.depth();
            !side.view.notches.iter().any(through) && side.view.curves.iter().any(|k| k.visible && matches!(k.prim, Prim::Line { .. }) && k.prim.distance(at) <= 0.05)
        })
    })
}

impl Extra {
    fn new(view: usize, feature: &'static str, at: V3, size: f64, place: Option<P>) -> Extra {
        Extra { view, feature, at, size, place, lines: Vec::new(), rim: None, tips: Vec::new(), faces: Vec::new(), missing: Vec::new(), why: NO_ROOM }
    }

    pub(super) fn lacks(&mut self, what: &'static str, why: &'static str) {
        if !self.missing.contains(&what) {
            self.missing.push(what);
            self.why = why;
        }
    }

    /// Whether its callout and its place in the row say where a step at `x` along the axis `k` is.
    pub(super) fn covers(&self, k: usize, x: f64) -> bool {
        self.faces.iter().any(|f| f.0 == k && (f.1 - x).abs() <= 0.08)
    }

    /// Whether the silhouette shows either of its walls, and so may place it.
    pub(super) fn stepped(&self, steps: &[(usize, f64)]) -> bool {
        steps.iter().any(|&(k, x)| self.faces.iter().take(2).any(|f| f.0 == k && (f.1 - x).abs() <= 0.08))
    }

    /// Its walls along its view's `axis`, in a row of positions that has it: no step is left there.
    pub(super) fn walls(&self, axis: usize) -> impl Iterator<Item = f64> + '_ {
        self.tips.iter().skip(1).map(move |p| p[axis]).filter(move |_| (self.tips[1][axis] - self.tips[2][axis]).abs() > 1e-6)
    }

    fn gives(&self, given: &[(usize, f64, f64)]) -> Vec<bool> {
        self.faces.iter().map(|&(k, x)| given.iter().any(|g| g.0 == k && ((g.1 - x).abs() <= 0.02 || (g.2 - x).abs() <= 0.02))).collect()
    }

    /// Whether the silhouette's dimensions `given` place an opening.
    pub(super) fn is_placed(&self, given: &[(usize, f64, f64)]) -> bool {
        self.gives(given).iter().take(2).any(|g| *g)
    }

    /// Take what the silhouette's dimensions `given` say of an opening left to them.
    pub(super) fn given(&mut self, given: &[(usize, f64, f64)]) {
        let gives = self.gives(given);
        if gives.iter().all(|g| *g) {
            self.lines.clear();
            self.missing.clear();
        } else if gives[..2] == [false, false] {
            self.lacks("position", NO_ROOM);
        } else if gives[..2] == [true, true] && !self.lines.is_empty() {
            // Its width is given by its walls: here it is a reference.
            let (width, rest) = self.lines[0].split_once(' ').unwrap();
            self.lines[0] = format!("({width}) {rest}");
        }
    }
}

impl Composer {
    /// Letter each extra, like ones by one leader: last, where it moves nothing else.
    pub(super) fn extra_callouts(&mut self, views: &[Placed], extras: &mut [Extra]) {
        for e in extras.iter() {
            self.rims.extend(e.rim.map(|(c, r)| (views[e.view].at(c), r * views[e.view].scale)));
        }
        let lettered: Vec<usize> = (0..extras.len()).filter(|&i| !extras[i].lines.is_empty()).collect();
        let like = |a: &Extra, b: &Extra| (a.view, a.feature) == (b.view, b.feature) && self.precision.same(a.size, b.size);
        let groups = grouped(lettered.iter().copied(), |&a, &b| like(&extras[a], &extras[b]) && extras[a].lines == extras[b].lines);
        // One leader for several does not say which they are, where others as wide differ.
        let rival = |g: &[usize]| lettered.iter().any(|&i| like(&extras[i], &extras[g[0]]) && extras[i].lines != extras[g[0]].lines);
        let (apart, together): (Vec<_>, Vec<_>) = groups.into_iter().partition(|g| g.len() > 1 && rival(g));
        let (each, crowd): (Vec<_>, Vec<_>) = apart.into_iter().partition(|g| g.len() <= MOST_LED);
        crowd.into_iter().flatten().for_each(|i| extras[i].lacks("size", "too many differ from others as wide to lead to each"));
        for group in together.into_iter().chain(each.into_iter().flatten().map(|i| vec![i])) {
            let first = &extras[group[0]];
            let v = &views[first.view];
            let mut lines = first.lines.clone();
            if group.len() > 1 {
                lines[0] = format!("{}\u{d7} {}", group.len(), lines[0]);
            }
            let drawn = |p: P| v.view.curves.iter().any(|k| k.prim.to_sheet(v.scale, v.origin).distance(p) <= 1e-3);
            let mut candidates: Vec<(P, Box<dyn Fn(P) -> Option<P>>)> = Vec::new();
            for i in boundary_candidates(&group, v.rect(), |&i| extras[i].rim.map_or_else(|| v.at(extras[i].tips[0]), |r| v.at(r.0))) {
                let e = &extras[group[i]];
                if let Some((c, r)) = e.rim {
                    let (at, r) = (v.at(c), r * v.scale);
                    candidates.push((aim_out(v.rect(), at), Box::new(move |way| Some(add(at, mul(way, r))).filter(|p| drawn(*p)))));
                }
                for tip in e.tips.iter().map(|t| v.at(*t)).filter(|t| drawn(*t)) {
                    candidates.push((aim_out(v.rect(), tip), Box::new(move |_| Some(tip))));
                }
            }
            if candidates.is_empty() || self.lead_out_many(&candidates, &lines).is_err() {
                for i in group {
                    let e = &mut extras[i];
                    e.lacks(if e.feature == "boss" { "diameter and height" } else { "size" }, NO_ROOM);
                }
            }
        }
    }
}

/// What the sheet still does not give, like ones together.
pub(super) fn undimensioned(views: &[Placed], extras: Vec<Extra>) -> Vec<Undimensioned> {
    let told = extras.into_iter().filter(|e| !e.missing.is_empty());
    let groups = grouped(told, |a, b| (a.view, a.feature, a.why, &a.missing) == (b.view, b.feature, b.why, &b.missing) && (a.size - b.size).abs() < 5e-3);
    groups
        .into_iter()
        .map(|g| Undimensioned {
            feature: g[0].feature,
            view: views[g[0].view].name.clone(),
            at: g[0].at,
            size: g[0].size,
            count: g.len(),
            missing: g[0].missing.clone(),
            why: g[0].why,
        })
        .collect()
}
