use super::left_out;
use super::mesh_output::regions_json;
use super::target::{bound_all, whole_placed_field};
use rayon::prelude::*;

use crate::{
    Arc, Args, CliView, InkError, J, Names, Reach, Records, Session, Tape, V3, Value, inexact_fields, json, json_arg, json_v3, max_extent, n, param_names, parse_points,
    proof_json, query, union_bounds, v3,
};

/// Points read together where there are many.
const READ_TOGETHER: usize = 64;

/// At each of `pts`, the value and its rates (`eval_dual_params`), and the value's rounding band
/// where that spans 0. Many points are read neighbours together, on the tape cut to the box they
/// lie in: the choices it drops are never taken there, so each reads what the whole tape gives.
pub(super) fn point_reads(tape: &Tape, ctx: &ink::eval::Ctx, pts: &[V3], params: &[u32]) -> Vec<(Vec<f64>, Option<ink::interval::I>)> {
    use ink::interval::I;
    let read = |tape: &Tape, p: V3| {
        let d = ink::eval::eval_dual_params(tape, ctx, p, params);
        let band = (d[0] != 0.0).then(|| ink::eval::eval_interval(tape, ctx, p.map(I::point), None));
        (d, band.filter(|b| b.lo <= 0.0 && b.hi >= 0.0 && b.lo < b.hi))
    };
    if pts.len() < 4 * READ_TOGETHER {
        return pts.par_iter().map(|&p| read(tape, p)).collect();
    }
    let span = |of: &mut dyn Iterator<Item = V3>| {
        of.fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(lo, hi), p| (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k]))))
    };
    let (lo, hi) = span(&mut pts.iter().copied());
    // Along a curve that keeps neighbours near: the bits of each axis' place, taken in turn.
    let place = |p: V3| {
        let at: [u64; 3] = std::array::from_fn(|k| (1023.0 * (p[k] - lo[k]) / (hi[k] - lo[k]).max(f64::MIN_POSITIVE)) as u64);
        (0..30).fold(0u64, |key, bit| key | ((at[bit % 3] >> (bit / 3)) & 1) << bit)
    };
    let mut order: Vec<(u64, usize)> = pts.par_iter().enumerate().map(|(i, &p)| (place(p), i)).collect();
    order.par_sort_unstable();
    let mut found: Vec<(usize, _)> = order
        .par_chunks(READ_TOGETHER)
        .flat_map_iter(|near| {
            let (lo, hi) = span(&mut near.iter().map(|&(_, i)| pts[i]));
            let mut choices = vec![ink::tape::BOTH; tape.len()];
            let _ = ink::eval::eval_interval(tape, ctx, std::array::from_fn(|k| I::new(lo[k], hi[k])), Some(&mut choices));
            let cut = tape.simplify(&choices);
            near.iter().map(|&(_, i)| (i, read(&cut, pts[i]))).collect::<Vec<_>>()
        })
        .collect();
    found.par_sort_unstable_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

