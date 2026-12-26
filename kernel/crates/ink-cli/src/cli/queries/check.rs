use super::target::{EMPTY_CAUSE, bound_all};
use crate::{Arc, Args, CliView, InkError, J, Session, Tape, Value, Xf, bounds, extend, inexact_fields, json, measured, n, param_names, sources_json, unchecked_fields};
use ink::graph::{Node, Var};
use ink::interval::I;
use ink::lang::Callable;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn mass_warnings(s: &Session, refused: &[(Vec<usize>, bool, InkError)]) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut affected = BTreeMap::new();
    for (owns, impossible, error) in refused {
        if !impossible {
            continue;
        }
        let missing =
            s.doc.solves.iter().find(|solve| solve.owns == *owns).and_then(|solve| s.doc.ext[solve.ext].form.provider(&s.doc)).and_then(|provider| provider.missing_mass(error));
        let site = format!("{}:{}", error.file, error.line);
        if let Some(m) = missing {
            for def in m.definitions {
                affected.entry((site.clone(), m.hint, def)).or_insert_with(BTreeSet::new).insert(m.actuator.clone());
            }
        } else {
            warnings.push(format!("{site}: {}", error.message));
        }
    }
    // Group definitions only when the same checks need them. A shared part can
    // appear in several otherwise independent trains.
    let mut groups = BTreeMap::new();
    for ((site, hint, def), motors) in affected {
        groups.entry((site, hint, motors)).or_insert_with(Vec::new).push(def);
    }
    for ((site, hint, motors), defs) in groups {
        let paths = motors.into_iter().collect::<Vec<_>>().join(", ");
        warnings.push(format!("{site}: these moving bodies have no mass: {} (effort checks: {paths}): {hint}", defs.join(", ")));
    }
    warnings
}

enum Carrier {
    Assembly,
    Joint(String),
    Unknown,
}

// Children are built before their users and frame-of can only name earlier siblings.
// Remember the carrier of each instance once, relative to its own assembly. Walking
// a re-export's resolved path then costs only its depth, even for repeated assemblies.
#[derive(Default)]
struct Carriers<'a>(HashMap<(&'a str, &'a str), (&'a str, Carrier)>);

impl<'a> Carriers<'a> {
    fn parent(&self, mut assembly: &'a str, on: &[ink::lang::Rest]) -> Carrier {
        let [rest] = on else { return if on.is_empty() { Carrier::Assembly } else { Carrier::Unknown } };
        if rest.up != 0 {
            return Carrier::Unknown;
        }
        let mut parent = Carrier::Assembly;
        let mut prefix = String::new();
        for name in rest.path.split('/') {
            let Some((child, carrier)) = self.0.get(&(assembly, name)) else { return Carrier::Unknown };
            match carrier {
                Carrier::Assembly => {}
                Carrier::Joint(path) => parent = Carrier::Joint(format!("{prefix}{path}")),
                Carrier::Unknown => return Carrier::Unknown,
            }
            prefix.push_str(name);
            prefix.push('/');
            assembly = child;
        }
        parent
    }

    fn record(&mut self, asm: &'a ink::lang::Assembly, i: &'a ink::lang::Instance, out: &mut J) {
        let parent = match self.parent(&asm.name, &i.on) {
            Carrier::Joint(_) if asm.mixed_placements.contains(&i.name) => Carrier::Unknown,
            parent => parent,
        };
        match &parent {
            Carrier::Assembly => {}
            Carrier::Joint(path) => out["parent_joint"] = json!(path),
            Carrier::Unknown => out["parent_joint"] = J::Null,
        }
        let own = if i.joint.is_some() { Carrier::Joint(i.name.clone()) } else { parent };
        self.0.insert((&asm.name, &i.name), (&i.child, own));
    }
}

/// An estimated feature whose field is nowhere negative draws nothing: it only
/// says where an unknown one may be, so nothing of it can be hidden.
fn only_room(s: &Session, shape: u32, tag: u32) -> bool {
    let g = &s.doc.g;
    let (lo, hi) = ink::lang::DEFAULT_DOMAIN;
    let ctx = ink::eval::Ctx { t_span: s.doc.t_span.or(s.ctx.t_span), ..s.ctx.clone() };
    g.tag_names[tag as usize].starts_with("estimated: feature ")
        && g.reachable(&[shape]).into_iter().all(|n| match g.nodes[n as usize] {
            Node::Tag(t, f) if t == tag => ink::eval::eval_interval_cases_none_inside(&Tape::new(g, f), &ctx, [0, 1, 2].map(|k| I::new(lo[k], hi[k]))),
            _ => true,
        })
}

fn survey_warnings(s: &Session, body: &str, shape: u32, mut named: Vec<u32>, survey: &ink::feature::Survey, moments: usize) -> Vec<String> {
    named.retain(|&t| !survey.formed.contains(&t) && !only_room(s, shape, t));
    let when = if moments > 1 { format!(" at the {moments} moments of its motion it was sought at") } else { String::new() };
    let mut out: Vec<String> = named
        .into_iter()
        .map(|t| {
            let name = &s.doc.g.tag_names[t as usize];
            if let Some(&(_, n, finer)) = survey.unseen.iter().find(|u| u.0 == t) {
                let cells = match n {
                    0 => " (on the field's path in no cell at those, but not proven off it at every moment)".to_string(),
                    _ => format!(": in the {n} cells it is on the field's path in, finer in {finer} of them"),
                };
                format!(
                    "body '{body}': '{name}' was not seen forming any of its surface{} where it was sought{cells}. It may form only an edge \
                     (where it ties with what covers it) or a blend's covered side, or a face the search missed. Undecided, not proven",
                    when
                )
            } else {
                format!(
                    "body '{body}': '{name}' is in its field but forms none of its surface. It is hidden inside another shape or cut away \
                     (fine for an envelope intersected on purpose)"
                )
            }
        })
        .collect();
    if let Some(l) = &survey.loose {
        out.push(format!(
            "body '{body}': interval bounds of its field are {:.0}x wider than its variation on {:.0}% of its surface (up to {:.0}x, near {:?}), \
             so proofs and meshing refine deeper than the geometry needs. Usual causes: smooth blends and other fields that aren't distances \
             (try (redistance f)), atan2 or mod wraps, and a subexpression used twice",
            l.p90,
            100.0 * l.share,
            l.max,
            l.at.map(|v| (v * 1e3).round() / 1e3)
        ));
    }
    if !survey.interior {
        out.push(format!(
            "body '{body}' has no interior: its field is nowhere negative just inside its surface (sampled at {} mm). \
                          It is empty or a sheet of no thickness. {EMPTY_CAUSE}",
            measured(survey.h)
        ));
    }
    out.extend(undefined_warnings(s, body, &survey.undefined, survey.points));
    out
}

