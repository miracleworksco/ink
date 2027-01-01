use super::*;
use crate::motion;
use crate::pairs;
use ink_core::graph::UnOp;
use ink_kernel::query::max_extent;
use ink_kernel::stop::reached;

pub fn default_items(v: &mut ModelView) -> Result<Vec<Item>, InkError> {
    let d = &v.doc;
    if d.body("root").is_none() && d.assembly("root").is_none() && d.assemblies.iter().any(|a| a.instances.iter().any(|i| d.body(&i.child).is_some())) {
        return Err(InkError::msg("the file has no root and its bodies sit unplaced: name an assembly, --target NAME, or write (assembly root ...) placing the parts"));
    }
    Ok(v.doc.default_items()?)
}

pub fn plan(v: &mut ModelView, all: Vec<Item>, target: Option<&crate::Target>, res: Option<f64>, accuracy: Option<f64>) -> Result<Plan, InkError> {
    plan_where(v, all, target, res, accuracy, &mut |_, _, _, _| Excuse::Stands)
}

/// What a declared contact zone does for a pair ([`plan_where`]).
pub enum Excuse {
    Stands,
    /// It excuses nothing: the bare solids are asked.
    SetAside,
    /// It excuses nothing inside `not`, a placed field. Where `unread` says why nobody can tell what is there, a pair that
    /// overlaps for want of the excuse is left undecided.
    But {
        not: u32,
        unread: Option<&'static str>,
    },
}

