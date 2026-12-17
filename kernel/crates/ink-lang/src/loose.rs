use crate::claims::{self, ClaimOptions, Status};
use crate::view::ModelView;
use crate::{Claim, InkError, Item};
use ink_core::V3;
use ink_core::interval::add_up;
use ink_core::tape::Tape;
use ink_kernel::query::{self, Verdict};
use ink_kernel::rigid::Rigid;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// mm: a running fit's clearance is less; a part left where a standoff held it, more.
pub const GAP: f64 = 1.0;

/// The groups of `items` that nothing outside the group comes within `gap` of and no relation or joint joins, all but the
/// largest. None where the time limit passed first: what it found then is no answer.
///
/// Sound: a part is named only where its box, or a `Clearance` claim held to `gap / 4`, proves it `gap` from every part
/// of another group. A part with no proven box (unbounded, refused, measured) joins whatever it may touch.
/// Boxes grown by `gap / 2` (rounded out) sweep for the pairs to ask, so the cost goes with the parts that come near each
/// other, not with the square of the parts. Then two passes: a short search for two points closer than `gap`, on all
/// cores and in the pair's own frame as interfere asks it (so copies of a sub-assembly ask once), joins the pairs that
/// touch (a witness can only join, never name, a part) once its two points, carried back to the world, are confirmed
/// inside the parts as placed (rounded outward) and within `gap` of each other there: a shared frame rounds, so its
/// answer alone is not the world's. The claim is asked only of the pairs still split after it, so a design held
/// together asks few. Known boxes go first, deepest overlap first, and a part with no box is asked of the groups those
/// leave, not of every part.
pub fn loose(v: &mut ModelView, items: &[Item], relations: &[(String, String)], gap: f64) -> Result<Option<Vec<Vec<String>>>, InkError> {
    use ink_kernel::stop::reached;
    v.scope_question()?;
    if reached() {
        return Ok(None);
    }
    let n = items.len();
    let mut groups = Groups((0..n).collect());
    for (a, b) in relations.iter().chain(&joints(items)) {
        groups.tie(items, a, b);
    }
    let certified = v.certified();
    let mut reads_inexact: HashMap<u32, bool> = HashMap::new();
    let unproven: Vec<bool> = items
        .iter()
        .map(|it| {
            let reads = v.doc.placed_reads(std::slice::from_ref(it));
            v.refusal(&reads).is_some() || reads.iter().any(|&f| *reads_inexact.entry(f).or_insert_with(|| v.doc.inexact(&[f], &certified).any()))
        })
        .collect();
    let fields: Vec<u32> = items.iter().map(|it| v.doc.placed_field(it)).collect();
    let mut shapes: Vec<u32> = (0..n).filter(|&i| !unproven[i]).map(|i| items[i].instance.as_ref().and_then(|(body, _)| v.doc.body(body)).map_or(fields[i], |b| b.shape)).collect();
    shapes.sort_unstable();
    shapes.dedup();
    v.bounds_all(&shapes);
    let (mut boxes, mut whole): (Vec<Option<Bounds>>, Vec<bool>) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        if reached() {
            return Ok(None);
        }
        let (b, w) = if unproven[i] { (None, false) } else { v.item_bounds_checked(&items[i]).unwrap_or((None, false)) };
        boxes.push(b);
        whole.push(w);
    }
    let half = gap / 2.0;
    let grown = |(lo, hi, e): Bounds| (lo.map(|x| -add_up(-x, half)), hi.map(|x| add_up(x, half)), e);
    let bounds: Vec<Option<Bounds>> = boxes.iter().map(|b| b.map(grown)).collect();
    if reached() {
        return Ok(None);
    }
    let Some((mut near, _, _)) = crate::pairs::candidate_pairs(&bounds, &whole, &[], &[]) else { return Ok(None) };
    let overlap = |(i, j): (usize, usize)| match (bounds[i], bounds[j]) {
        (Some(a), Some(b)) if whole[i] && whole[j] => (0..3).map(|k| a.1[k].min(b.1[k]) - a.0[k].max(b.0[k])).fold(f64::INFINITY, f64::min),
        _ => f64::NEG_INFINITY,
    };
    near.sort_by(|&p, &q| overlap(q).total_cmp(&overlap(p)));
    let finest = gap / 16.0;
    let mut tapes: HashMap<u32, Arc<Tape>> = HashMap::new();
    let mut touched: HashMap<(u32, u32), Option<(V3, V3)>> = HashMap::new();
    for chunk in near.chunks(4 * rayon::current_num_threads()) {
        if reached() {
            return Ok(None);
        }
        let mut asked: Vec<((usize, usize), (u32, u32), Option<Rigid>)> = Vec::new();
        let mut questions: Vec<((u32, u32), (V3, V3))> = Vec::new();
        for &(i, j) in chunk.iter().filter(|&&(i, j)| whole[i] && whole[j]) {
            if groups.find(i) == groups.find(j) {
                continue;
            }
            let ((fa, (alo, ahi, _)), (fb, (blo, bhi, _)), to_world) = match crate::pairs::framed(v, &items[i], &items[j], &[], gap / 4.0) {
                Some(fr) => (fr.items[0], fr.items[1], Some(fr.at)),
                None => ((fields[i], boxes[i].unwrap()), (fields[j], boxes[j].unwrap()), None),
            };
            asked.push(((i, j), (fa, fb), to_world));
            if touched.contains_key(&(fa, fb)) || questions.iter().any(|(q, _)| *q == (fa, fb)) {
                continue;
            }
            let lo: V3 = std::array::from_fn(|k| blo[k].max((alo[k] - gap).next_down()));
            let hi: V3 = std::array::from_fn(|k| bhi[k].min((ahi[k] + gap).next_up()));
            match (0..3).all(|k| lo[k] <= hi[k]) {
                true => questions.push(((fa, fb), (lo, hi))),
                false => _ = touched.insert((fa, fb), None),
            }
        }
        let mut new: Vec<u32> = questions.iter().flat_map(|((fa, fb), _)| [*fa, *fb]).filter(|f| !tapes.contains_key(f)).collect();
        new.sort_unstable();
        new.dedup();
        let g = &v.doc.g;
        tapes.extend(new.par_iter().map(|&f| (f, Arc::new(Tape::new(g, f)))).collect::<Vec<_>>());
        let (ctx, local) = (&v.ctx, &tapes);
        let found: Vec<Option<(V3, V3)>> = questions
            .par_iter()
            .map(|&((fa, fb), (lo, hi))| {
                let way = query::Way { grown: local[&fa].clone(), covered: local[&fb].clone(), lo, hi, swapped: false };
                match query::clearance(&[way], ctx, gap, finest, WITNESS_BOXES) {
                    (Verdict::Disproven { .. }, pair, _) => pair,
                    _ => None,
                }
            })
            .collect();
        touched.extend(questions.into_iter().map(|(q, _)| q).zip(found));
        let seen: Vec<((usize, usize), (V3, V3))> = asked
            .into_iter()
            .filter_map(|(ij, q, to_world)| {
                let (x, y) = touched[&q]?;
                let world = |c: V3| to_world.map_or(c, |r| r.apply(c));
                Some((ij, (world(x), world(y))))
            })
            .collect();
        let mut new: Vec<u32> = seen.iter().flat_map(|&((i, j), _)| [fields[i], fields[j]]).filter(|f| !tapes.contains_key(f)).collect();
        new.sort_unstable();
        new.dedup();
        tapes.extend(new.par_iter().map(|&f| (f, Arc::new(Tape::new(g, f)))).collect::<Vec<_>>());
        let (ctx, placed) = (&v.ctx, &tapes);
        let inside = |i: usize, p: V3| query::confirm_inside(&placed[&fields[i]], ctx, p, boxes[i].map_or(1.0, |(lo, hi, _)| query::max_extent(lo, hi)));
        let held: Vec<bool> = seen
            .par_iter()
            .map(|&((i, j), (x, y))| [(x, y), (y, x)].into_iter().any(|(x, y)| inside(i, x).zip(inside(j, y)).is_some_and(|(x, y)| query::distance_up(x, y) <= gap)))
            .collect();
        for (((i, j), _), held) in seen.into_iter().zip(held) {
            if held {
                groups.join(i, j);
            }
        }
    }
    drop(tapes);
    let opts = ClaimOptions { accuracy: Some(gap / 4.0), ..Default::default() };
    for (i, j) in near {
        if reached() {
            return Ok(None);
        }
        if groups.find(i) == groups.find(j) {
            continue;
        }
        let apart = !unproven[i]
            && !unproven[j]
            && (whole[i] || whole[j])
            && claims::check(v, Claim::Clearance(fields[i], fields[j], gap), None, opts).is_ok_and(|c| c.status == Status::Holds && c.accuracy.is_some() && !c.unbounded);
        if !apart {
            groups.join(i, j);
        }
    }
    let mut by: Vec<Vec<usize>> = Vec::new();
    let mut at: HashMap<usize, usize> = HashMap::new();
    for i in (0..n).filter(|&i| !whole[i] || bounds[i].is_some()) {
        let k = *at.entry(groups.find(i)).or_insert_with(|| {
            by.push(Vec::new());
            by.len() - 1
        });
        by[k].push(i);
    }
    by.sort_by_key(|g| std::cmp::Reverse(g.len()));
    Ok(Some(by.into_iter().skip(1).map(|g| g.into_iter().map(|i| items[i].label.clone()).collect()).collect()))
}