fn over_motion(s: &mut Session, shape: u32, named: &[u32], survey: &mut ink::feature::Survey) -> usize {
    let Some(span) = s.doc.t_span.filter(|sp| sp.0 < sp.1) else { return 1 };
    let solved_on_t = s.doc.solves_read(&[shape]).iter().any(|&i| s.doc.solves[i].on_t);
    if !(solved_on_t || s.doc.g.depends_on(shape, |v| v == Var::T)) || named.iter().all(|t| survey.formed.contains(t)) {
        return 1;
    }
    let tape = Arc::new(Tape::new(&s.doc.g, shape));
    let over = match solved_on_t {
        true => None,
        false => {
            let c = ink::eval::Ctx { t_span: Some(span), ..s.ctx.clone() };
            s.at_point(c.clone(), |s| s.bounds(shape)).map(|(lo, hi, _)| (c, lo, hi))
        }
    };
    let at = |t: f64| {
        let c = s.doc.pose(&s.overrides, t).ok()?.reading(&mut s.doc, &[shape]).ok()?;
        let (lo, hi, _) = s.at_point(c.clone(), |s| s.bounds(shape))?;
        Some((c, lo, hi))
    };
    let first = (std::mem::take(&mut survey.formed), std::mem::take(&mut survey.unseen));
    let (formed, unseen, moments) = ink::feature::surface_names_over(&tape, 128.0, span, named, first, at, over.as_ref().map(|(c, lo, hi)| (c, *lo, *hi)));
    (survey.formed, survey.unseen) = (formed, unseen);
    moments
}

fn undefined_warnings(s: &Session, body: &str, cases: &[ink::feature::Case], points: usize) -> Vec<String> {
    let names = &s.doc.g.tag_names;
    cases
        .iter()
        .map(|u| {
            let place = u.name.map_or(String::new(), |t| format!(" in '{}'", names[t as usize]));
            format!(
                "body '{body}': {}{place} at {} of {} sample points (e.g. at {:?}). An undefined case gives 0, which in a shape means \"on the surface\" (`ink spec`). Guard it, e.g. divide by (max d 1e-9)",
                u.what,
                u.count,
                points,
                u.at.map(|v| (v * 1e3).round() / 1e3)
            )
        })
        .collect()
}

fn at_one_moment(s: &mut Session, a: &Args, load: bool) -> Vec<String> {
    let claims = s.doc.asserts.iter().any(|x| s.doc.span_of(x.scope).is_none());
    let pairs = !load && s.doc.spans_hull().is_none();
    let rated: Vec<_> = match s.doc.t_span.is_none() && a.get("t-span").is_none() {
        true => s.doc.requires.iter().filter(|r| s.doc.is_own_file(&r.file)).filter_map(|r| Some((r.name.clone(), r.within.clone()?))).collect(),
        false => Vec::new(),
    };
    if a.get("t").is_some() || !(claims || pairs || !rated.is_empty()) || !ink::claims::model_reads_t(s) {
        return Vec::new();
    }
    let Ok(scope) = ink::lang::command::claim_scope(s, a) else { return Vec::new() };
    if s.set_claim_scope(&scope).is_err() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if claims {
        out.extend(ink::claims::claims_at_one_moment(s).unwrap_or_default());
    }
    let mut moving = HashMap::new();
    for (name, path) in rated {
        let top = path.split('/').next().unwrap();
        if *moving.entry(top.to_owned()).or_insert_with(|| ink::claims::assembly_reads_t(s, top)) {
            out.push(format!("requirement {name}"));
        }
    }
    if pairs {
        out.extend(ink::lang::interfere::at_one_moment(s));
    }
    out
}

fn few(names: &[String]) -> String {
    const SHOWN: usize = 3;
    match names.len() > SHOWN + 1 {
        true => format!("{} and {} more", names[..SHOWN].join(", "), names.len() - SHOWN),
        false => names.join(", "),
    }
}

fn plain_corners(g: &ink::graph::Graph, f: u32) -> Vec<(&'static str, u32, u32)> {
    use ink::graph::{BinOp, Node};
    let named = |n: u32, want: &str| matches!(g.nodes[n as usize], Node::Tag(t, _) if g.tag_names[t as usize] == want);
    let mut out = Vec::new();
    for n in g.reachable(&[f]) {
        let Node::Select(c, x, y) = g.nodes[n as usize] else { continue };
        let Node::Bin(BinOp::Min, a, b) = g.nodes[y as usize] else { continue };
        if matches!(g.nodes[c as usize], Node::Bin(BinOp::Max, ..)) {
            continue;
        }
        let kind = match g.nodes[x as usize] {
            _ if named(x, "fillet") => "fillet",
            Node::Bin(BinOp::Min, cut, sharp) if sharp == y && named(cut, "chamfer") => "chamfer",
            _ => continue,
        };
        if !out.contains(&(kind, a, b)) {
            out.push((kind, a, b));
        }
    }
    out
}

