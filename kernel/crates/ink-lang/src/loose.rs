use crate::claims::{self, ClaimOptions, Status};
use crate::view::ModelView;
use crate::{InkError, Item, PlacedRelation};
use ink_core::V3;
use ink_core::interval::add_up;
use ink_core::tape::Tape;
use ink_kernel::query::{self, Verdict};
use ink_kernel::rigid::Rigid;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// mm: a running fit's clearance is less; a part left where a standoff held it, more.
pub const GAP: f64 = 1.0;

/// Two parts, or two sub-assemblies, that the design joins.
#[derive(Clone, Debug)]
pub struct Tied {
    pub a: String,
    pub b: String,
    /// The author's own `(relate ...)`. On a wire it says that the other hangs on that one on purpose.
    pub said: bool,
}

impl From<&PlacedRelation> for Tied {
    fn from(r: &PlacedRelation) -> Tied {
        Tied { a: r.a.clone(), b: r.b.clone(), said: r.kind.as_ref().is_some_and(|k| !k.wiring) }
    }
}

/// Which of the parts asked nothing holds.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// The groups that nothing outside the group comes within the gap of and no relation or joint joins, all but the largest;
    /// and last those that nothing but a wire or a hose joins to the rest.
    pub loose: Vec<Vec<String>>,
    /// How many of them hang on a wire.
    hung: usize,
    /// The parts held, if at all, only by way of an estimate, a refused value or a pair not settled: neither held nor loose.
    pub open: Vec<String>,
    /// A wire is among the loose.
    wire: bool,
}

/// Is it a cable tie that a wiring or a harness brings? It goes with the wires it is round.
pub fn tie(it: &Item) -> bool {
    it.attrs.iter().any(|(k, v)| k == "harness" && matches!(v, crate::Value::Str(s) if s == "tie"))
}

/// How well it is known where a part's solid is.
#[derive(Clone, Copy, PartialEq)]
enum Known {
    Exactly,
    /// As worked out, sampled or solved: looked for there, and nothing found there is proof.
    About,
    /// A value it reads is refused. It is nowhere, so it touches nothing and stands in no other part's way.
    Not,
}