/// Fast, zero-SDF-evaluation bounding-box connectivity check for `ink check`.
///
/// Sound (zero false positives): a part is only placed in a disconnected group when its proven
/// world AABB is separated by more than `gap` mm from every part outside its group and no declared
/// contact/relation or joint ties them. Any unbounded/unproven item conservatively joins what it
/// might touch. Returns all components except the largest (empty when everything is connected).
pub fn box_disconnected(v: &mut ModelView, items: &[Item], relations: &[(String, String)], gap: f64) -> Vec<Vec<String>> {
    let n = items.len();
    if n < 2 {
        return Vec::new();
    }
    let mut groups = Groups((0..n).collect());
    for (a, b) in relations.iter().chain(&joints(items)) {
        groups.tie(items, a, b);
    }
    let half = gap / 2.0;
    let grown = |(lo, hi, e): Bounds| (lo.map(|x| -add_up(-x, half)), hi.map(|x| add_up(x, half)), e);
    let mut bounds: Vec<Option<Bounds>> = Vec::with_capacity(n);
    let mut whole: Vec<bool> = Vec::with_capacity(n);
    for it in items {
        let (b, w) = v.item_bounds_checked(it).unwrap_or((None, false));
        bounds.push(b.map(grown));
        whole.push(w);
    }
    let Some((near, _, _)) = crate::pairs::candidate_pairs(&bounds, &whole, &[], &[]) else {
        return Vec::new();
    };
    for (i, j) in near {
        groups.join(i, j);
    }
    let mut by: Vec<Vec<usize>> = Vec::new();
    let mut at: HashMap<usize, usize> = HashMap::new();
    for i in (0..n).filter(|&i| !whole[i] || bounds[i].is_some()) {
        let k = *at.entry(groups.find(i)).or_insert_with(|| {
            by.push(Vec::new());
            by.len() - 1
        });
        by[k].push(i);
    }
    by.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| items[a[0]].label.cmp(&items[b[0]].label)));
    by.into_iter().skip(1).map(|g| g.into_iter().map(|i| items[i].label.clone()).collect()).collect()
}