pub(crate) fn cmd_check(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let load = a.flag("load")?;
    let all = a.flag("imports")?;
    use ink::lang::brake;
    let profile = a.get("brake-profile").unwrap_or("auto");
    let rules = brake::Rules::named(profile, a.f64("die-opening")?).map_err(InkError::msg)?;
    let requested = a.get("brake-profile").is_some() || rules.opening_mm.is_some();
    if let Some(margin) = a.f64("cable-clearance")? {
        if requested || load || all || a.get("name").is_some() || a.get("polygon-level").is_some() {
            return Err(InkError::msg("--cable-clearance is a check of its own: give it with --target, --t and --param alone"));
        }
        let items = s.items(a)?;
        let report = ink::claims::cable_clearance(s, &items, margin)?;
        return Ok(json!({"cable_clearance":report}));
    }
    if a.get("target").is_some() {
        return Err(InkError::msg("--target goes with --stage or --cable-clearance: any other check reads the whole file"));
    }
    if requested && (load || a.get("name").is_some()) {
        return Err(InkError::msg("press-brake options check bodies, omit --load and --name"));
    }
    let level = a.f64("polygon-level")?;
    if level.is_some() && !a.opts.contains_key("name") {
        return Err(InkError::msg("--polygon-level needs --name with a list of polygon vertices"));
    }
    if let Some(names) = a.opts.get("name") {
        let mut values = Vec::new();
        let d = &s.doc;
        let defs = d.defs.iter().enumerate().filter(|(i, (k, _))| !k.contains(':') && d.std_def_index(k) != Some(*i)).map(|(_, (k, _))| k.as_str());
        let mut meant: Vec<String> = Vec::new();
        for name in names {
            let like: Vec<String> = defs.clone().filter(|k| name.contains('*') && ink::lang::matches(name, k)).map(String::from).collect();
            meant.extend(if like.is_empty() { vec![name.clone()] } else { like });
        }
        for name in &meant {
            let Some(v) = s.doc.def(name).cloned() else {
                let d = &s.doc;
                let defs = d.defs.iter().enumerate().filter(|(i, (k, _))| !k.contains(':') && d.std_def_index(k) != Some(*i)).map(|(_, (k, _))| k.as_str());
                let hint = match d.param_index(name) {
                    Some(_) => format!("'{name}' is a param, not a def: ink check without --name lists each param's value"),
                    None => ink::lang::nearest(name, "its defs and params", defs.chain(d.params.iter().map(|p| p.name.as_str()))),
                };
                let what = if name.contains('*') { "no def's name matches" } else { "no def named" };
                return Err(InkError { hint: Some(hint), ..InkError::msg(format!("{what} '{name}'")) });
            };
            let mut roots = Vec::new();
            v.fields_into(&mut roots, false);
            let mut out = json!({"name": name, "value": s.describe(&v)});
            if let Some(level) = level {
                if roots.iter().any(|&f| s.doc.g.depends_on_spatial_or_t(f)) {
                    return Err(InkError::msg("a polygon's points must be known at load time"));
                }
                let vertices: Vec<[f64; 3]> =
                    serde_json::from_value(out["value"].clone()).map_err(|_| InkError::msg(format!("'{name}' must list polygon vertices as (vec x y bulge)")))?;
                let (bounds, region) = ink::lang::arc_polygon_level(&vertices, level).map_err(InkError::msg)?;
                out["polygon_level"] = json!({"level": level, "bounds": bounds, "region": region});
            }
            inexact_fields(&mut out, &s.inexact(&roots, &s.certified()), &param_names(s));
            values.push(out);
        }
        return Ok(match values.len() {
            1 if !names.iter().any(|n| n.contains('*')) => values.remove(0),
            _ => json!({"values": values}),
        });
    }
    // What reads each param at load, before the checks below read more of them.
    let drawings = s.doc.drawing_reads();
    let live = s.doc.live_drawn(&drawings);
    // (A wire that was refused has no shape to ask of: that it does not lie is said, and why.)
    let refused = s.doc.bodies_not_laid();
    let asked = s.doc.bodies.iter().filter(|b| !load && !refused.contains_key(&b.name));
    let shapes: Vec<(String, u32)> = asked.map(|b| (b.name.clone(), b.shape)).collect();
    drop(refused);
    let mut warnings = s.doc.load_warnings.clone();
    if let Some(springs) = s.doc.spring_motion() {
        warnings.push(springs.warning());
    }
    s.bounds_all(&shapes.iter().map(|b| b.1).collect::<Vec<_>>());
    let mut looks = Vec::new();
    for (name, shape) in shapes.iter().cloned() {
        let reach = s.reach(shape);
        if reach.stopped {
            continue;
        }
        let Ok(b) = s.bounds_checked(shape) else { continue };
        let whole = reach.whole;
        let named = if whole && b.is_some() { s.doc.named_parts(&name, shape) } else { Vec::new() };
        looks.push((name, whole, b, named, shape));
    }
    let g = &s.doc.g;
    let looks: Vec<_> = looks.into_par_iter().map(|(name, whole, b, named, shape)| (name, whole, b, Arc::new(Tape::new(g, shape)), named, shape)).collect();
    let corners: Vec<_> = shapes.iter().map(|(_, shape)| plain_corners(&s.doc.g, *shape)).collect();
    let mut operands: Vec<_> = corners.iter().flatten().flat_map(|&(_, a, b)| [a, b]).collect();
    s.reach_all(&operands);
    operands.retain(|&f| s.whole(f));
    s.bounds_all(&operands);
    let before = s.ctx.clone();
    let ctx = &before;
    let asks: Vec<_> = looks.iter().filter_map(|(_, whole, b, tape, named, _)| b.filter(|_| *whole).map(|(lo, hi, _)| (tape, lo, hi, !named.is_empty()))).collect();
    let g = &s.doc.g;
    let zero_operand: Vec<_> = shapes
        .iter()
        .filter(|(_, shape)| {
            g.reachable(&[*shape]).into_iter().any(|n| {
                matches!(g.nodes[n as usize], ink::graph::Node::Bin(ink::graph::BinOp::Min | ink::graph::BinOp::Max, a, b)
                    if g.constant_value(a) == Some(0.0) || g.constant_value(b) == Some(0.0))
            })
        })
        .collect();
    let zero_tapes: Vec<_> = zero_operand.iter().map(|(_, shape)| Arc::new(Tape::new(g, *shape))).collect();
    let (lo, hi) = ink::lang::DEFAULT_DOMAIN;
    let inspect = || {
        rayon::join(
            || {
                rayon::join(
                    || ink::feature::surveys(&asks, ctx, 128.0),
                    || looks.par_iter().map(|(_, whole, b, tape, _, _)| b.filter(|_| !whole).map(|(lo, hi, _)| ink::feature::undefined(tape, ctx, &[], lo, hi))).collect(),
                )
            },
            || ink::feature::zero_volumes(&zero_tapes, ctx, lo, hi, 2_000_000),
        )
    };
    // With no motion span, every survey reads only the original fields and
    // parameter snapshot. The mass providers can solve while the surveys run;
    // the warning passes below still use `before`, then restore the post-mass context.
    let (reports, early) = if !load && s.doc.t_span.is_none() && s.doc.solves.iter().any(|p| p.on_demand) {
        let mut reports = None;
        let masses = rayon::in_place_scope(|scope| {
            scope.spawn(|_| reports = Some(inspect()));
            s.mass_checks()
        });
        (reports.expect("survey completed"), Some(masses))
    } else {
        (inspect(), None)
    };
    let after = early.is_some().then(|| std::mem::replace(&mut s.ctx, before));
    let ((surveys, unbounded), zero): ((Vec<_>, Vec<_>), _) = reports;
    let mut surveys = surveys.into_iter();
    let found: Vec<_> = looks.iter().zip(unbounded).map(|((_, whole, b, ..), u)| b.map(|_| if *whole { Ok(surveys.next().unwrap()) } else { Err(u.unwrap()) })).collect();
    for ((name, _), p) in zero_operand.iter().zip(zero) {
        if let Some(p) = p {
            warnings.push(format!(
                "body '{name}': its field is 0 throughout a volume about ({:.6}, {:.6}, {:.6}), which reads as outside it (a shape is the interior of the \
                 closure of where its field is below 0). A cut that is 0 where it is empty, as (subtract a (min 0 g)) where g > 0, removes what it covers: \
                 write the cut positive there",
                p[0], p[1], p[2]
            ));
        }
    }
    for ((name, _), corners) in shapes.iter().zip(corners) {
        for (kind, a, b) in corners {
            let (Some((alo, ahi, ca)), Some((blo, bhi, cb))) = (s.whole(a).then(|| s.bounds(a)).flatten(), s.whole(b).then(|| s.bounds(b)).flatten()) else {
                continue;
            };
            let near = ca.max(cb);
            let shared = (0..3).flat_map(|k| [(k, ahi[k], bhi[k]), (k, alo[k], blo[k])]).find(|&(_, p, q)| (p - q).abs() <= near);
            if let Some((k, p, q)) = shared {
                let (axis, at) = (["x", "y", "z"][k], 0.5 * (p + q));
                let side = if (p - alo[k]).abs() < (p - ahi[k]).abs() { "-" } else { "+" };
                warnings.push(format!(
                    "body '{name}': a {kind}-union joins two shapes whose proven bounds both end near {axis} = {at:.3} (within {near:.3} mm, facing {side}{axis}): where \
                     they end in caps in one plane there, just beyond them each reads distance to its cap's edge, and the {kind} can add material past the caps, up \
                     to its radius. Give the caps' plane as its last argument, below 0 on the material's side (for caps at {axis} = H facing {side}{axis}: \
                     ({kind}-union a b r ... {})), or {kind} the 2D section and extrude it",
                    if side == "+" { format!("(- {axis} H)") } else { format!("(- H {axis})") }
                ));
            }
        }
    }
    let mut surveyed = Vec::new();
    for ((name, whole, _, _, named, shape), found) in looks.into_iter().zip(found) {
        if !whole {
            warnings.push(format!(
                "body '{name}' is not proven bounded. Either it is unbounded, or interval arithmetic cannot bound it \
                 (products or selects of signs, far-reaching extrusions). ink examines it only in the 1 m cube at the origin, \
                 so results needing all of it are unknown. Intersect it with a shape containing it, e.g. (max f (box ...))"
            ));
        }
        match found {
            None if whole => warnings.push(format!("body '{name}' is empty: its field is never negative. {EMPTY_CAUSE}")),
            Some(Ok(mut survey)) => {
                let moments = over_motion(s, shape, &named, &mut survey);
                warnings.extend(survey_warnings(s, &name, shape, named, &survey, moments));
                surveyed.push((shape, survey.sketch));
            }
            Some(Err((cases, points))) => warnings.extend(undefined_warnings(s, &name, &cases, points)),
            None => {}
        }
    }
    if let Some(after) = after {
        s.ctx = after;
    }
    let refused_masses = if load { Vec::new() } else { early.unwrap_or_else(|| s.mass_checks()) };
    warnings.extend(mass_warnings(s, &refused_masses));
    let refused = warnings.len();
    for (k, p) in s.doc.params.iter().enumerate().filter(|&(k, _)| s.doc.has_range(k)) {
        if let Some(e) = s.cannot_range(k) {
            warnings.push(format!("param '{}': {}{}", p.name, e.message, e.hint.map(|h| format!(" ({h})")).unwrap_or_default()));
        }
    }
    let mut over_bands = ink::eval::ParamSpans::NONE;
    if !load && warnings.len() == refused && (0..s.doc.params.len()).any(|k| s.doc.has_range(k)) {
        match s.declared_spans().and_then(|spans| s.scope_spans(&spans)) {
            Ok(ps) => over_bands = ps,
            Err(e) => warnings.push(format!("tolerances: {}{}", e.message, e.hint.map(|h| format!(" ({h})")).unwrap_or_default())),
        }
    }
    let costs: Vec<Option<ink::cost::Cost>> = match load {
        true => vec![None; s.doc.asserts.len()],
        false => {
            let res = a.cell("res")?;
            let mut sk = ink::cost::Sketches::default();
            for (shape, sketch) in surveyed {
                sk.seed(shape, sketch);
            }
            let asks = s.doc.asked_of_file();
            let listed: Vec<bool> = s.doc.asserts.iter().map(|x| all || asks(x)).collect();
            listed.into_iter().enumerate().map(|(k, l)| if l { ink::cost::of_assert(s, &sk, k, res) } else { None }).collect()
        }
    };
    let samples: Vec<std::sync::Arc<ink::grid::Source>> = s.doc.g.grids.iter().filter_map(|g| g.source().cloned()).collect();
    let unlaid = if load { s.doc.default_items().map(|items| s.doc.wires_not_laid_in_file(&items)).unwrap_or_default() } else { Vec::new() };
    let d = &s.doc;
    let mut imports: Vec<(&str, serde_json::Map<String, J>)> = d.imported_files().into_iter().map(|f| (f, serde_json::Map::new())).collect();
    let mut own = |file: Option<&str>, kind: &str, item: Option<(&str, &[(String, Xf)])>| -> bool {
        let Some((_, m)) = file.and_then(|f| imports.iter_mut().find(|(i, _)| *i == f)) else { return true };
        match item {
            Some((name, frames)) => {
                m.entry(kind).or_insert(json!({}))[name] = json!(frames.iter().map(|f| &f.0).collect::<Vec<_>>());
            }
            None => {
                let c = m.entry(kind).or_insert(json!(0));
                *c = json!(c.as_u64().unwrap_or(0) + 1);
            }
        }
        all
    };
    // Both params and numeric defs report canonical values, whatever unit the model wrote.
    let report_unit = |j: &mut J, unit: Option<&ink::units::Unit>| {
        if let Some(u) = unit.filter(|u| u.quantity != ink::units::Quantity::Other) {
            j["unit"] = json!(u.quantity.unit());
        }
    };
    let failed = s.unsolved_params();
    let mut sources = Sources::default();
    let params: Vec<J> = d
        .params
        .iter()
        .zip(&s.ctx.params)
        .enumerate()
        .filter(|(k, (p, _))| !d.allowances.iter().any(|a| a.0 == *k) && own(d.written_in(&p.name), "params", None))
        .map(|(k, (p, v))| {
            let mut j = match d.unmeasured_param(k) {
                _ if failed.contains(&k) => json!({"name": p.name, "default": n(p.default), "value": null}),
                true if d.published.iter().any(|(j, _)| *j == k) => {
                    json!({"name": p.name, "default": null, "value": null, "derived": "measured where a mass is read (ink mass, a claim over (attr density))"})
                }
                true => {
                    json!({"name": p.name, "default": null, "value": null, "derived": format!("provided where it is read: {}", d.providers().owner(k).map_or("", |p| p.name()))})
                }
                false => json!({"name": p.name, "default": n(p.default), "value": n(*v)}),
            };
            report_unit(&mut j, d.param_unit_at(k));
            if let Some((lo, hi)) = p.tol {
                j["tol"] = bounds(lo, hi);
                j["band"] = p.band(*v).map_or(J::Null, |(a, b)| bounds(a, b));
            }
            if let Some((_, (lo, hi))) = d.ranged.iter().find(|r| r.0 == k) {
                j["ranged"] = bounds(*lo, *hi);
            }
            if let Some((written, at)) = d.set_at.get(&k) {
                (j["written"], j["set_at"]) = (n(*written), json!(at));
            }
            if let Some((_, c)) = d.cases.iter().find(|c| c.0 == p.name) {
                j["cases"] = json!(c.iter().map(|g| n(g.value)).collect::<Vec<_>>());
            }
            if let Some(&(lo, hi)) = d.param_limits.get(&k) {
                j["limits"] = bounds(lo, hi);
            }
            if let Some((class, why)) = live.get(k) {
                j["live"] = json!(class.name());
                if let Some(why) = why {
                    j["live_why"] = json!(why);
                }
                // Moved live by some drawing: the bodies and assemblies whose drawing it moves. A viewer
                // showing another moves nothing with it.
                if matches!(class, ink::lang::Live::Sweep | ink::lang::Live::Pose) {
                    let draws = |name: &str| drawings.get(name).is_some_and(|(drawn, drives)| drawn.contains(&k) || drives.contains(&k));
                    j["targets"] = json!(d.bodies.iter().map(|b| &b.name).chain(d.assemblies.iter().map(|a| &a.name)).filter(|n| draws(n)).collect::<Vec<_>>());
                }
            }
            if let Some(at) = d.param_source.get(&k) {
                j["source"] = sources.json(at);
            }
            j
        })
        .collect();
    let params: Vec<J> = params
        .into_iter()
        .chain(d.texts.iter().filter(|p| own(d.written_in(&p.name), "params", None)).map(|p| {
            let mut j = json!({"name": p.name, "default": p.default, "value": p.value, "live": ink::lang::Live::Rebuild.name(), "live_why": "a text param"});
            if let Some(c) = &p.chars {
                j["chars"] = json!(c);
            }
            if let Some((lo, hi)) = p.len {
                j["len"] = json!([lo, hi]);
            }
            if let Some(at) = &p.set_at {
                j["set_at"] = json!(at);
            }
            if let Some((_, c)) = d.cases.iter().find(|c| c.0 == p.name) {
                j["cases"] = json!(c.iter().map(|g| g.text.as_deref().unwrap_or_default()).collect::<Vec<_>>());
            }
            j
        }))
        .collect();
    let signature = |ps: &[String], rest: bool| ps.join(" ") + if rest { " ..." } else { "" };
    let called = |v: &Value| match v {
        Value::Fn(Callable::User(_, f)) => Some(signature(&f.params, f.rest)),
        Value::Fn(Callable::Closure(c)) => Some(signature(&c.params, c.rest)),
        Value::Fn(Callable::Builtin(_)) => Some("...".into()),
        _ => None,
    };
    let mut fns: Vec<(&String, String)> = Vec::new();
    let mut defs: Vec<J> = Vec::new();
    for (i, (k, v)) in d.defs.iter().enumerate() {
        if d.std_def_index(k) == Some(i) || d.texts.iter().any(|p| p.name == *k) {
            continue;
        }
        match called(v) {
            Some(p) if own(d.written_in(k), "fns", None) => fns.push((k, p)),
            None if own(d.written_in(k), "defs", None) => {
                let mut j = json!({"name": k, "value": brief(s.describe(v))});
                if let Value::Field(_, Some(said)) = v
                    && j["value"].is_number()
                {
                    report_unit(&mut j, Some(said.unit));
                }
                defs.push(j);
            }
            _ => {}
        }
    }
    fns.extend(d.fns.iter().filter(|(_, f)| f.scope != ink::lang::Scope::STD && own(Some(&f.file), "fns", None)).map(|(k, f)| (k, signature(&f.params, f.rest))));
    fns.sort();
    // The file may give a std name its own meaning, and reads its own from there: listed, since one written by accident
    // answers quietly. Its own alone, whatever --imports lists beside them.
    let in_file = |k: &str| d.written_in(k).is_none_or(|f| !d.imported_files().contains(&f));
    let defined = d.defs.iter().enumerate().filter(|(i, (k, _))| d.std_def_index(k) != Some(*i)).map(|(_, (k, _))| k);
    let named = defined.chain(d.fns.iter().filter(|(_, f)| f.scope != ink::lang::Scope::STD).map(|(k, _)| k));
    let mut replaces_std: Vec<&String> = named.filter(|k| d.std_binds(k) && in_file(k)).collect();
    replaces_std.sort();
    replaces_std.dedup();
    let fns: Vec<J> = fns.into_iter().map(|(k, p)| json!(format!("({k} {p})").replace(" )", ")"))).collect();
    let frames = |fs: &[(String, Xf)]| -> J { J::Array(fs.iter().map(|(n, xf)| json!({"name": n, "frame": s.frame_json(xf)})).collect()) };
    let bodies: Vec<J> = d
        .bodies
        .iter()
        .filter(|b| own(Some(&b.file), "bodies", Some((&b.name, &b.frames))))
        .map(|b| {
            let attrs: serde_json::Map<String, J> = d.body_attrs(b).iter().map(|(k, v)| (k.clone(), brief(s.describe(v)))).collect();
            let mut j = json!({"name": b.name, "attrs": attrs});
            let read = d.inexact_inputs(&[b.shape], &[]).samples;
            if !read.is_empty() {
                j["samples"] = json!(read.iter().map(|r| &r.what).collect::<Vec<_>>());
            }
            if !b.params.is_empty() {
                j["params"] = J::Array(b.params.iter().map(|(p, v)| json!({"name": p, "value": v})).collect());
            }
            if let Some(of) = &b.of {
                j["of"] = json!(of);
            }
            if !b.frames.is_empty() {
                j["frames"] = frames(&b.frames);
            }
            j
        })
        .collect();
    let mut carriers = Carriers::default();
    let assemblies: Vec<J> = d
        .assemblies
        .iter()
        .filter(|asm| own(Some(&asm.file), "assemblies", Some((&asm.name, &asm.frames))))
        .map(|asm| {
            let insts: Vec<J> = asm
                .instances
                .iter()
                .map(|i| {
                    let r: Vec<J> = i.at.r.iter().map(|row| json!(row.map(|e| n(d.scalar(e, &s.ctx))))).collect();
                    let kind = if d.body(&i.child).is_some() { "body" } else { "assembly" };
                    let mut j = json!({"name": i.name, "child": i.child, "kind": kind,
                           "rotation": r, "translation": json!(i.at.t.map(|e| n(d.scalar(e, &s.ctx))))});
                    let read: Vec<u32> =
                        i.at.r
                            .iter()
                            .flatten()
                            .chain(&i.at.t)
                            .copied()
                            .chain(i.joint.iter().flat_map(|j| std::iter::once(j.drive).chain(j.limits.iter().chain(&j.speed_limits).flat_map(|&(lo, hi)| [lo, hi]))))
                            .collect();
                    if let Some(e) = d.why_none(&read, &s.ctx) {
                        j["not_available"] = json!(e.message);
                    }
                    if load && all {
                        carriers.record(asm, i, &mut j);
                    }
                    if let Some(jt) = &i.joint {
                        let mut params: Vec<&str> = d.params_read(&[jt.drive]).into_iter().map(|k| d.params[k].name.as_str()).collect();
                        params.sort_unstable();
                        params.dedup();
                        let mut joint = json!({"kind": (if jt.turn { "turn" } else { "slide" }), "axis": (["x", "y", "z"][jt.axis]),
                            "anchor": s.frame_json(&jt.anchor), "drive": jt.text, "value": n(d.scalar(jt.drive, &s.ctx)),
                            "params": params, "reads_t": d.g.depends_on(jt.drive, |v| matches!(v, ink::graph::Var::T))});
                        if let Some((lo, hi)) = jt.limits {
                            joint["limits"] = bounds(d.scalar(lo, &s.ctx), d.scalar(hi, &s.ctx));
                            joint["claim"] = json!(format!("limits:{}/{}", asm.name, i.name));
                        }
                        if let Some((lo, hi)) = jt.speed_limits {
                            joint["speed_limits"] = bounds(d.scalar(lo, &s.ctx), d.scalar(hi, &s.ctx));
                            joint["speed_claim"] = json!(format!("speed-limits:{}/{}", asm.name, i.name));
                        }
                        if !jt.clauses.is_empty() {
                            joint["clauses"] = jt.clauses.iter().map(|c| json!({"head": c.head, "package": c.package})).collect();
                        }
                        j["joint"] = joint;
                    }
                    j
                })
                .collect();
            let mut j = json!({"name": asm.name, "instances": insts});
            if asm.unlaid {
                j["wires_not_laid"] = json!("the design places it nowhere: ask for it by name, as in ink inspect FILE --targets NAME, and they are laid");
            }
            if !asm.params.is_empty() {
                j["params"] = J::Array(asm.params.iter().map(|(p, v)| json!({"name": p, "value": v})).collect());
            }
            if let Some(of) = &asm.of {
                j["of"] = json!(of);
            }
            let (related, contacts): (Vec<_>, Vec<_>) = asm.relations.iter().partition(|r| r.kind.is_some());
            if !contacts.is_empty() {
                j["contacts"] = J::Array(contacts.iter().map(|c| json!([c.a, c.b])).collect());
            }
            if !related.is_empty() {
                j["relations"] = J::Array(
                    related
                        .iter()
                        .map(|r| {
                            let mut k = s.kind_json(r.kind.as_ref().unwrap());
                            k["pair"] = json!([r.a, r.b]);
                            k
                        })
                        .collect(),
                );
            }
            if !asm.frames.is_empty() {
                j["frames"] = frames(&asm.frames);
            }
            if load && all && !asm.wirings.is_empty() {
                let rides = asm.wirings.iter().flat_map(|w| w.rides().into_iter().map(|(body, on)| (format!("{}/{body}", w.name), json!(on))));
                j["rides"] = J::Object(rides.collect());
            }
            if let Some(m) = &asm.mass {
                let mut o = json!({"published": n(d.scalar(m.mass, &s.ctx))});
                match m.density {
                    None => (o["met"], o["why"]) = (J::Null, json!(ink::lang::materials::UNUSED_MASS)),
                    Some(_) if load => (o["met"], o["why"]) = (J::Null, json!("checked by ink check, not with --load")),
                    Some(f) => {
                        let k = d.params_read(&[f])[0];
                        match refused_masses.iter().find(|(owns, _, _)| owns.contains(&k)) {
                            Some((_, impossible, e)) => (o["met"], o["why"]) = (if *impossible { json!(false) } else { J::Null }, json!(e.message)),
                            None => {
                                (o["met"], o["density"]) = (json!(true), json!(d.params[k].name));
                                let unsettled = if d.unmeasured(&[f]).is_empty() { d.inexact_inputs(&[f], &[]).unsettled } else { Default::default() };
                                if !unsettled.is_empty() {
                                    o["unsettled"] = J::Object(unsettled.into_iter().map(|(k, why)| (d.params[k as usize].name.clone(), json!(why))).collect());
                                }
                            }
                        }
                    }
                }
                j["mass"] = o;
            }
            j
        })
        .collect();
    let rated = d
        .requires
        .iter()
        .filter_map(|r| Some((r, r.within.as_ref().map(|w| format!("(within-ratings {w})")).or(r.wired.as_ref().map(|w| w.to_string()))?)))
        .filter(|(r, _)| d.is_own_file(&r.file) || own(Some(&r.file), "requirements", None))
        .map(|(r, claim)| json!({"name": r.name, "claim": claim, "source": format!("{}:{}", r.file, r.line), "own": d.is_own_file(&r.file)}))
        .collect::<Vec<J>>();
    let asks = d.asked_of_file();
    let asserts = d.asserts.iter().zip(&costs).filter(|(x, _)| asks(x) || own(Some(&x.file), "requirements", None)).map(|(x, c)| {
        use ink::lang::Claim;
        let mut j = json!({"name": x.name, "claim": x.text, "source": format!("{}:{}", x.file, x.line), "own": asks(x)});
        // Viewers can ask for scalar and pair checks without parsing the displayed expression.
        match &x.claim {
            Claim::Value(..) => j["kind"] = json!("value"),
            Claim::Disjoint(..) | Claim::Touches(..) | Claim::Overlaps(..) | Claim::Clearance(..) => j["kind"] = json!("pair"),
            _ => {}
        }
        if let Some(c) = c {
            j["cost_estimate"] = c.json();
        }
        j
    });
    let asserts: Vec<J> = rated.into_iter().chain(asserts).collect();
    let imports: Vec<J> = imports
        .into_iter()
        .map(|(f, m)| {
            let mut j = serde_json::Map::from_iter([("file".to_string(), json!(f))]);
            j.extend(m);
            J::Object(j)
        })
        .collect();
    let ranges = (0..s.doc.params.len()).any(|k| s.doc.has_range(k));
    let scope = if ranges { ink::eval::Ctx { p_spans: over_bands, ..s.ctx.clone() } } else { s.ctx.clone() };
    warnings.extend(s.doc.check_failures(&scope, s.accuracy(), &s.unsolved.iter().map(|u| u.0).collect::<Vec<_>>()));
    for (_, e) in &s.unsolved {
        warnings.push(format!("{} (at {}:{}), so claims using it are refused at this moment. Check them at another with --t", e.message, e.file, e.line));
    }
    let default_target = d.default_target_name().map_or_else(|| json!("all bodies"), |name| json!(name));
    let mut out = json!({
        "file": s.file(),
        "sources": format!("{:032x}", d.sources()),
        "params": params, "defs": defs, "fns": fns,
        "bodies": bodies, "assemblies": assemblies, "requirements": asserts, "imports": imports,
        "t_span": d.t_span.map(|(a, b)| bounds(a, b)),
        "default_target": default_target,
        "samples": sources_json(&samples),
        "warnings": warnings,
    });
    if load {
        // (It loads all the same, and that alone reads as if they all lay.)
        super::super::claims::told_unlaid(&mut out, &unlaid);
        let wires = d.deferred_wires();
        if !wires.is_empty() {
            let who = if wires.len() == 1 { "1 moving wire was".into() } else { format!("{} moving wires were", wires.len()) };
            let note = format!("{who} laid at the load pose only. Use `ink require` to check length and bend over the motion.");
            out["wire_motion"] = json!({"note": note, "wires": wires});
        }
    }
    if !replaces_std.is_empty() {
        out["replaces_std"] = json!(replaces_std);
    }
    let mut spans = std::collections::BTreeMap::<_, Vec<_>>::new();
    for (file, ns, span) in d.import_spans() {
        spans.entry(file).or_default().push((ns, span));
    }
    if !spans.is_empty() {
        out["import_t_spans"] = J::Object(
            spans
                .into_iter()
                .map(|(file, imports)| {
                    let value = match imports.as_slice() {
                        [(_, (a, b))] => bounds(*a, *b),
                        _ => J::Object(imports.into_iter().map(|(ns, (a, b))| (ns.unwrap_or("").to_owned(), bounds(a, b))).collect()),
                    };
                    (file.to_owned(), value)
                })
                .collect(),
        );
    }
    if !d.cases.is_empty() {
        out["has_cases"] = json!(true);
    }
    unchecked_fields(&mut out, s.doc.unchecked_claims()?.iter().map(|c| (c.name.as_str(), c.reason)));
    match ink_ratings::stated_and_taken(s) {
        Ok((design, taken)) if !(design.facts.is_empty() && taken.is_empty()) => {
            let unread = ink_ratings::unread(&design, &taken);
            let facts: Vec<J> = (design.facts.iter())
                .map(
                    |f| json!({"what": f.about.what, "on": f.about.on, "value": f.value, "unit": f.unit, "from": f.from, "read": !unread.iter().any(|(u, _)| std::ptr::eq(*u, f))}),
                )
                .collect();
            let mut takes = serde_json::Map::new();
            for t in &taken {
                let names = takes.entry(t.on.clone()).or_insert(json!([])).as_array_mut().unwrap();
                if !names.contains(&json!(t.what)) {
                    names.push(json!(t.what));
                }
            }
            let said: Vec<J> = unread.iter().map(|(fact, names)| json!(ink_ratings::unread_said(fact, names))).collect();
            out["warnings"].as_array_mut().unwrap().extend(said);
            (out["facts"], out["takes"]) = (json!(facts), J::Object(takes));
        }
        Ok(_) => {}
        Err(why) => out["warnings"].as_array_mut().unwrap().push(json!(format!("its parts' ratings are not read: {why}"))),
    }
    let reg = s.doc.registry;
    for p in reg.packages {
        extend(&mut out, J::Object(p.check(s)));
    }
    let unspanned = at_one_moment(s, a, load);
    if !unspanned.is_empty()
        && let Some(w) = out["warnings"].as_array_mut()
    {
        w.push(json!(format!("the file reads t but states no t-span, so require and interfere check only t = 0 ({}). Add (t-span a b)", few(&unspanned))));
    }
    if !load {
        let plans = brake::plans(&s.doc, &s.ctx, &rules, all);
        if !plans.is_empty() || requested {
            for (part, report) in &plans {
                if requested && let Some(issue) = report.issues.first() {
                    out["warnings"].as_array_mut().unwrap().push(json!(format!("{part} press brake ({profile}): {issue}")));
                }
            }
            out["press_brake"] = json!({
                "profile": profile,
                "tooling": brake::TOOLING,
                "scope": "Nominal forming sweep. Segmented punch spans the marked line. Flanges numbered from 1 in strip or polygon face order. Step L/R is relief looking from bend start to end. Excludes springback, handling, backgauge and extraction.",
                "parts": plans,
            });
        }
    }
    if !load && let Some(dp) = disconnected_parts(s) {
        out["disconnected_parts"] = dp;
    }
    Ok(out)
}