/// [`plan`], a declared contact zone excusing only what `excuse` says it may. That is asked of two items, and whether they
/// keep one place to each other; a zone that excuses less marks its pair `set_aside`.
pub fn plan_where(
    v: &mut ModelView,
    all: Vec<Item>,
    target: Option<&crate::Target>,
    res: Option<f64>,
    accuracy: Option<f64>,
    excuse: &mut dyn FnMut(&mut ModelView, &Item, &Item, bool) -> Excuse,
) -> Result<Plan, InkError> {
    if all.len() < 2 {
        return Err(InkError::msg("interfere needs a target with at least two instances"));
    }
    if reached() {
        return Ok(Plan { accuracy: accuracy.unwrap_or_else(|| super::accuracy(v)), planning_incomplete: true, ..Default::default() });
    }
    v.scope_question()?;
    // Before any part is boxed over it: a span past the range of numbers has no pieces.
    if let Some(why) = v.doc.unfounded.clone().or_else(|| crate::validity::numbers(&v.doc, &crate::validity::scope(v), &[])) {
        return Err(InkError::msg(why));
    }
    // The one param a view adds to itself, when a search first ranges t: added now, so that any other is a change.
    v.t_param();
    let given = accuracy;
    let accuracy = accuracy.unwrap_or_else(|| super::accuracy(v));
    let stopped = || Ok(Plan { accuracy, planning_incomplete: true, ..Default::default() });
    let (mut items, mut unsolved_items, mut item_motion) = (Vec::new(), Vec::new(), Vec::new());
    // Each by the field the load had, before its turn is written another way.
    let mut as_loaded = Vec::new();
    for it in all {
        if reached() {
            return stopped();
        }
        let loaded = if v.doc.nothing_followed() { it.shape } else { v.doc.placed_field(&it) };
        // One writing of a turn, a joint's or the shape's own: what follows reads a placement.
        let it = match v.motion {
            Some(span) => motion::carried_turn(v, it, span),
            None => it,
        };
        let motion = motion::FieldMotion::of_item(v, &it);
        let reads = v.doc.placed_reads(std::slice::from_ref(&it));
        match v.want_for(&reads, motion != motion::FieldMotion::Still) {
            Err(e) => unsolved_items.push((it.label.clone(), e)),
            Ok(()) => {
                items.push(it);
                item_motion.push(motion);
                as_loaded.push(loaded);
            }
        }
    }
    let relations = target.map_or_else(Vec::new, |t| v.doc.relations_of(t));
    let covers = |end: &str, label: &str| label == end || label.starts_with(&format!("{end}/"));
    let relating = |p: &str, q: &str| -> Vec<usize> {
        (0..relations.len())
            .filter(|&k| {
                let (a, b) = (&relations[k].a, &relations[k].b);
                (covers(a, p) && covers(b, q)) || (covers(a, q) && covers(b, p))
            })
            .collect()
    };
    let zone = |k: usize| relations[k].zone;
    // Supply the zones too before fixing the numbers for the plan. A
    // refusal matters only for a pair that actually uses the zone.
    for z in relations.iter().filter_map(|r| r.zone) {
        let _ = v.want_for(&[z], v.motion.is_some());
    }
    let planned = Numbers::of(v);
    let certified = v.certified();
    let mut seen: HashMap<u32, bool> = HashMap::new();
    let measured: Vec<bool> = items.iter().map(|it| v.doc.placed_reads(std::slice::from_ref(it)).into_iter().any(|f| reads_inexact(&mut seen, v, &certified, f))).collect();
    let (mut bounds, mut whole, mut over) = (Vec::with_capacity(items.len()), Vec::with_capacity(items.len()), Vec::with_capacity(items.len()));
    let mut envelopes = vec![None; items.len()];
    let mut open_features = Vec::new();
    let mut exact: Vec<bool> = measured.iter().map(|m| !m).collect();
    for (i, mut bounds_of_item) in motion::boxes_of(v, &items, &item_motion).into_iter().enumerate() {
        if measured[i]
            && let Some(envelope) = claims::features::outer(v, &items[i])
        {
            let outer = motion::item_boxes(v, std::slice::from_ref(&envelope)).pop().unwrap();
            if outer.1 {
                envelopes[i] = Some(envelope.shape);
                exact[i] = true;
                bounds_of_item = outer;
            } else if v.motion.is_none() && bounds_of_item.1 && bounds_of_item.0.is_some() {
                open_features.push((i, ink_core::tape::Tape::new(&v.doc.g, envelope.shape)));
            }
        }
        let (b, w, o) = bounds_of_item;
        bounds.push(b);
        whole.push(w);
        over.push(o);
    }
    if reached() {
        return stopped();
    }
    let mut fields = v.doc.placed_reads(&items);
    fields.extend(relations.iter().filter_map(|r| r.zone));
    let scope = crate::validity::scope(v);
    let mut made_of: HashMap<u32, Vec<Option<(String, f64)>>> = HashMap::new();
    let parts: Vec<Vec<Option<(String, f64)>>> = items.iter().map(|it| made_of.entry(it.shape).or_insert_with(|| v.doc.parts_of(it.shape)).clone()).collect();
    let finest = given.or_else(|| parts.iter().flatten().flatten().map(|t| t.1).reduce(f64::min)).map_or(accuracy, |t| t.min(accuracy));
    crate::validity::refuse(&v.doc, &scope, &fields, bounds.iter().flatten().map(|b| (b.0, b.1)), res.unwrap_or(finest).min(finest))?;
    let Some((mut candidates, mut boxed_apart, mut among)) = pairs::candidate_pairs(&bounds, &whole, &over, &[&exact]) else { return stopped() };
    // The sweep boxes omit the released joints' extra displacement. Count the
    // omitted pairs within each rigid frame without building a row per gap.
    let springs = v.doc.spring_motion_for(items.iter().map(|i| i.label.as_str()));
    let spring = |i: usize, j: usize| springs.as_ref().is_some_and(|s| s.between(&items[i].label, &items[j].label));
    let mut spring_unchecked = 0;
    let mut single_gap = false;
    if let Some(s) = &springs {
        let boxed = |i: usize| whole[i] && bounds[i].is_some();
        let mut counts = HashMap::new();
        let mut apart = 0;
        let mut proven = 0;
        for (i, item) in items.iter().enumerate().filter(|(i, _)| boxed(*i)) {
            if let Some(frame) = s.frames.get(&item.label) {
                let (all, certain) = counts.entry(frame).or_insert((0usize, 0usize));
                apart += *all;
                *all += 1;
                if exact[i] {
                    proven += *certain;
                    *certain += 1;
                }
            }
        }
        for &(i, j) in &candidates {
            if boxed(i) && boxed(j) && !spring(i, j) {
                apart -= 1;
                proven -= usize::from(exact[i] && exact[j]);
            }
        }
        spring_unchecked = boxed_apart - apart;
        boxed_apart = apart;
        among[0] = proven;
        // Keep the named answer when the caller asked about one pair.
        if items.len() == 2 && spring_unchecked == 1 {
            single_gap = true;
            candidates.push((0, 1));
            spring_unchecked = 0;
        }
    }
    // A strip need have no finite box. Where the other part does, ask
    // whether the entire box is outside the largest possible solid.
    // Count only formerly estimated pairs. Leave the rest for the search.
    let mut apart = among[0];
    for (i, tape) in open_features {
        let mut cleared = std::collections::HashSet::new();
        for (j, &b) in bounds.iter().enumerate() {
            if reached() {
                return stopped();
            }
            if exact[j]
                && !spring(i, j)
                && whole[j]
                && let Some((lo, hi, _)) = b
            {
                let region = std::array::from_fn(|k| ink_core::interval::I::new(lo[k], hi[k]));
                if ink_core::eval::eval_interval_scope(&tape, &scope, region, None).lo > 0.0 {
                    cleared.insert(j);
                }
            }
        }
        apart += cleared.len();
        let before = candidates.len();
        candidates.retain(|&(a, b)| !(a == i && cleared.contains(&b) || b == i && cleared.contains(&a)));
        boxed_apart += before - candidates.len();
    }
    // Skip internal chain pairs only when spring motion cannot change their clearance.
    let mut within = Vec::new();
    for (r, kind) in relations.iter().filter_map(|r| Some((r, r.kind.as_ref().filter(|k| k.unasked)?))) {
        let before = candidates.len();
        candidates.retain(|&(i, j)| {
            let (p, q) = (&items[i].label, &items[j].label);
            spring(i, j) || !(covers(&r.a, p) && covers(&r.b, q) || covers(&r.a, q) && covers(&r.b, p))
        });
        within.push((r.a.clone(), before - candidates.len(), kind.skipped.clone().unwrap_or_default(), kind.claims.clone()));
    }
    let stopped = || {
        let unplanned = candidates.iter().map(|&(i, j)| [items[i].label.clone(), items[j].label.clone()]).collect();
        Ok(Plan { accuracy, planning_incomplete: true, unplanned, ..Default::default() })
    };
    if reached() {
        return stopped();
    }
    let over = over.into_iter().zip(&bounds).zip(&whole).map(|((pieces, b), w)| match (b, *w && pieces.is_empty()) {
        (Some(b), true) => vec![((f64::NEG_INFINITY, f64::INFINITY), (b.0, b.1))],
        _ => pieces,
    });
    let over = over.map(std::sync::Arc::new).collect();
    let open: Vec<u32> = candidates.iter().filter(|&&(i, j)| !whole[i] && !whole[j]).map(|&pair| placed_intersection(v, &items, pair)).collect();
    v.reach_all(&open);
    if reached() {
        return stopped();
    }
    let mut regions = Vec::with_capacity(candidates.len());
    let mut pair_whole = Vec::with_capacity(candidates.len());
    for &c in &candidates {
        if reached() {
            return stopped();
        }
        let (r, w) = pair_region(v, &items, c, &bounds, &whole);
        regions.push(r);
        pair_whole.push(w);
    }
    let boxed: Vec<bool> = candidates.iter().map(|&(i, j)| whole[i] || whole[j]).collect();
    let mut pair_relations = Vec::with_capacity(candidates.len());
    let mut pair_zones = Vec::with_capacity(candidates.len());
    let mut set_aside = Vec::with_capacity(candidates.len());
    let mut unread = Vec::with_capacity(candidates.len());
    // What is taken from a contact is placed in the world: in a part's own frame the zone is as it was written.
    let mut less = Vec::with_capacity(candidates.len());
    let mut pair_inputs: Vec<Vec<u32>> = Vec::with_capacity(candidates.len());
    let mut zones: Vec<Option<u32>> = Vec::with_capacity(candidates.len());
    let mut unsolved: Vec<Option<String>> = vec![None; candidates.len()];
    let groups = carriers(v, &items, &item_motion);
    let mut moving: Vec<bool> = Vec::with_capacity(candidates.len());
    let mut riding: Vec<bool> = Vec::with_capacity(candidates.len());
    for (k, &(i, j)) in candidates.iter().enumerate() {
        if reached() {
            return stopped();
        }
        if single_gap {
            unsolved[k] = Some(crate::SPRING_WARNING.into());
        }
        let rs = relating(&items[i].label, &items[j].label);
        let mut zs: Vec<_> = rs.iter().copied().filter(|&k| zone(k).is_some()).collect();
        moving.push(item_motion[i] != motion::FieldMotion::Still || item_motion[j] != motion::FieldMotion::Still);
        riding.push(moving[k] && rides(v, &items, &groups, (i, j)));
        let excused = if zs.is_empty() { Excuse::Stands } else { excuse(v, &items[i], &items[j], !moving[k] || riding[k]) };
        planned.still(v)?;
        set_aside.push(matches!(excused, Excuse::SetAside | Excuse::But { unread: None, .. }));
        less.push(matches!(excused, Excuse::But { .. }));
        unread.push(if let Excuse::But { unread, .. } = excused { unread } else { None });
        if matches!(excused, Excuse::SetAside) {
            zs.clear();
        }
        let mut inputs = v.doc.placed_reads(&items[i..=i]);
        inputs.extend(v.doc.placed_reads(&items[j..=j]));
        let mut z = zs.iter().filter_map(|&k| zone(k)).reduce(|a, b| v.doc.g.min(a, b));
        if let (Some(zone), Excuse::But { not, .. }) = (z, excused) {
            let out = v.doc.g.un(UnOp::Neg, not);
            z = Some(v.doc.g.max(zone, out));
        }
        if let Some(z) = z {
            let zone_moves = motion::FieldMotion::of(v, z) != motion::FieldMotion::Still;
            // A zone that moves may ride the carrier its parts ride. The frame below shows it, or declines:
            // a zone moving any other way leaves the pair to its whole motion.
            moving[k] |= zone_moves;
            if let Err(e) = v.want_for(&[z], zone_moves && !riding[k]) {
                let (a, b) = (&relations[zs[0]].a, &relations[zs[0]].b);
                unsolved[k] = Some(format!("contact zone of '{a}' and '{b}': {}", e.message));
            }
            inputs.push(z);
        }
        zones.push(z);
        pair_inputs.push(inputs);
        pair_relations.push(rs);
        pair_zones.push(zs);
    }
    let at = v.unspanned_moment().filter(|_| claims::model_reads_t(v));
    let pair_one_moment: Vec<Option<f64>> = pair_inputs.iter().map(|inputs| at.and_then(|_| claims::one_moment_of(v, inputs))).collect();
    let mut one_moment: Vec<(String, f64)> = Vec::new();
    for (k, &(i, j)) in candidates.iter().enumerate() {
        if let Some(t) = pair_one_moment[k] {
            one_moment.push((format!("pair {} & {}", items[i].label, items[j].label), t));
        }
    }
    if let Some(t) = at {
        for (i, it) in items.iter().enumerate() {
            let named = candidates.iter().enumerate().any(|(k, &(a, b))| (a == i || b == i) && pair_one_moment[k].is_some());
            let reads = v.doc.placed_reads(std::slice::from_ref(it));
            if !named && claims::one_moment_of(v, &reads).is_some() {
                one_moment.push((format!("instance {}", it.label), t));
            }
        }
    }
    let zone_inexact: Vec<bool> = zones.iter().map(|z| z.is_some_and(|z| reads_inexact(&mut seen, v, &certified, z))).collect();
    let (tols, mut pair_by): (Vec<f64>, Vec<_>) = candidates
        .iter()
        .map(|&(i, j)| match given {
            Some(x) => (x, Some(claims::AccuracyBy::Run)),
            None => {
                let (tol, parts) = claims::finest(accuracy, parts[i].iter().chain(&parts[j]).cloned());
                (tol, Some(parts).filter(|p| !p.is_empty()).map(claims::AccuracyBy::Tolerance))
            }
        })
        .unzip();
    let facts: Vec<Facts> = (0..candidates.len())
        .map(|k| {
            let (i, j) = candidates[k];
            let inexact = match measured[i] || measured[j] || zone_inexact[k] {
                true => v.inexact(&pair_inputs[k], &certified),
                false => Inexact::default(),
            };
            Facts {
                items: [items[i].label.clone(), items[j].label.clone()],
                zones: pair_zones[k].clone(),
                set_aside: set_aside[k],
                spring: spring(i, j),
                unread: unread[k],
                relations: pair_relations[k].clone(),
                inexact,
                whole: pair_whole[k],
                one_moment: pair_one_moment[k],
                accuracy_by: pair_by[k].take(),
                world: None,
            }
        })
        .collect();
    let followed = (0..candidates.len())
        .map(|k| {
            let (i, j) = candidates[k];
            unsolved[k].is_none() && crate::followed::shows_apart(v, [as_loaded[i], as_loaded[j]])
        })
        .collect();
    // A pair that stands still is searched at the numbers written, which asks nothing of the conditions it rests on: each is
    // first shown at every value of the allowances it reads, as that of a pair that moves is (`motion::scope_over`).
    let mut unshown: HashMap<usize, Option<String>> = HashMap::new();
    for k in (0..candidates.len()).filter(|&k| !moving[k]) {
        if unsolved[k].is_none() && !v.doc.solves.is_empty() {
            let mut why = |i: usize| unshown.entry(i).or_insert_with(|| v.doc.guard_within_allowances(i, &v.ctx)?.err()).clone();
            unsolved[k] = v.doc.solves_read(&pair_inputs[k]).into_iter().find_map(&mut why);
        }
    }
    let still: Vec<usize> = (0..candidates.len()).filter(|&k| (!moving[k] || riding[k]) && unsolved[k].is_none()).collect();
    let mut plan = Plan {
        accuracy,
        planning_incomplete: false,
        unplanned: Vec::new(),
        unsolved_items,
        unbounded_items: items.iter().zip(&whole).filter(|(_, w)| !**w).map(|(it, _)| it.label.clone()).collect(),
        apart,
        boxed_apart,
        spring_unchecked,
        within,
        relations,
        one_moment,
        items,
        candidates,
        regions,
        over,
        boxed,
        facts,
        zones,
        unsolved,
        riding,
        followed,
        ready: HashMap::new(),
        alone: Vec::new(),
        questions: Vec::new(),
        asks: Vec::with_capacity(still.len()),
        tols,
        planned: Some(planned),
    };
    let mut asked: HashMap<(u32, u64), usize> = HashMap::new();
    let mut banded_questions = Vec::new();
    let mut banded: std::collections::BTreeMap<usize, crate::Claim> = Default::default();
    if !v.doc.allowances.is_empty() || !v.doc.solves.is_empty() {
        for &k in still.iter().take_while(|_| !reached()) {
            if !claims::banded_reads(v, &pair_inputs[k]).is_empty() {
                let fields = placed_fields(v, &plan.items, plan.candidates[k]);
                banded.insert(k, claims::pair_claim(&mut v.doc.g, fields, plan.zones[k]));
            }
        }
        claims::Prepared::ways_ahead(v, &banded.values().cloned().collect::<Vec<_>>());
    }
    for &k in &still {
        if reached() {
            break;
        }
        // An allowance is ranged over its band, in the world: a frame's numbers and box are those of the values written.
        let claim = banded.remove(&k);
        let banded = claim.is_some();
        if let Some(claim) = claim {
            plan.boxed[k] = false;
            let known = plan.facts[k].whole.then_some(plan.regions[k]).and_then(known_reach);
            match claims::Prepared::of(v, vec![claim], claims::ClaimOptions { accuracy: Some(plan.tols[k]), res, ..Default::default() }, known) {
                Some(ready) => _ = plan.ready.insert(k, Arc::new(ready)),
                None => {
                    if !plan.riding[k] {
                        plan.alone.push(k);
                    }
                    continue;
                }
            }
        }
        let world = plan.world_question(v, k);
        plan.facts[k].world = Some(world.node);
        let (i, j) = plan.candidates[k];
        // Reuse the placed envelopes from the broad phase. A failed proof
        // goes back through world_question on the actual pair.
        if plan.facts[k].inexact.only_features() && !banded && plan.zones[k].is_none() && exact[i] && exact[j] {
            let a = envelopes[i].unwrap_or_else(|| v.doc.placed_field(&plan.items[i]));
            let b = envelopes[j].unwrap_or_else(|| v.doc.placed_field(&plan.items[j]));
            let (node, _) = clipped(v, &Claim::Disjoint(a, b), world.region);
            plan.asks.push((k, plan.questions.len(), None));
            // Parts that seat face to face are clear only to an accuracy. A coarse one
            // would hide an overlap the actual part may not have: ask to a micron.
            let tol = world.tol.min(super::accuracy(v));
            plan.questions.push(Question { outer: true, node, tol, ..world });
            continue;
        }
        let parts: Option<Vec<(u32, &str)>> =
            plan.facts[k].zones.iter().map(|&z| plan.relations[z].local.filter(|l| l.b.is_none() && !less[k]).map(|l| (l.a, plan.relations[z].a.as_str()))).collect();
        let frame =
            parts.filter(|_| !banded && plan.facts[k].whole && !plan.facts[k].inexact.any()).and_then(|p| pairs::framed(v, &plan.items[i], &plan.items[j], &p, plan.tols[k]));
        let Some(fr) = frame else {
            // What rides one carrier keeps to itself as it stands at one moment, where what it reads is shown to
            // (`Prepared`): the two parts, and a zone that stands still in a frame of theirs at the carrier or below.
            let zone_rides = |z: &usize| {
                let local = plan.relations[*z].local.filter(|l| l.b.is_none() && !less[k] && !v.doc.g.depends_on_t(l.a));
                let placed = [i, j].into_iter().find_map(|i| plan.items[i].links.iter().position(|l| l.path == plan.relations[*z].a));
                local.is_some() && placed.zip(groups[i]).is_some_and(|(at, carrier)| at + 1 >= carrier)
            };
            if plan.riding[k] && !(banded && plan.facts[k].zones.iter().all(zone_rides)) {
                continue;
            }
            let turn = if plan.facts[k].whole && !plan.facts[k].inexact.any() && plan.zones[k].is_none() && v.motion.is_none() && !banded && !v.ctx.p_spans.is_empty() {
                turn::question(v, [&plan.items[i], &plan.items[j]], &world)
            } else {
                None
            };
            if banded {
                banded_questions.push((k, world));
                continue;
            }
            plan.questions.push(turn.unwrap_or(world));
            plan.asks.push((k, plan.questions.len() - 1, None));
            continue;
        };
        let (fa, fb) = (fr.items[0].0, fr.items[1].0);
        let claim = claims::pair_claim(&mut v.doc.g, (fa, fb), fr.zone);
        let (node, except) = clipped(v, &claim, fr.region);
        let question = Question { outer: false, node, except, region: fr.region, tol: plan.tols[k], framed: true, turn: None, ready: None, thinnest: None };
        if plan.riding[k] && claims::reads_t(v, &[question.node]) {
            continue;
        }
        let q = *asked.entry((question.node, question.tol.to_bits())).or_insert_with(|| {
            plan.questions.push(question);
            plan.questions.len() - 1
        });
        plan.asks.push((k, q, Some(fr)));
    }
    // After the rest, in batches of their own: they take longer, and a stop is to leave the others answered.
    for (k, q) in banded_questions {
        plan.asks.push((k, plan.questions.len(), None));
        plan.questions.push(q);
    }
    Ok(plan)
}