/// The groups of `items` that nothing outside the group comes within `gap` of and no relation or joint joins, all but the
/// largest, and the parts that are left open. None where the time limit passed first: what it found then is no answer.
/// A wire or a hose is held by what it touches and holds nothing itself: a part that only one joins to the rest is loose,
/// unless the design relates it to that wire.
///
/// Sound: a part is named loose only where its box, or a `Clearance` claim held to `gap / 4`, proves it `gap` from every
/// part known exactly of another group. One not known exactly joins two parts only as far as it touches both, and what is
/// held by that alone is open.
/// Boxes grown by `gap / 2` (rounded out) sweep for the pairs to ask, so the cost goes with the parts that come near each
/// other, not with the square of the parts. Then two passes: a short search for two points closer than `gap`, on all
/// cores and in the pair's own frame as interfere asks it (so copies of a sub-assembly ask once), joins the pairs that
/// touch (a witness can only join, never name, a part) once its two points, carried back to the world, are confirmed
/// inside the parts as placed (rounded outward) and within `gap` of each other there: a shared frame rounds, so its
/// answer alone is not the world's. The claim is asked only of the pairs still split after it, so a design held
/// together asks few. Known boxes go first, deepest overlap first, and a part with no box is asked of the groups those
/// leave, not of every part.
pub fn loose(v: &mut ModelView, items: &[Item], relations: &[Tied], gap: f64) -> Result<Option<Found>, InkError> {
    use ink_kernel::stop::reached;
    v.scope_question()?;
    if reached() {
        return Ok(None);
    }
    let n = items.len();
    let reads: Vec<Vec<u32>> = items.iter().map(|it| v.doc.placed_reads(std::slice::from_ref(it))).collect();
    let refused: Vec<bool> = reads.iter().map(|r| v.want_for(r, false).is_err()).collect();
    if reached() {
        return Ok(None);
    }
    let certified = v.certified();
    let mut reads_inexact: HashMap<u32, bool> = HashMap::new();
    let known: Vec<Known> = (0..n)
        .map(|i| match refused[i] {
            true => Known::Not,
            false if reads[i].iter().any(|&f| *reads_inexact.entry(f).or_insert_with(|| v.inexact(&[f], &certified).any())) => Known::About,
            false => Known::Exactly,
        })
        .collect();
    let bends: Vec<bool> = items.iter().map(|it| tie(it) || claims::cable_role(&v.doc, &v.ctx, it).is_ok_and(|r| r == claims::CableRole::Cable)).collect();
    let exact = |i: usize, j: usize| known[i] == Known::Exactly && known[j] == Known::Exactly;
    // A tie is drawn round its wires wherever those hang.
    let ties: Vec<bool> = items.iter().map(tie).collect();
    let sure = |i: usize, j: usize| exact(i, j) || (ties[i] || ties[j]) && bends[i] && bends[j] && known[i] != Known::Not && known[j] != Known::Not;
    // What the author hangs on which wire, by that wire's own name. Of two wires it is said as of any two parts.
    let hangs_on = |t: &Tied| {
        let wire = |end: &str| (0..n).find(|&i| bends[i] && !ties[i] && items[i].label == end);
        [(&t.a, &t.b), (&t.b, &t.a)].into_iter().filter(|(end, _)| t.said && wire(end).is_none()).find_map(|(end, on)| Some((end.clone(), wire(on)?)))
    };
    let mut joins =
        Joins { sure: Groups((0..n).collect()), maybe: Groups((0..n).collect()), dry: Groups((0..n).collect()), bends: &bends, asked: HashSet::new(), on: HashSet::new() };
    for t in relations.iter().chain(&joints(items)) {
        // Said to hang on a wire, a part is joined to it by being on it, which is asked below, and by nothing said.
        if let Some((end, w)) = hangs_on(t) {
            joins.asked.extend((0..n).filter(|&i| covers(&end, &items[i].label)).map(|i| pair(i, w)));
            continue;
        }
        // Joined to a part that is nowhere, a part may be anywhere too.
        joins.sure.tie(items, t, |i| known[i] != Known::Not);
        joins.maybe.tie(items, t, |_| true);
        joins.dry.tie(items, t, |i| !bends[i]);
        for (end, wire) in [(&t.a, &t.b), (&t.b, &t.a)] {
            let wires = (0..n).filter(|&w| bends[w] && items[w].label == *wire);
            joins.on.extend(wires.flat_map(|w| (0..n).filter(|&i| covers(end, &items[i].label)).map(move |i| pair(i, w))));
        }
    }
    let fields: Vec<u32> = items.iter().map(|it| v.doc.placed_field(it)).collect();
    let mut shapes: Vec<u32> =
        (0..n).filter(|&i| known[i] != Known::Not).map(|i| items[i].instance.as_ref().and_then(|(body, _)| v.doc.body(body)).map_or(fields[i], |b| b.shape)).collect();
    shapes.sort_unstable();
    shapes.dedup();
    v.bounds_all(&shapes);
    let (mut boxes, mut whole): (Vec<Option<Bounds>>, Vec<bool>) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        if reached() {
            return Ok(None);
        }
        // Whole and with no box, a part is in no pair.
        let (b, w) = if known[i] == Known::Not { (None, true) } else { v.item_bounds_checked(&items[i]).unwrap_or((None, false)) };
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
    let placed_fields: HashSet<_> = fields.iter().copied().collect();
    let mut touched: HashMap<(u32, u32), Option<(V3, V3)>> = HashMap::new();
    // About 130 bytes per node with its indexes. Leave small searches in place (about 32 MB),
    // then allow a quarter GB of temporary coordinates per copy, checked between batches.
    const IN_PLACE: usize = 250_000;
    const PER_COPY: usize = 2_000_000;
    let base = v.doc.g.nodes.len();
    let mut scratch: Option<ModelView> = None;
    for chunk in near.chunks(4 * rayon::current_num_threads()) {
        if reached() {
            return Ok(None);
        }
        // A new copy reuses node numbers. Only witnesses keyed by the common graph can cross over.
        if scratch.as_ref().is_some_and(|w| w.doc.g.nodes.len() > v.doc.g.nodes.len() + PER_COPY) {
            scratch = None;
            touched.retain(|&(a, b), _| (a.max(b) as usize) < v.doc.g.nodes.len());
        }
        let v = if v.doc.g.nodes.len() > base + IN_PLACE { scratch.get_or_insert_with(|| v.copied()()) } else { &mut *v };
        let mut asked: Vec<((usize, usize), (u32, u32), Option<Rigid>)> = Vec::new();
        let mut questions: Vec<((u32, u32), (V3, V3))> = Vec::new();
        for &(i, j) in chunk.iter().filter(|&&(i, j)| whole[i] && whole[j]) {
            if joins.settled(i, j, sure(i, j)) {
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
        // A frame made for a pair can be large. Keep the witnesses and the parts in world coordinates.
        for ((a, b), _) in &questions {
            for f in [a, b] {
                if !placed_fields.contains(f) {
                    tapes.remove(f);
                }
            }
        }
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
                joins.touch(i, j, sure(i, j));
            }
        }
    }
    drop(scratch);
    drop(tapes);
    let opts = ClaimOptions { accuracy: Some(gap / 4.0), ..Default::default() };
    // A hinge estimate need not put a rail on the known floor in doubt.
    // Join only on a pair of witnesses in material that must be there.
    let core: Vec<_> = fields
        .iter()
        .enumerate()
        .map(|(i, &f)| match known[i] {
            Known::Exactly => Some(f),
            Known::About => claims::features::core(v, f),
            Known::Not => None,
        })
        .collect();
    for (i, j) in near {
        if reached() {
            return Ok(None);
        }
        if !exact(i, j)
            && !joins.settled(i, j, true)
            && let (Some(a), Some(b)) = (core[i], core[j])
            && claims::stand_apart(v, a, b, gap, opts).is_ok_and(|c| c.status == Status::Fails && !c.inexact.any())
        {
            joins.touch(i, j, true);
            continue;
        }
        if joins.settled(i, j, sure(i, j)) {
            continue;
        }
        // Of a part not known exactly the claim says only what is so where it is worked out to be.
        let asked = match (whole[i] || whole[j], exact(i, j)) {
            (false, _) => None,
            (true, true) => claims::stand_apart(v, fields[i], fields[j], gap, opts).ok(),
            (true, false) => claims::check(v, claims::apart_by(fields[i], fields[j], gap), None, opts).ok(),
        };
        if asked.as_ref().is_some_and(|c| c.status == Status::Holds && !c.unbounded) {
            continue;
        }
        joins.touch(i, j, sure(i, j) && asked.is_some_and(|c| c.status == Status::Fails));
    }
    // The body of the design is where most parts known exactly are.
    let most = |g: &Vec<usize>| std::cmp::Reverse((g.iter().filter(|&&i| known[i] == Known::Exactly).count(), g.len()));
    let mut by = joins.maybe.of((0..n).filter(|&i| known[i] == Known::Not || !whole[i] || bounds[i].is_some()));
    by.sort_by_key(most);
    let mut by = by.into_iter();
    let mut held = joins.sure.of(by.next().unwrap_or_default().into_iter());
    held.sort_by_key(most);
    let (mut loose, unsure): (Vec<_>, Vec<_>) = by.partition(|g| g.iter().all(|&i| known[i] == Known::Exactly));
    let wire = loose.iter().flatten().any(|&i| claims::routed(&v.doc.g, items[i].shape));
    // Of the rest, what comes apart from the body of the design once the wires are gone.
    let mut dry = joins.dry.of(held.iter().chain(&unsure).flatten().copied().filter(|&i| !bends[i]));
    // Of what is said to hang on a wire the largest group that is on it does: nothing says what holds a crumb beside it.
    let said: Vec<usize> = relations
        .iter()
        .filter_map(hangs_on)
        .filter_map(|(end, w)| {
            let on = |i: usize| covers(&end, &items[i].label) && joins.on.contains(&pair(i, w));
            dry.iter().filter(|g| g.iter().any(|&i| on(i))).min_by_key(|g| most(g)).map(|g| g[0])
        })
        .collect();
    let body: Vec<usize> = held.first().into_iter().flatten().map(|&i| joins.dry.find(i)).collect();
    // What hangs is not the body while another can be, however many parts it has.
    dry.sort_by_key(|g| (!body.contains(&joins.dry.find(g[0])), said.contains(&g[0]), most(g)));
    let hangs = dry.into_iter().skip(1).filter(|g| !said.contains(&g[0]));
    // Where one of them is not known exactly, that may be held where it is in truth.
    let (hung, about): (Vec<_>, Vec<_>) = hangs.partition(|g| g.iter().all(|&i| known[i] == Known::Exactly));
    let mut open: Vec<usize> = held.into_iter().skip(1).chain(unsure).chain(about).flatten().filter(|i| !hung.iter().flatten().any(|h| h == i)).collect();
    open.sort_unstable();
    open.dedup();
    let label = |i: usize| items[i].label.clone();
    let open = open.into_iter().map(label).collect();
    let n = hung.len();
    loose.extend(hung);
    Ok(Some(Found { wire, loose: loose.into_iter().map(|g| g.into_iter().map(label).collect()).collect(), hung: n, open }))
}