fn disconnected_parts(s: &mut Session) -> Option<J> {
    let target: String = if s.doc.assembly("root").is_some() {
        "root".into()
    } else {
        let tops = s.doc.top_assemblies();
        if tops.len() == 1 { tops[0].to_string() } else { return None }
    };
    let items = s.doc.items(&target).ok()?;
    if items.len() < 2 {
        return None;
    }
    let rels: Vec<ink::lang::loose::Tied> = s.doc.relations_under(&target).iter().map(Into::into).collect();
    bound_all(s, &items);
    let groups = ink::lang::loose::box_disconnected(s, &items, &rels, ink::lang::loose::GAP);
    if groups.is_empty() {
        return None;
    }
    let count: usize = groups.iter().map(Vec::len).sum();
    let s_pl = if count == 1 { "" } else { "s" };
    let is_are = if count == 1 { "is" } else { "are" };
    Some(json!({
        "groups": groups,
        "note": format!(
            "{count} part{s_pl} {is_are} >{} mm away from the rest of the assembly by bounding box (possible floating/unattached part{s_pl}). \
             {}",
            ink::lang::loose::GAP,
            attachment(crate::plugin::runs("verify"))
        ),
    }))
}

/// What `disconnected_parts` says to run: `ink verify draft-sequence` only where it runs.
fn attachment(verify: bool) -> &'static str {
    match verify {
        true => "Run `ink interfere` or `ink verify draft-sequence` to verify attachment and build order.",
        false => "Run `ink interfere` to verify attachment.",
    }
}