/// How many of each item's links move it over the motion as one rigid body: None where they do not.
pub(super) fn carriers(v: &mut ModelView, items: &[Item], item_motion: &[motion::FieldMotion]) -> Vec<Option<usize>> {
    match v.motion {
        Some(span) => items.iter().zip(item_motion).map(|(it, &m)| if m == motion::FieldMotion::UnboundedSpeed { None } else { motion::rigid_group(v, it, span) }).collect(),
        None => vec![Some(0); items.len()],
    }
}

/// Whether two items keep one place to each other all the while one rigid carrier moves them.
pub(super) fn rides(v: &mut ModelView, items: &[Item], groups: &[Option<usize>], (i, j): (usize, usize)) -> bool {
    let (Some(m), Some(n)) = (groups[i], groups[j]) else { return false };
    if m == 0 || m != n {
        return false;
    }
    let (a, b) = (&items[i].links, &items[j].links);
    let same = |k: usize| a[..k].iter().zip(&b[..k]).all(|(a, b)| a.path == b.path && a.at == b.at);
    same(m)
        || same(m - 1)
            && motion::riding::common_frame(&mut v.doc, &a[m - 1], &b[m - 1]).is_some_and(|last| {
                [&a[m - 1], &b[m - 1]].into_iter().all(|l| l.at == last || v.doc.frame_offset(&last, &l.at).is_some_and(|off| !claims::reads_t(v, &off.entries())))
            })
}