/// Each target's tape, points and table on a thread of its own (a robot's
/// 1,155 at once), after what of its attributes reads the session, on this one.
/// The keys a target asks for are noted in target order, as one thread at a
/// time would: a refused key's hint lists those asked so far.
///
/// Its rates (`d_dparams`) are of the params it reads that are not 0 at one of
/// the points, and those `--keys` names (`d_dparams.w`); `--all-params`, every
/// param's. Only the params it reads are differentiated: the rest are 0. (A
/// robot's 1,155 targets each read a few of its 2,492 params: every rate was
/// 115 MB at one point.)
pub(crate) fn cmd_eval(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let pts = parse_points(a)?;
    let items = s.items(a)?;
    let shape = Records::new(a);
    let fields: Vec<u32> = items.iter().map(|it| s.doc.placed_field(it)).collect();
    let mut asked: Vec<Vec<String>> = vec![Vec::new(); items.len()];
    let mut attrs: Vec<Vec<(String, Attr)>> = Vec::new();
    for (it, asked) in items.iter().zip(&mut asked) {
        if !shape.wants("attrs") {
            continue;
        }
        let all = s.doc.placed_attrs(it);
        let named: Vec<_> = all
            .iter()
            .filter(|(k, v)| {
                !matches!(v, Value::Data(_)) || {
                    asked.push(format!("attrs.{k}"));
                    shape.names_quietly(&format!("attrs.{k}"))
                }
            })
            .collect();
        let build_attr = |v: &Value| build_attr_tree(s, v);
        attrs.push(named.iter().map(|(k, v)| (k.clone(), build_attr(v))).collect());
    }
    let (g, ctx, tags) = (&s.doc.g, &s.ctx, &s.doc.g.tag_names);
    let all_params = a.flag("all-params")?;
    let declared = || s.doc.params.iter().map(|p| p.name.as_str());
    let keys = a.opts.get("keys").into_iter().flatten().flat_map(|k| k.split(','));
    if let Some(k) = keys.filter_map(|k| k.trim().strip_prefix("d_dparams.")).find(|k| !declared().any(|p| p == *k)) {
        let all: Vec<&str> = declared().collect();
        let hint = ink::lang::closest(k, declared()).unwrap_or_else(|| match all.len() {
            0 => "it declares no params".into(),
            1..=12 => format!("its params: {}", all.join(", ")),
            n => format!("it declares {n} params: ink check lists them"),
        });
        return Err(InkError { hint: Some(hint), ..InkError::msg(format!("--keys d_dparams.{k}: no param '{k}'")) });
    }
    let params: Option<Vec<&String>> = shape.has("d_dparams").then(|| s.doc.params.iter().map(|p| &p.name).collect());
    let named: Vec<u32> = params.iter().flatten().enumerate().filter(|(_, p)| shape.names_quietly(&format!("d_dparams.{p}"))).map(|(k, _)| k as u32).collect();
    let tables: Vec<Result<J, Vec<J>>> = fields
        .par_iter()
        .enumerate()
        .map(|(i, &f)| {
            let tape = Tape::new(g, f);
            let compiled_attrs: Option<Vec<(&String, CompiledAttr<'_>)>> = attrs.get(i).map(|a| a.iter().map(|(k, a)| (k, a.compile(g))).collect());
            let read = if params.is_some() { tape.params_read() } else { Vec::new() };
            let reads = point_reads(&tape, ctx, &pts, &read);
            // Each param answered and its rate's place in a dual, None where the tape does not read it.
            let rated: Vec<(&String, Option<usize>)> = params
                .iter()
                .flatten()
                .enumerate()
                .filter_map(|(k, &name)| {
                    let lane = read.binary_search(&(k as u32)).ok().map(|i| 5 + i);
                    let moves = lane.is_some_and(|l| reads.iter().any(|(d, _)| d[l] != 0.0));
                    (all_params || moves || named.contains(&(k as u32))).then_some((name, lane))
                })
                .collect();
            // Asked of all the points at once: one by one costs each of them a batch's width.
            let all_defined = pts.len() > 1 && ink::eval::undefined_cases(&tape, ctx, &pts).is_empty();
            let res: Vec<J> = pts
                .par_iter()
                .zip(&reads)
                .map(|(&p, (d, band))| {
                    let inside = if band.is_some() { None } else { ink::sign::at(&tape, ctx, p, d[0]) };
                    let mut r = json!({"point": v3(p), "value": n(d[0]), "inside": inside, "grad": v3([d[1], d[2], d[3]]), "d_dt": n(d[4])});
                    if let Some(b) = band {
                        r["band"] = json!([b.lo, b.hi]);
                    }
                    if params.is_some() {
                        r["d_dparams"] = rated.iter().map(|&(name, lane)| (name.clone(), n(lane.map_or(0.0, |l| d[l])))).collect::<serde_json::Map<_, _>>().into();
                    }
                    if let Some(a) = &compiled_attrs {
                        r["attrs"] = a.iter().map(|(k, a)| ((*k).clone(), a.eval(ctx, p))).collect::<serde_json::Map<_, _>>().into();
                    }
                    let undefined: Vec<J> = if all_defined { Vec::new() } else { ink::eval::undefined_cases(&tape, ctx, &[p]) }
                        .iter()
                        .map(|u| {
                            json!(match u.name {
                                Some(t) => format!("{} in '{}'", u.what, tags[t as usize]),
                                None => u.what.to_string(),
                            })
                        })
                        .collect();
                    if !undefined.is_empty() {
                        r["undefined"] = json!(undefined);
                    }
                    r
                })
                .collect();
            shape.table(&res, &["undefined"]).ok_or(res)
        })
        .collect();
    let mut out = Vec::new();
    for ((it, asked), table) in items.iter().zip(asked).zip(tables) {
        if !pts.is_empty() {
            shape.ask("d_dparams");
            shape.ask("attrs");
        }
        asked.iter().for_each(|k| shape.ask(k));
        let results = match table {
            Ok(t) => t,
            Err(res) => shape.shape(res, &["undefined"])?,
        };
        // Built, not json!: that copies each value it is given, here all of the answer.
        out.push(J::Object([("target".to_string(), J::String(it.label.clone())), ("results".to_string(), results)].into_iter().collect()));
    }
    Ok(J::Object([("targets".to_string(), J::Array(out))].into_iter().collect()))
}

/// An attribute at the points: fields (including inside vectors such as `color`) compile their
/// tapes once on their target's parallel worker instead of per point on the main thread.
enum Attr {
    Const(J),
    Field(u32),
    Vec(Vec<Attr>),
}

enum CompiledAttr<'a> {
    Const(&'a J),
    Field(Tape),
    Vec(Vec<CompiledAttr<'a>>),
}

fn build_attr_tree(s: &Session, v: &Value) -> Attr {
    match v {
        Value::Field(f, _) if s.doc.g.as_const(*f).is_none() && !crate::cli::session::none_yet(s, *f) => Attr::Field(*f),
        Value::Vec(items) => Attr::Vec(items.iter().map(|i| build_attr_tree(s, i)).collect()),
        _ => Attr::Const(s.value_at(v, [0.0; 3])),
    }
}

impl Attr {
    fn compile<'a>(&'a self, g: &ink::graph::Graph) -> CompiledAttr<'a> {
        match self {
            Attr::Const(j) => CompiledAttr::Const(j),
            Attr::Field(f) => CompiledAttr::Field(Tape::new(g, *f)),
            Attr::Vec(items) => CompiledAttr::Vec(items.iter().map(|i| i.compile(g)).collect()),
        }
    }
}