fn brief(v: J) -> J {
    const WHOLE: usize = 1024;
    let bytes = v.to_string().len();
    if bytes <= WHOLE {
        return v;
    }
    match v {
        J::Object(mut m) if m.len() == 1 && m.contains_key("data") => json!({"data": brief_of(m.remove("data").unwrap(), bytes)}),
        v => brief_of(v, bytes),
    }
}

fn brief_of(v: J, bytes: usize) -> J {
    match v {
        J::Object(m) => json!({"keys": m.keys().collect::<Vec<_>>(), "bytes": bytes}),
        J::Array(l) => json!({"items": l.len(), "bytes": bytes}),
        v => json!({"bytes": bytes, "starts": v.to_string().chars().take(80).collect::<String>()}),
    }
}

/// Each file a param's default is written in, read once: `source`'s `text` is what is written there,
/// byte for byte, so an edit can check the file still says it before it rewrites it.
#[derive(Default)]
struct Sources(HashMap<std::path::PathBuf, Option<String>>);

impl Sources {
    fn json(&mut self, at: &ink::lang::ParamSource) -> J {
        let src = self.0.entry(at.file.clone()).or_insert_with(|| String::from_utf8(ink::lang::read_file(&at.file).ok()?).ok());
        let text = src.as_deref().and_then(|src| written_at(src, at.line, at.col));
        json!({"file": at.file.to_string_lossy(), "line": at.line, "col": at.col, "text": text})
    }
}