/// Each turn or slide joint's two ends: the part (or sub-assembly) it moves and what it is anchored on, the instances
/// the frame its WHERE gives was made from, as `Link::on` names them from the joint's own assembly (not a frame read and
/// left unused). Like a relation, it holds them.
fn joints(items: &[Item]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = items
        .iter()
        .flat_map(|it| &it.links)
        .filter(|l| l.joint.is_some())
        .flat_map(|l| {
            let parent: Vec<&str> = l.path.rsplit_once('/').map_or("", |(p, _)| p).split('/').filter(|s| !s.is_empty()).collect();
            l.on.iter().filter_map(move |r| {
                if r.up >= parent.len() {
                    return None;
                }
                let prefix = &parent[..parent.len() - r.up];
                let target = if prefix.is_empty() { r.path.clone() } else { format!("{}/{}", prefix.join("/"), r.path) };
                Some((l.path.clone(), target))
            })
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Cells the search for two points closer than the gap tries before leaving a pair to the claim.
const WITNESS_BOXES: usize = 1 << 14;

type Bounds = (V3, V3, f64);

/// `loose` at the start of the view's motion (its moment where it has none), with the motion lifted. The view is put
/// back as it was (`ModelView::put_back`), solving nothing again, whatever the check met. None where the time limit
/// passed first: what it found then is no answer.
pub fn at_start(v: &mut ModelView, items: &[Item], relations: &[(String, String)], gap: f64) -> Result<Option<Vec<Vec<String>>>, InkError> {
    let start = v.motion.or(v.doc.t_span).map_or(v.ctx.t, |(a, _)| a);
    let held = v.held();
    let found = v.set_motion(None).and_then(|()| v.set_moment(start)).and_then(|()| loose(v, items, relations, gap));
    v.put_back(held);
    if ink_kernel::stop::reached() {
        return Ok(None);
    }
    found
}

/// The groups `loose` found, in words.
pub fn said(groups: &[Vec<String>], gap: f64) -> String {
    describe(groups, gap, false)
}

/// When checking placement, explain the assumption made by a requirement.
pub fn for_placement(groups: &[Vec<String>]) -> String {
    describe(groups, GAP, true)
}

fn describe(groups: &[Vec<String>], gap: f64, placement: bool) -> String {
    if groups.is_empty() {
        return String::new();
    }
    let each: Vec<String> = groups.iter().map(|g| if g.len() == 1 { g[0].clone() } else { format!("{} (touching only each other)", g.join(", ")) }).collect();
    let n: usize = groups.iter().map(Vec::len).sum();
    let (s, es, it, they) = if n == 1 { ("", "es", "it", "it was") } else { ("s", "", "them", "they were") };
    let extra = if placement { format!(": a requirement answers for {it} as if {they} held") } else { String::new() };
    format!(
        "LOOSE: {n} part{s} touch{es} no other part, none within {gap} mm and no relation or joint joining {it}: {}. Nothing holds {it}, or what does is no part in \
         the file (a pin, a standoff, a belt){extra}.",
        each.join("; "),
    )
}

struct Groups(Vec<usize>);

impl Groups {
    fn find(&mut self, i: usize) -> usize {
        let mut r = i;
        while self.0[r] != r {
            r = self.0[r];
        }
        let mut k = i;
        while self.0[k] != r {
            k = std::mem::replace(&mut self.0[k], r);
        }
        r
    }

    fn join(&mut self, i: usize, j: usize) {
        let (a, b) = (self.find(i), self.find(j));
        self.0[a.max(b)] = a.min(b);
    }

    /// Joins every item at or under `a` or `b` (a relation's or a joint's ends), where both ends name one.
    fn tie(&mut self, items: &[Item], a: &str, b: &str) {
        let covers = |end: &str, label: &str| label.strip_prefix(end).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        let ends: Vec<[bool; 2]> = items.iter().map(|it| [covers(a, &it.label), covers(b, &it.label)]).collect();
        if !(0..2).all(|e| ends.iter().any(|c| c[e])) {
            return;
        }
        let mut tied = (0..items.len()).filter(|&i| ends[i].contains(&true));
        if let Some(first) = tied.next() {
            tied.for_each(|i| self.join(first, i));
        }
    }
}