fn pair_region(v: &mut ModelView, items: &[Item], (i, j): (usize, usize), bounds: &[Option<(V3, V3, f64)>], whole: &[bool]) -> ((V3, V3), bool) {
    let (mut lo, mut hi) = ([f64::NEG_INFINITY; 3], [f64::INFINITY; 3]);
    for k in [i, j].into_iter().filter(|&k| whole[k]) {
        let (a, b, _) = bounds[k].unwrap();
        lo = std::array::from_fn(|d| lo[d].max(a[d]));
        hi = std::array::from_fn(|d| hi[d].min(b[d]));
    }
    let mut w = whole[i] || whole[j];
    if !w {
        let f = placed_intersection(v, items, (i, j));
        let r = v.reach(f);
        (lo, hi, w) = (r.lo, r.hi, r.whole);
    }
    let pad = 1e-6 * max_extent(lo, hi).max(1e-9);
    ((lo.map(|v| v - pad), hi.map(|v| v + pad)), w)
}

pub fn at_one_moment(v: &mut ModelView) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if !claims::model_reads_t(v) || v.motion_over(v.doc.spans_hull()).is_err() || v.unspanned_moment().is_none() {
        return out;
    }
    let tops: Vec<String> = v.doc.assemblies.iter().filter(|a| a.of.is_none() && a.name != "root" && !v.doc.placed(&a.name)).map(|a| a.name.clone()).collect();
    for name in std::iter::once(None).chain(tops.into_iter().map(Some)) {
        let items = match &name {
            None => default_items(v),
            Some(n) => v.doc.items(n).map_err(InkError::from),
        };
        let target = v.doc.target(name.as_deref().unwrap_or("root"));
        let Ok(items) = items else { continue };
        let mut reads = v.doc.placed_reads(&items);
        reads.extend(target.as_ref().map_or_else(Vec::new, |t| v.doc.relations_of(t)).iter().filter_map(|r| r.zone));
        if claims::one_moment_of(v, &reads).is_none() {
            continue;
        }
        let Ok(p) = plan(v, items, target.as_ref(), None, None) else { continue };
        for (what, _) in p.one_moment {
            if !out.contains(&what) {
                out.push(what);
            }
        }
    }
    out
}

/// The reach of a pair in a box both parts are known to meet in and nowhere else, over every number they read.
fn known_reach((lo, hi): (V3, V3)) -> Option<crate::Reach> {
    let whole = lo.iter().chain(&hi).all(|x| x.is_finite()) && (0..3).all(|d| lo[d] <= hi[d]);
    whole.then_some(crate::Reach { lo, hi, whole, stopped: false })
}