/// What is joined to what.
struct Joins<'a> {
    /// For certain.
    sure: Groups,
    /// Also by what is not known exactly.
    maybe: Groups,
    /// As `maybe`, but through no wire.
    dry: Groups,
    /// Which of the parts are wires and hoses.
    bends: &'a [bool],
    /// Pairs of a part and the wire it is said to hang on: whether they touch is to be known, however else they are joined.
    asked: HashSet<(usize, usize)>,
    /// Pairs that touch, or that a wiring joins.
    on: HashSet<(usize, usize)>,
}

/// Two parts, whichever is named first.
fn pair(i: usize, j: usize) -> (usize, usize) {
    (i.min(j), i.max(j))
}

impl Joins<'_> {
    /// Is there no more to learn of this pair?
    fn settled(&mut self, i: usize, j: usize, exact: bool) -> bool {
        if self.asked.contains(&pair(i, j)) && !self.on.contains(&pair(i, j)) {
            return false;
        }
        let by = if exact { &mut self.sure } else { &mut self.maybe };
        by.find(i) == by.find(j) && (self.bends[i] || self.bends[j] || self.dry.find(i) == self.dry.find(j))
    }

    fn touch(&mut self, i: usize, j: usize, sure: bool) {
        self.on.insert(pair(i, j));
        let sure = sure || self.asked.contains(&pair(i, j));
        self.maybe.join(i, j);
        if sure {
            self.sure.join(i, j);
        }
        if !(self.bends[i] || self.bends[j]) {
            self.dry.join(i, j);
        }
    }
}