impl CompiledAttr<'_> {
    fn eval(&self, ctx: &ink::eval::Ctx, p: V3) -> J {
        match self {
            CompiledAttr::Const(j) => (*j).clone(),
            CompiledAttr::Field(t) => n(ink::eval::eval_point(t, ctx, p)),
            CompiledAttr::Vec(items) => J::Array(items.iter().map(|i| i.eval(ctx, p)).collect()),
        }
    }
}

pub(crate) fn cmd_bounds(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let items = s.items(a)?;
    bounds_for_items(s, &items, a.cell("res")?.unwrap_or(f64::INFINITY))
}

pub(crate) fn bounds_for_items(s: &mut Session, items: &[crate::Item], res: f64) -> Result<J, InkError> {
    bound_all(s, items);
    let enclosures: Vec<_> = items.iter().map(|it| s.item_bounds_checked(it).map_err(|_| InkError::bounds_stopped(&it.label))).collect::<Result<_, _>>()?;
    let boxes = enclosures.iter().filter_map(|(b, _)| b.map(|b| (b.0, b.1)));
    let fields = s.doc.placed_reads(items);
    ink::validity::refuse(&s.doc, &s.ctx, &fields, boxes, res)?;
    let mut out = Vec::new();
    let mut all = Vec::new();
    let mut open = !s.refused.is_empty();
    for (it, (bounds, whole)) in items.iter().zip(enclosures) {
        open |= !whole;
        let mut r = match bounds {
            Some((lo, hi, h)) => {
                if whole {
                    all.push((lo, hi, h));
                }
                json!({"target": it.label, "min": v3(lo), "max": v3(hi), "size": v3([hi[0]-lo[0], hi[1]-lo[1], hi[2]-lo[2]]), "cell": n(h)})
            }
            None if whole => json!({"target": it.label, "empty": true}),
            None => json!({"target": it.label}),
        };
        if !whole {
            r["unbounded"] = json!(true);
        }
        out.push(r);
    }
    let union = if open { None } else { union_bounds(&all).map(|(lo, hi)| json!({"min": v3(lo), "max": v3(hi)})) };
    Ok(json!({"targets": out, "union": union, "envelope": ENVELOPE}))
}

/// What a bounds box is, said in its answer: read as a part's size, 31 x 31 x 5 was printed for a 30 x 30 x 4 plate.
const ENVELOPE: &str = "outer: each box encloses its target with cell standoff. Not the part's dimensions; use ink ray or mesh_extents.";

