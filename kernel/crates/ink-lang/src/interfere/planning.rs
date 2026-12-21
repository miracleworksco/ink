use super::*;
use crate::motion;
use crate::pairs;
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
    if all.len() < 2 {
        return Err(InkError::msg("interfere needs a target with at least two instances"));
    }
    if reached() {
        return Ok(Plan { accuracy: accuracy.unwrap_or_else(|| v.accuracy()), planning_incomplete: true, ..Default::default() });
    }
    v.scope_question()?;
    let (planned_motion, planned_ctx) = (v.motion, v.ctx.clone());
    let given = accuracy;
    let accuracy = accuracy.unwrap_or_else(|| v.accuracy());
    let stopped = || Ok(Plan { accuracy, planning_incomplete: true, ..Default::default() });
    let (mut items, mut unsolved_items, mut item_motion) = (Vec::new(), Vec::new(), Vec::new());
    for it in all {
        if reached() {
            return stopped();
        }
        // One writing of a turn, a joint's or the shape's own: what follows reads a placement.
        let it = match v.motion {
            Some(span) => motion::carried_turn(v, it, span),
            None => it,
        };
        let motion = motion::FieldMotion::of_item(v, &it);
        let reads = v.doc.placed_reads(std::slice::from_ref(&it));
        match v.refusal(&reads).filter(|_| motion == motion::FieldMotion::Still) {
            Some(e) => unsolved_items.push((it.label.clone(), e)),
            None => {
                items.push(it);
                item_motion.push(motion);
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
    let certified = v.certified();
    let mut seen: HashMap<u32, bool> = HashMap::new();
    let measured: Vec<bool> = items.iter().map(|it| v.doc.placed_reads(std::slice::from_ref(it)).into_iter().any(|f| reads_inexact(&mut seen, v, &certified, f))).collect();
    let (mut bounds, mut whole, mut over) = (Vec::with_capacity(items.len()), Vec::with_capacity(items.len()), Vec::with_capacity(items.len()));
    for (b, w, o) in motion::boxes_of(v, &items, &item_motion) {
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
    let exact: Vec<bool> = measured.iter().map(|m| !m).collect();
    let Some((candidates, boxed_apart, among)) = pairs::candidate_pairs(&bounds, &whole, &over, &[&exact]) else { return stopped() };
    if reached() {
        return stopped();
    }
    drop(over);
    let apart = among[0];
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
    let mut pair_inputs: Vec<Vec<u32>> = Vec::with_capacity(candidates.len());
    let mut zones: Vec<Option<u32>> = Vec::with_capacity(candidates.len());
    let mut unsolved: Vec<Option<String>> = vec![None; candidates.len()];
    let groups: Vec<Option<usize>> = match v.motion {
        Some(span) => items.iter().zip(&item_motion).map(|(it, &m)| if m == motion::FieldMotion::UnboundedSpeed { None } else { motion::rigid_group(v, it, span) }).collect(),
        None => vec![Some(0); items.len()],
    };
    let rides = |v: &mut ModelView, i: usize, j: usize| match (groups[i], groups[j]) {
        (Some(m), Some(n)) if m > 0 && m == n => {
            items[i].links[..m].iter().zip(&items[j].links).all(|(a, b)| a.path == b.path && a.at == b.at)
                || (items[i].links[..m - 1].iter().zip(&items[j].links[..m - 1]).all(|(a, b)| a.path == b.path && a.at == b.at)
                    && motion::riding::common_frame(&mut v.doc, &items[i].links[m - 1], &items[j].links[m - 1]).is_some_and(|last| {
                        [&items[i].links[m - 1], &items[j].links[m - 1]]
                            .into_iter()
                            .all(|l| l.at == last || v.doc.frame_offset(&last, &l.at).is_some_and(|off| !claims::reads_t(v, &off.entries())))
                    }))
        }
        _ => false,
    };
    let mut moving: Vec<bool> = Vec::with_capacity(candidates.len());
    let mut riding: Vec<bool> = Vec::with_capacity(candidates.len());
    for (k, &(i, j)) in candidates.iter().enumerate() {
        if reached() {
            return stopped();
        }
        let rs = relating(&items[i].label, &items[j].label);
        let zs: Vec<_> = rs.iter().copied().filter(|&k| zone(k).is_some()).collect();
        let mut inputs = v.doc.placed_reads(&items[i..=i]);
        inputs.extend(v.doc.placed_reads(&items[j..=j]));
        moving.push(item_motion[i] != motion::FieldMotion::Still || item_motion[j] != motion::FieldMotion::Still);
        riding.push(moving[k] && rides(v, i, j));
        let z = zs.iter().filter_map(|&k| zone(k)).reduce(|a, b| v.doc.g.min(a, b));
        if let Some(z) = z {
            let zone_moves = motion::FieldMotion::of(v, z) != motion::FieldMotion::Still;
            // A zone that moves may ride the carrier its parts ride. The frame below shows it, or declines:
            // a zone moving any other way leaves the pair to its whole motion.
            moving[k] |= zone_moves;
            if let Some(e) = v.refusal(&[z]).filter(|_| !zone_moves || riding[k]) {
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
                true => v.doc.inexact(&pair_inputs[k], &certified),
                false => Inexact::default(),
            };
            Facts {
                items: [items[i].label.clone(), items[j].label.clone()],
                zones: pair_zones[k].clone(),
                relations: pair_relations[k].clone(),
                inexact,
                whole: pair_whole[k],
                one_moment: pair_one_moment[k],
                accuracy_by: pair_by[k].take(),
                world: None,
            }
        })
        .collect();
    let still: Vec<usize> = (0..candidates.len()).filter(|&k| (!moving[k] || riding[k]) && unsolved[k].is_none()).collect();
    let mut plan = Plan {
        accuracy,
        planning_incomplete: false,
        unsolved_items,
        unbounded_items: items.iter().zip(&whole).filter(|(_, w)| !**w).map(|(it, _)| it.label.clone()).collect(),
        apart,
        boxed_apart,
        relations,
        one_moment,
        items,
        candidates,
        regions,
        boxed,
        facts,
        zones,
        unsolved,
        riding,
        banded_still: Vec::new(),
        questions: Vec::new(),
        asks: Vec::with_capacity(still.len()),
        tols,
        planned_motion,
        planned_ctx: Some(planned_ctx),
    };
    let mut asked: HashMap<(u32, u64), usize> = HashMap::new();
    for &k in &still {
        if reached() {
            break;
        }
        // The shared search sees the nominal context. A placement, shape
        // or contact zone with an outstanding error band needs the ordinary
        // claim checker, even when both parts ride in one rigid frame.
        if (!v.doc.allowances.is_empty() || !v.doc.solves.is_empty()) && !claims::banded_reads(v, &pair_inputs[k]).is_empty() {
            plan.boxed[k] = false;
            if !plan.riding[k] {
                plan.banded_still.push(BandedPair { k, carried: None });
            } else if plan.facts[k].whole && !plan.facts[k].inexact.any() {
                let (i, j) = plan.candidates[k];
                let parts: Option<Vec<(u32, &str)>> =
                    plan.facts[k].zones.iter().map(|&z| plan.relations[z].local.filter(|l| l.b.is_none()).map(|l| (l.a, plan.relations[z].a.as_str()))).collect();
                if let Some(parts) = parts
                    && let Some(local) = motion::riding::carried_with_zones(v, &plan.items[i], &plan.items[j], &parts)
                {
                    plan.banded_still.push(BandedPair { k, carried: Some(local) });
                }
            }
            continue;
        }
        let world = plan.world_question(v, k);
        plan.facts[k].world = Some(world.node);
        let (i, j) = plan.candidates[k];
        let parts: Option<Vec<(u32, &str)>> =
            plan.facts[k].zones.iter().map(|&z| plan.relations[z].local.filter(|l| l.b.is_none()).map(|l| (l.a, plan.relations[z].a.as_str()))).collect();
        let frame = parts.filter(|_| plan.facts[k].whole && !plan.facts[k].inexact.any()).and_then(|p| pairs::framed(v, &plan.items[i], &plan.items[j], &p, plan.tols[k]));
        let Some(fr) = frame else {
            if plan.riding[k] {
                continue;
            }
            let turn = if plan.facts[k].whole && !plan.facts[k].inexact.any() && plan.zones[k].is_none() && v.motion.is_none() && !v.ctx.p_spans.is_empty() {
                turn::question(v, [&plan.items[i], &plan.items[j]], &world)
            } else {
                None
            };
            plan.questions.push(turn.unwrap_or(world));
            plan.asks.push((k, plan.questions.len() - 1, None));
            continue;
        };
        let (fa, fb) = (fr.items[0].0, fr.items[1].0);
        let f = v.doc.g.max(fa, fb);
        let (node, except) = clipped_overlap(v, f, fr.zone, fr.region);
        let question = Question { node, except, region: fr.region, tol: plan.tols[k], framed: true, turn: None };
        if plan.riding[k] && claims::reads_t(v, &[question.node]) {
            continue;
        }
        let q = *asked.entry((question.node, question.tol.to_bits())).or_insert_with(|| {
            plan.questions.push(question);
            plan.questions.len() - 1
        });
        plan.asks.push((k, q, Some(fr)));
    }
    Ok(plan)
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