/// Fast, zero-SDF-evaluation bounding-box connectivity check for `ink check`.
///
/// Sound (zero false positives): a part is only placed in a disconnected group when its proven
/// world AABB is separated by more than `gap` mm from every part outside its group and no declared
/// contact/relation or joint ties them. An unbounded item conservatively joins what it might touch, and one with a
/// refused value is left out: it is nowhere. Returns all components except the largest (empty when everything is connected).
pub fn box_disconnected(v: &mut ModelView, items: &[Item], relations: &[Tied], gap: f64) -> Vec<Vec<String>> {
    let n = items.len();
    if n < 2 {
        return Vec::new();
    }
    let mut groups = Groups((0..n).collect());
    for t in relations.iter().chain(&joints(items)) {
        groups.tie(items, t, |_| true);
    }
    let half = gap / 2.0;
    let grown = |(lo, hi, e): Bounds| (lo.map(|x| -add_up(-x, half)), hi.map(|x| add_up(x, half)), e);
    let mut bounds: Vec<Option<Bounds>> = Vec::with_capacity(n);
    let mut whole: Vec<bool> = Vec::with_capacity(n);
    for it in items {
        let reads = v.doc.placed_reads(std::slice::from_ref(it));
        let (b, w) = if v.want_for(&reads, false).is_err() { (None, true) } else { v.item_bounds_checked(it).unwrap_or((None, false)) };
        bounds.push(b.map(grown));
        whole.push(w);
    }
    let Some((near, _, _)) = crate::pairs::candidate_pairs(&bounds, &whole, &[], &[]) else {
        return Vec::new();
    };
    for (i, j) in near {
        groups.join(i, j);
    }
    let mut by = groups.of((0..n).filter(|&i| !whole[i] || bounds[i].is_some()));
    by.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| items[a[0]].label.cmp(&items[b[0]].label)));
    by.into_iter().skip(1).map(|g| g.into_iter().map(|i| items[i].label.clone()).collect()).collect()
}

/// Each turn or slide joint's two ends: the part (or sub-assembly) it moves and what it is anchored on, the instances
/// the frame its WHERE gives was made from, as `Link::on` names them from the joint's own assembly (not a frame read and
/// left unused). Like a relation, it holds them.
fn joints(items: &[Item]) -> Vec<Tied> {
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
    out.into_iter().map(|(a, b)| Tied { a, b, said: false }).collect()
}

/// Cells the search for two points closer than the gap tries before leaving a pair to the claim.
const WITNESS_BOXES: usize = 1 << 14;

type Bounds = (V3, V3, f64);

/// `loose` at the start of the view's motion (its moment where it has none), with the motion lifted. The view is put
/// back as it was (`ModelView::put_back`), solving nothing again, whatever the check met. None where the time limit
/// passed first: what it found then is no answer.
pub fn at_start(v: &mut ModelView, items: &[Item], relations: &[Tied], gap: f64) -> Result<Option<Found>, InkError> {
    let start = v.motion.or(v.doc.t_span).map_or(v.ctx.t, |(a, _)| a);
    let held = v.held();
    let found = v.set_motion(None).and_then(|()| v.set_moment(start)).and_then(|()| loose(v, items, relations, gap));
    v.put_back(held);
    if ink_kernel::stop::reached() {
        return Ok(None);
    }
    found
}