/// The form written at `line`:`col` (1-based, `col` in characters, as `Sexp`): an atom, a string or a list.
fn written_at(src: &str, line: u32, col: u32) -> Option<String> {
    let row = src.split('\n').nth(line.checked_sub(1)? as usize)?;
    let start = row.char_indices().nth(col.checked_sub(1)? as usize)?.0;
    let from = &src[row.as_ptr() as usize - src.as_ptr() as usize + start..];
    let mut depth = 0usize;
    let mut chars = from.char_indices().peekable();
    let (mut in_str, mut escaped) = (false, false);
    while let Some((i, c)) = chars.next() {
        if in_str {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' if depth == 0 => return Some(from[..i + 1].to_string()),
                '"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            ';' if depth > 0 => while chars.next_if(|&(_, c)| c != '\n').is_some() {},
            '(' => depth += 1,
            ')' if depth == 0 => return (i > 0).then(|| from[..i].to_string()),
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(from[..i + 1].to_string());
                }
            }
            c if depth == 0 && (c.is_whitespace() || c == ';') => return (i > 0).then(|| from[..i].to_string()),
            _ => {}
        }
    }
    (depth == 0 && !in_str && !from.is_empty()).then(|| from.to_string())
}

#[test]
fn a_params_written_form_is_read_back_whole() {
    let src = "(param a 2mm (limits 1mm 4mm))\n  (param b (* 2 (+ 1 \")\" 3)) ; b\n(param \u{e9}t\u{e9} 7)\n(param s \"a\\\"b\")";
    assert_eq!(written_at(src, 1, 10).as_deref(), Some("2mm"));
    assert_eq!(written_at(src, 2, 12).as_deref(), Some("(* 2 (+ 1 \")\" 3))"));
    assert_eq!(written_at(src, 3, 12).as_deref(), Some("7"));
    assert_eq!(written_at(src, 4, 10).as_deref(), Some("\"a\\\"b\""));
    assert_eq!(written_at(src, 9, 1), None);
}