pub(super) fn parse_v3(a: &Args, key: &str) -> Result<V3, InkError> {
    if let Some(p) = a.get(key).and_then(ink::lang::command::typed_v3) {
        return Ok(p);
    }
    let v = json_arg(a, key)?.ok_or_else(|| InkError::msg(format!("needs --{key} '[x,y,z]'")))?;
    json_v3(&v).ok_or_else(|| InkError::msg(format!("--{key} must be a JSON array of 3 numbers [x,y,z]")))
}

fn names_at(s: &Session, tape: &Tape, p: V3) -> Vec<String> {
    ink::eval::provenance(tape, &s.ctx, p).iter().map(|&t| s.doc.g.tag_names[t as usize].clone()).collect()
}

/// Validate hit fields, then reserve columns before Records infers their order from the first
/// row. A bare nearest still expands as one object, or stays null if all miss.
fn ray_columns(a: &Args, records: &Records, rows: &mut [J]) -> Result<(), InkError> {
    const FIELDS: [&str; 8] = ["target", "t", "point", "normal", "name", "path", "starts_inside", "rounding"];
    let mut selected = [false; FIELDS.len()];
    for raw in a.opts.get("keys").into_iter().flatten().flat_map(|k| k.split(',')).map(str::trim) {
        if let Some(key) = raw.strip_prefix("nearest.") {
            let Some(i) = FIELDS.iter().position(|&k| k == key) else {
                let names = FIELDS.map(|k| format!("nearest.{k}"));
                let hint = ink::lang::closest(&format!("nearest.{key}"), names.iter().map(String::as_str)).unwrap_or_else(|| format!("hit fields: {}", names.join(", ")));
                return Err(InkError { hint: Some(hint), ..InkError::msg(format!("--keys: no record has 'nearest.{key}'")) });
            };
            selected[i] = true;
        } else if FIELDS.contains(&raw) {
            return Err(InkError {
                hint: Some(format!("did you mean 'nearest.{raw}'? keys here: from, dir, max, nearest, hits. A dot steps into one (KEY.SUBKEY)")),
                ..InkError::msg(format!("--keys: no record has '{raw}'"))
            });
        }
    }
    if a.get("rays").is_none() {
        return Ok(());
    }
    if !a.opts.contains_key("keys") || records.names_exactly("nearest") {
        if !rows.iter().any(|r| r["nearest"].is_object()) {
            return Ok(());
        }
        for (i, key) in FIELDS.iter().enumerate() {
            selected[i] |= rows.iter().any(|r| r["nearest"].get(key).is_some());
        }
    }
    if let Some(first) = rows.first_mut() {
        let mut hit = first["nearest"].take();
        for (key, keep) in FIELDS.into_iter().zip(selected) {
            if keep {
                first["nearest"][key] = hit[key].take();
            }
        }
    }
    Ok(())
}