impl Found {
    /// Of the loose, those that nothing but a wire or a hose joins to the rest.
    pub fn hung(&self) -> &[Vec<String>] {
        &self.loose[self.loose.len() - self.hung..]
    }

    /// What was found, in words: empty where every part is held.
    pub fn said(&self, gap: f64) -> String {
        self.describe(gap, false)
    }

    /// When checking placement, explain the assumption made by a requirement.
    pub fn for_placement(&self) -> String {
        self.describe(GAP, true)
    }

    fn describe(&self, gap: f64, placement: bool) -> String {
        let mut said = describe(&self.loose[..self.loose.len() - self.hung], gap, placement);
        if self.wire {
            said += " A wire is held by the pin it ends on and by what clamps it on its way: name both in (wiring ...), `ink help wiring`, or draw the tie or clamp round it.";
        }
        let named = |of: &[String]| {
            let more = of.len().saturating_sub(SAID);
            of.iter().take(SAID).cloned().collect::<Vec<_>>().join(", ") + &if more > 0 { format!(" and {more} more") } else { String::new() }
        };
        if !self.hung().is_empty() {
            let gap_before = if said.is_empty() { "" } else { " " };
            let each = grouped(self.hung());
            said += &format!(
                "{gap_before}LOOSE, HELD ONLY BY A WIRE: {}. A wire holds nothing up: fix it to the rest. What sits on one on purpose, \
                 a joint between two cables or a hose clamp, says on which: (relate PART WIRE hanging).",
                named(&each)
            );
        }
        if let Some(first) = self.open.first() {
            let (n, names) = (self.open.len(), named(&self.open));
            let gap_before = if said.is_empty() { "" } else { " " };
            said += &match n {
                1 => format!("{gap_before}NOT SETTLED: whether anything holds {first}. Its place or shape, or that of what it touches, is an estimate or is refused."),
                _ => format!(
                    "{gap_before}NOT SETTLED: whether anything holds {n} parts: {names}. Their places or shapes, or those of what they touch, are estimates or are refused."
                ),
            };
        }
        said
    }
}

/// Parts named in words. All are in the lists.
const SAID: usize = 8;

fn describe(groups: &[Vec<String>], gap: f64, placement: bool) -> String {
    if groups.is_empty() {
        return String::new();
    }
    let each = grouped(groups);
    let n: usize = groups.iter().map(Vec::len).sum();
    let (s, es, it, they) = if n == 1 { ("", "es", "it", "it was") } else { ("s", "", "them", "they were") };
    let extra = if placement { format!(": a requirement answers for {it} as if {they} held") } else { String::new() };
    format!(
        "LOOSE: {n} part{s} touch{es} no other part, none within {gap} mm and no relation or joint joining {it}: {}. Nothing holds {it}, or what does is no part in \
         the file (a pin, a standoff, a belt){extra}.",
        each.join("; "),
    )
}

fn grouped(groups: &[Vec<String>]) -> Vec<String> {
    groups.iter().map(|g| if g.len() == 1 { g[0].clone() } else { format!("{} (touching only each other)", g.join(", ")) }).collect()
}

/// Is the part of this label the one at this end, or under it?
fn covers(end: &str, label: &str) -> bool {
    label.strip_prefix(end).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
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

    /// The items by their group, groups in the order of their first items.
    fn of(&mut self, items: impl Iterator<Item = usize>) -> Vec<Vec<usize>> {
        let mut by: Vec<Vec<usize>> = Vec::new();
        let mut at: HashMap<usize, usize> = HashMap::new();
        for i in items {
            let k = *at.entry(self.find(i)).or_insert_with(|| {
                by.push(Vec::new());
                by.len() - 1
            });
            by[k].push(i);
        }
        by
    }

    /// Joins every item at or under either end of `t` that `counts`, where both ends name one.
    fn tie(&mut self, items: &[Item], t: &Tied, counts: impl Fn(usize) -> bool) {
        let ends: Vec<[bool; 2]> = items.iter().enumerate().map(|(i, it)| [&t.a, &t.b].map(|end| covers(end, &it.label) && counts(i))).collect();
        if !(0..2).all(|e| ends.iter().any(|c| c[e])) {
            return;
        }
        let mut tied = (0..items.len()).filter(|&i| ends[i].contains(&true));
        if let Some(first) = tied.next() {
            tied.for_each(|i| self.join(first, i));
        }
    }
}