pub(crate) fn cmd_ray(s: &mut Session, a: &Args) -> Result<J, InkError> {
    use rayon::prelude::*;
    let rays: Vec<(V3, V3)> = match json_arg(a, "rays")? {
        Some(v) => v
            .as_array()
            .and_then(|l| {
                l.iter()
                    .map(|r| {
                        let r = r.as_array().filter(|r| r.len() == 2)?;
                        Some((json_v3(&r[0])?, json_v3(&r[1])?))
                    })
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| InkError::msg("--rays expects [[[ox,oy,oz],[dx,dy,dz]], ...]"))?,
        None => vec![(parse_v3(a, "from")?, parse_v3(a, "dir")?)],
    };
    let rays: Vec<(V3, V3)> = rays
        .into_iter()
        .map(|(o, d)| Ok((o, ink::v3::direction(d).ok_or_else(|| InkError::msg("ray directions must be non-zero and finite"))?)))
        .collect::<Result<_, InkError>>()?;
    let accuracy = a.f64("accuracy")?;
    if accuracy.is_some_and(|mm| !(mm > 0.0 && mm.is_finite())) {
        return Err(InkError::msg("--accuracy expects a length above 0, mm"));
    }
    let items = s.items(a)?;
    let fields: Vec<u32> = items.iter().map(|it| s.doc.placed_field(it)).collect();
    let targets: Vec<(String, Arc<Tape>, Tape)> = items.iter().zip(&fields).map(|(it, &f)| (it.label.clone(), s.clipped(f), Tape::new(&s.doc.g, f))).collect();
    let reaches: Vec<Reach> = fields.iter().map(|&f| s.reach(f)).collect();
    for (it, r) in items.iter().zip(&reaches) {
        r.check_stopped(&it.label)?;
    }
    let (lo, hi) = reaches.iter().map(|r| (r.lo, r.hi)).fold(ink::v3::EMPTY_BOX, ink::v3::box_union);
    let open = reaches.iter().any(|r| !r.whole);
    // What is not available may stand nearer.
    let partly = !s.refused.is_empty();
    let (ctx, tag_names) = (&s.ctx, &s.doc.g.tag_names);
    let ext = max_extent(lo, hi);
    let locals: Vec<ink::octree::Local> = targets.iter().map(|(_, tape, _)| ink::octree::Local::new(tape, ctx, lo, ext / 256.0)).collect();
    let mut out: Vec<J> = rays
        .par_iter()
        .map(|&(o, dir)| {
            let exit = (0..3).filter(|&k| dir[k] != 0.0).map(|k| ((if dir[k] > 0.0 { hi[k] } else { lo[k] }) - o[k]) / dir[k]).fold(f64::INFINITY, f64::min).max(0.0);
            let tmax = exit;
            let mut hits = Vec::new();
            for ((label, _, raw), local) in targets.iter().zip(&locals) {
                if let Some(query::RayHit { t, rounding }) = query::ray_to(local, o, dir, (0.0, tmax), query::Side::Inside, accuracy.unwrap_or(1e-9 * tmax.max(1.0))) {
                    let p = [o[0] + t * dir[0], o[1] + t * dir[1], o[2] + t * dir[2]];
                    let g = ink::eval::eval_grads(raw, ctx, &[p])[0];
                    let normal = match t == 0.0 {
                        true => None,
                        false => ink::v3::direction([g[1], g[2], g[3]]),
                    };
                    let names: Vec<String> = ink::eval::provenance(raw, ctx, p).iter().map(|&t| tag_names[t as usize].clone()).collect();
                    let mut hit = json!({"target": label, "t": n(t), "point": v3(p), "normal": normal.map_or(J::Null, v3),
                        "name": names.last().cloned().unwrap_or_default(), "path": names});
                    if t == 0.0 {
                        hit["starts_inside"] = json!(true);
                    }
                    if let Some(w) = rounding {
                        hit["rounding"] = json!(n(w));
                    }
                    hits.push((t, hit));
                }
            }
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            let hits: Vec<J> = hits.into_iter().map(|h| h.1).collect();
            json!({"from": v3(o), "dir": v3(dir), "max": n(tmax), "nearest": hits.first().filter(|_| !partly), "hits": hits})
        })
        .collect();
    let records = Records::new(a);
    ray_columns(a, &records, &mut out)?;
    let mut r = match a.get("rays") {
        None => records.picked(out, &[], &[])?.remove(0),
        Some(_) => json!({"rays": records.shape(out, &[])?}),
    };
    if open {
        r["unbounded"] = json!(true);
    }
    Ok(r)
}

/// The two targets `ink distance` is asked of: `--a` and `--b`, or the two names after the file.
pub(crate) fn distance_targets(a: &Args) -> Result<[&str; 2], InkError> {
    match (a.get("a"), a.get("b"), a.extra.as_slice()) {
        (Some(p), Some(q), []) => Ok([p, q]),
        (None, None, [p, q]) => Ok([p, q]),
        _ => Err(InkError::msg("distance needs two targets: ink distance FILE A B (or --a A --b B)")),
    }
}

/// Whether `fa` and `fb` keep `gap` apart, as `(require (clearance A B GAP))` and `ink interfere` decide it: at 0,
/// that nothing deeper than the accuracy is inside both.
fn keeps(s: &mut Session, fa: u32, fb: u32, gap: f64, opts: ink::claims::ClaimOptions) -> Result<J, InkError> {
    let check = ink::claims::stand_apart(s, fa, fb, gap, opts)?;
    let mut row = ink::lang::answer::check_json(&check, &param_names(s));
    row["required"] = n(gap);
    Ok(row)
}

/// Said of an overlap that passes: that it is one, how deep, and how to ask for a stricter answer.
pub(crate) fn within_accuracy(depth: f64, accuracy: f64) -> String {
    let [depth, accuracy] = [ink::claims::sig_down(depth), ink::claims::sig(accuracy)];
    format!("They overlap, by at least {depth} mm. That passes at the accuracy asked, {accuracy} mm: a smaller --accuracy is stricter")
}

pub(crate) fn cmd_distance(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let union = |s: &mut Session, t: &str| -> Result<_, InkError> {
        let all = s.doc.items(t)?;
        let items = s.readable(a, all)?;
        // How far apart they are is one answer, of all there is of both.
        if let Some((who, e)) = s.refused.first() {
            return Err(ink::lang::not_available(who, e));
        }
        let shapes: Vec<u32> = items.iter().map(|it| s.doc.placed_field(it)).collect();
        Ok((s.doc.reduce(ink::graph::BinOp::Min, &shapes), t.to_string(), items))
    };
    let [ta, tb] = distance_targets(a)?;
    let (fa, la, left) = union(s, ta)?;
    let (fb, lb, right) = union(s, tb)?;
    let res = a.cell("res")?;
    let accuracy = accuracy_asked(a)?;
    let gap = a.f64("min-clearance")?;
    if let Some(x) = gap.filter(|x| !(*x >= 0.0 && x.is_finite())) {
        return Err(InkError::msg(format!("--min-clearance expects a gap of 0 or more, got '{x}'")));
    }
    let opts = ink::claims::ClaimOptions { res, accuracy, ..Default::default() };
    let (ra, rb) = (s.reach(fa), s.reach(fb));
    if let Err(e) = ra.check_stopped(&la).and_then(|()| rb.check_stopped(&lb)) {
        return Ok(json!({"a": la, "b": lb, "overlapping": null, "stopped": true, "reason": e.message, "boxes": 0,
            "distance": {"lower_proven": 0.0, "upper_witness": null},
            "witness": {"on_a": null, "on_b": null, "name_a": null, "name_b": null}}));
    }
    let finest = res.unwrap_or(f64::INFINITY).min(accuracy.unwrap_or_else(|| s.accuracy()));
    ink::validity::refuse(&s.doc, &s.ctx, &[fa, fb], [(ra.lo, ra.hi), (rb.lo, rb.hi)], finest)?;
    let both = s.doc.g.max(fa, fb);
    let inexact = s.inexact(&[fa, fb], &s.certified());
    let (meet, all) = s.prove_with(both, &s.proof_options(res, 0.0));
    let mut labels = left.iter().chain(&right).map(|i| i.label.as_str());
    let spring = s.doc.spring_motion_for(labels.clone()).is_some_and(|s| labels.next().is_some_and(|first| labels.any(|p| s.between(first, p))));
    if meet.disproven() && !inexact.any() {
        let mut r = json!({"a": la, "b": lb, "overlapping": true, "distance": 0, "overlap": proof_json(&meet, &Names { all: &param_names(s), read: &[] }, None)});
        let found = if let ink::query::Verdict::Disproven { value, .. } = &meet.verdict { *value } else { 0.0 };
        let depth = -meet.deepest.map_or(found, |d| d.1);
        r["overlap"]["depth"] = n(depth);
        r["overlap"]["depth_is"] = json!("at least");
        if let Some((at, _)) = meet.deepest {
            r["overlap"]["depth_at"] = v3(at);
        }
        r["overlap_volume"] = json!({"estimate": ink::lang::interfere::shared_volume(s, fa, fb).map_or(J::Null, n)});
        if let Some(gap) = gap {
            r["clearance"] = keeps(s, fa, fb, gap, opts)?;
            if r["clearance"]["status"] == "holds" {
                if spring {
                    r["clearance"] = json!({"status": "unknown", "required": gap, "note": ink::lang::SPRING_WARNING});
                } else {
                    r["clearance"]["note"] = json!(within_accuracy(depth, r["clearance"]["accuracy"].as_f64().unwrap_or(depth)));
                }
            }
        }
        return Ok(r);
    }
    if spring {
        let Some(gap) = gap else { return Err(InkError::msg(ink::lang::SPRING_WARNING)) };
        let mut check = keeps(s, fa, fb, gap, opts)?;
        if check["status"] == "holds" {
            check = json!({"status": "unknown", "required": gap});
        }
        check["note"] = json!(ink::lang::SPRING_WARNING);
        return Ok(json!({"a": la, "b": lb, "overlapping": null, "distance": null, "clearance": check}));
    }
    let (ta, tb) = (Tape::new(&s.doc.g, fa), Tape::new(&s.doc.g, fb));
    let whole = ra.whole || rb.whole;
    let d = ink::claims::distance(s, fa, fb, opts)?;
    let mut distance = json!({"lower_proven": n(d.lower), "upper_witness": d.upper.map(|u| n(u.0))});
    if let Some(u) = d.undecided {
        distance["undecided_at"] = n(u);
    }
    let (p, q) = d.upper.map_or(([f64::NAN; 3], [f64::NAN; 3]), |x| (x.1, x.2));
    let fa_names = names_at(s, &ta, p);
    let fb_names = names_at(s, &tb, q);
    let boxes = d.boxes;
    let overlapping = if !inexact.any() && ((meet.exact() && all) || d.lower > 0.0) { json!(false) } else { J::Null };
    let mut r = json!({"a": la, "b": lb, "overlapping": overlapping, "distance": distance, "boxes": boxes,
              "witness": {"on_a": v3(p), "on_b": v3(q), "name_a": fa_names.last(), "name_b": fb_names.last()}});
    if !whole {
        r["unbounded"] = json!(true);
    }
    if let Some(gap) = gap {
        r["clearance"] = keeps(s, fa, fb, gap, opts)?;
    }
    inexact_fields(&mut r, &inexact, &param_names(s));
    Ok(r)
}

/// `--accuracy`, a depth above 0.
pub(crate) fn accuracy_asked(a: &Args) -> Result<Option<f64>, InkError> {
    match a.f64("accuracy")? {
        Some(x) if !(x > 0.0 && x.is_finite()) => Err(InkError::msg(format!("--accuracy expects a depth above 0, got '{}'", a.get("accuracy").unwrap_or_default()))),
        Some(x) if ink::graph::wild(x) => Err(InkError::msg(format!("--accuracy {x:e} is outside ink's range (0, or 1e-100 to 1e100 in size)"))),
        x => Ok(x),
    }
}

pub(crate) fn cmd_components(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let res = a.cell("res")?;
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    for it in s.items(a)? {
        let field = match whole_placed_field(s, &it) {
            Ok(field) => field,
            Err(e) if e.open == Some(ink::lang::Open::Stopped) => {
                warnings.push(format!("{}: the call's time limit passed before its enclosure was proven", it.label));
                out.push(json!({"target": it.label, "cavities": null, "proven": {"cavities": {"ended": ink::query::Ended::Stopped}}}));
                continue;
            }
            Err(e) => return Err(e),
        };
        let Some(m) = s.components(field, res).map_err(|e| InkError { message: format!("'{}': {}", it.label, e.message), ..e })? else {
            warnings.push(format!("{}: empty target", it.label));
            continue;
        };
        let an = &m.analysis;
        let shells: Vec<J> = an
            .shells
            .iter()
            .map(|sh| {
                json!({"kind": if sh.volume >= 0.0 {"solid"} else {"cavity"}, "volume": n(sh.volume.abs()),
                             "area": n(sh.area), "min": v3(sh.lo), "max": v3(sh.hi)})
            })
            .collect();
        let solids = an.shells.iter().filter(|s| s.volume >= 0.0).count();
        if let (true, Some(at)) = (m.unresolved.cells > 0, m.unresolved.at) {
            warnings.push(format!("{}: {}", it.label, left_out(&m.unresolved, m.res, at)));
        }
        let c = &m.voids;
        if let Some((what, decide)) = c.why_undecided() {
            let at = c.at.map_or(String::new(), |p| format!(" (one at [{:.3}, {:.3}, {:.3}])", p[0], p[1], p[2]));
            let most = c.at_most.map_or("unbounded".into(), |n| n.to_string());
            warnings.push(format!("{}: its cavities are proven between {} and {most}: {what}{at}. To decide it: {decide}", it.label, c.at_least));
        }
        out.push(json!({"target": it.label, "res": n(m.res), "solids": solids, "cavities": c.count(),
                        "proven": {"cavities": {"at_least": c.at_least, "at_most": c.at_most, "at": c.at.map(v3), "cells": c.cells, "finest": n(c.finest),
                                               "undecided": c.undecided.map(|(a, b)| json!([n(a), n(b)])), "ended": c.ended,
                                               "accuracy": n(c.accuracy), "set_aside": (c.thin > 0).then(|| json!({"cells": c.thin, "at": c.thin_at.map(v3)}))}},
                        "watertight": an.boundary_edges == 0 && an.nonmanifold_edges == 0, "shells": shells,
                        "unresolved": regions_json(&m.unresolved, None, m.res)}));
    }
    let mut r = json!({"targets": out});
    if !warnings.is_empty() {
        r["warnings"] = json!(warnings);
    }
    Ok(r)
}
