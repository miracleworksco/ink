//! Automatic wire & ribbon harness cut-list extraction from std's cables, whichever word laid them
//! (`wire-bundle`, `ribbon-cable`, `settle-wires`), plus wire/ribbon bodies that state `(attr cut-length-mm ...)`.

use super::custom::round3;
use super::{Extractor, Resolution, capped, display_name};
use crate::catalog;
use crate::types::{HarnessConductor, HarnessCutEntry, HarnessCutSummary, HarnessKind, Stretch, WireNotCut, do_not_cut_note, is_wiring_text, missing_identifier};
use ink::graph::{BinOp, Graph, Node, NodeId};
use ink::lang::{Doc, Item, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// A routed cable's identity: the shape its `"routed-cable"` tag wraps, never the tag node itself.
/// The shape is hash-consed, the tag is not: a route through a parameterised port (a port turned by
/// a slider) tags one shape twice, once in the binding and once in the body that draws it.
fn routed_shape(g: &Graph, node: NodeId) -> Option<NodeId> {
    match g.nodes.get(node as usize)? {
        Node::Tag(t, inner) if g.tag_names.get(*t as usize).map(String::as_str) == Some("routed-cable") => Some(*inner),
        _ => None,
    }
}

/// If `node` (peeling outer body/lipschitz wrappers) is tagged `"routed-cable"`, its [`routed_shape`].
fn routed_cable_tag(g: &Graph, mut node: NodeId) -> Option<NodeId> {
    loop {
        if let Some(shape) = routed_shape(g, node) {
            return Some(shape);
        }
        match g.nodes.get(node as usize)? {
            Node::Tag(_, inner) | Node::Lipschitz(inner, _, _) => node = *inner,
            _ => return None,
        }
    }
}

/// The [`routed_shape`] of every cable `shape` is drawn with, in union (`BinOp::Min`), each once, and whether it is
/// nothing besides: wire to cut, and no part. Unions share their parts, so each is walked once.
pub(super) fn routed_in(g: &Graph, shape: NodeId) -> (Vec<NodeId>, bool) {
    let (mut found, mut only, mut seen, mut stack) = (Vec::new(), true, HashSet::new(), vec![shape]);
    while let Some(n) = stack.pop() {
        if !seen.insert(n) {
            continue;
        }
        if let Some(routed) = routed_shape(g, n) {
            found.push(routed);
            continue;
        }
        match g.nodes.get(n as usize) {
            Some(&(Node::Tag(_, inner) | Node::Lipschitz(inner, _, _))) => stack.push(inner),
            Some(&Node::Bin(BinOp::Min, a, b)) => stack.extend([a, b]),
            _ => only = false,
        }
    }
    found.sort_unstable();
    found.dedup();
    (found, only)
}

fn eval_positive(doc: &Doc, ctx: &ink::eval::Ctx, val: &Value) -> Option<f64> {
    match val {
        Value::Field(f, _) if !doc.g.depends_on_spatial(*f) => {
            let v = doc.scalar(*f, ctx);
            (v.is_finite() && v > 0.0).then_some(v)
        }
        _ => None,
    }
}

fn parse_color(doc: &Doc, ctx: &ink::eval::Ctx, val: &Value) -> Option<String> {
    match val {
        Value::Str(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Vec(rgb) if rgb.len() == 3 => {
            let mut comps = [0u8; 3];
            for (slot, c) in comps.iter_mut().zip(rgb.iter()) {
                let Value::Field(f, _) = c else { return None };
                if doc.g.depends_on_spatial(*f) {
                    return None;
                }
                let v = doc.scalar(*f, ctx);
                if !v.is_finite() {
                    return None;
                }
                *slot = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            Some(format!("#{:02X}{:02X}{:02X}", comps[0], comps[1], comps[2]))
        }
        _ => None,
    }
}

/// `NAME K N`: the K-th of N stretches of a wire, this one so long. A name alone is one that does not say which, and
/// `NAME K N OF` of a wire of what OF is: another there may have its name.
fn stretch(doc: &Doc, ctx: &ink::eval::Ctx, said: &[Value], length_mm: f64) -> Option<Stretch> {
    let [Value::Str(of), rest @ ..] = said else { return None };
    let of = of.trim().to_owned();
    let number = |v: &Value| eval_positive(doc, ctx, v).map(|x| x.round() as usize);
    let which = if let [k, n, ..] = rest { number(k).zip(number(n)).map(|(k, n)| [k, n]) } else { None };
    let within = if let [_, _, Value::Str(own)] = rest { Some(own.clone()) } else { None };
    (!of.is_empty()).then_some(Stretch { of, which, within, length_mm })
}

/// One wire, or one ribbon, of a cable.
#[derive(Clone)]
pub(super) struct Conductor {
    shape: NodeId,
    pub(super) length_mm: f64,
    color: Option<String>,
    /// What the model calls it, and the wire it is cut from.
    name: Option<String>,
    stock: Option<String>,
    /// The terminals it runs from and to.
    ends: [Option<String>; 2],
    /// What of it lies elsewhere, and the wire it is a stretch of.
    also: Option<String>,
    stretch_of: Option<Stretch>,
    jacket_diameter_mm: Option<f64>,
}

pub(super) struct RoutedDef {
    name: String,
    pub(super) conductors: Vec<Conductor>,
    /// A ribbon's width and thickness.
    ribbon_mm: Option<[f64; 2]>,
}

/// A cable, by what it is: `(vec PATHS SHAPES COLORS SECTION ...)`, as many paths as shapes, every shape a
/// routed cable's (std.ink, "routed cables"). SECTION is a ribbon's width, thickness and twist, or the wires'
/// radius, one for all or one each. After it may come the ties, and for each wire its name, its stock, its two terminals, how much more
/// of it lies elsewhere, where that is, and the wire it is a stretch of with which of how many.
/// A path's length is exact, at `(nth P 4)`. A section it cannot read leaves the wires on the list without one.
pub(super) fn parse_routed_def(doc: &Doc, ctx: &ink::eval::Ctx, name: &str, val: &Value) -> Option<RoutedDef> {
    let Value::Vec(parts) = val else { return None };
    let list = |k: usize| match parts.get(k) {
        Some(Value::Vec(v)) => v.as_slice(),
        _ => &[],
    };
    let (paths, shapes) = (list(0), list(1));
    if paths.is_empty() || paths.len() != shapes.len() {
        return None;
    }
    let section: Vec<Option<f64>> = list(3).iter().map(|v| eval_positive(doc, ctx, v)).collect();
    let ribbon_mm = match section[..] {
        [Some(width), Some(thickness), _] if paths.len() == 1 => Some([round3(width), round3(thickness)]),
        _ => None,
    };
    let radius = |i: usize| if ribbon_mm.is_some() { None } else { section.get(if section.len() == 1 { 0 } else { i }).copied().flatten() };
    let said = |i: usize, k: usize| match list(5).get(i) {
        Some(Value::Vec(of)) if let Some(Value::Str(s)) = of.get(k) => Some(s.trim().to_owned()).filter(|s| !s.is_empty()),
        _ => None,
    };
    let more = |i: usize| match list(5).get(i) {
        Some(Value::Vec(of)) => of.get(4).and_then(|v| eval_positive(doc, ctx, v)).unwrap_or(0.0),
        _ => 0.0,
    };
    let conductor = |(i, (path, shape)): (usize, (&Value, &Value))| {
        let (Value::Vec(path), Value::Field(shape, _)) = (path, shape) else { return None };
        let length_mm = eval_positive(doc, ctx, path.get(4)?)? + more(i);
        Some(Conductor {
            shape: routed_cable_tag(&doc.g, *shape)?,
            length_mm: round3(length_mm),
            color: list(2).get(i).and_then(|c| parse_color(doc, ctx, c)),
            name: said(i, 0),
            stock: said(i, 1),
            ends: [said(i, 2), said(i, 3)],
            also: said(i, 5),
            stretch_of: list(5).get(i).and_then(|of| if let Value::Vec(of) = of { stretch(doc, ctx, of.get(6..)?, length_mm) } else { None }),
            jacket_diameter_mm: radius(i).map(|r| round3(2.0 * r)),
        })
    };
    let conductors = paths.iter().zip(shapes).enumerate().map(conductor).collect::<Option<Vec<_>>>()?;
    Some(RoutedDef { name: name.to_owned(), conductors, ribbon_mm })
}

/// Every cable in the model's definitions, those in lists too, under the name of its definition.
fn routed_defs(doc: &Doc, ctx: &ink::eval::Ctx) -> Vec<RoutedDef> {
    let (mut found, mut seen) = (Vec::new(), HashSet::new());
    for (name, value) in &doc.defs {
        let mut left = vec![value];
        while let Some(value) = left.pop() {
            // A list is shared, not copied, where a model names it again.
            let Value::Vec(parts) = value else { continue };
            if !seen.insert(parts.as_ptr()) {
                continue;
            }
            match parse_routed_def(doc, ctx, name, value) {
                Some(cable) => found.push(cable),
                None => left.extend(parts.iter().rev()),
            }
        }
    }
    found
}

/// A stock's gauge and what it is jacketed in: `24 AWG FEP` is `24 AWG` and `FEP`. One not in AWG is its own gauge.
fn gauge_and_jacket(stock: &str) -> (String, Option<String>) {
    match stock.split_once(" AWG") {
        Some((n, jacket)) if n.parse::<u16>().is_ok() => (format!("{n} AWG"), Some(jacket.trim().to_owned()).filter(|j| !j.is_empty())),
        _ => (stock.to_owned(), None),
    }
}

/// Extract an AWG wire gauge (e.g. `"22 AWG"`) from a description or attribute value.
pub(crate) fn extract_awg_gauge(text: &str) -> Option<String> {
    let tokens: Vec<&str> = text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let valid_awg = |s: &str| s.parse::<u16>().ok().filter(|n| (1..=40).contains(n));
    for pair in tokens.windows(2) {
        if pair[1].eq_ignore_ascii_case("awg")
            && let Some(n) = valid_awg(pair[0])
        {
            return Some(format!("{n} AWG"));
        }
        if pair[0].eq_ignore_ascii_case("awg")
            && let Some(n) = valid_awg(pair[1])
        {
            return Some(format!("{n} AWG"));
        }
    }
    for tok in &tokens {
        let lower = tok.to_ascii_lowercase();
        if let Some(prefix) = lower.strip_suffix("awg")
            && let Some(n) = valid_awg(prefix)
        {
            return Some(format!("{n} AWG"));
        }
        if let Some(suffix) = lower.strip_prefix("awg")
            && let Some(n) = valid_awg(suffix)
        {
            return Some(format!("{n} AWG"));
        }
    }
    None
}

fn clean_ident(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_owned()).filter(|v| !missing_identifier(v))
}

/// Why these are not all the stretches of one wire, if they are not: each by the line and the place in it that it has.
fn not_one_wire(entries: &[HarnessCutEntry], stretches: &[(usize, usize, Option<[usize; 2]>)]) -> Option<String> {
    let of = stretches.iter().map(|s| s.2).collect::<Option<Vec<_>>>();
    let Some(of) = of else { return Some("it is a stretch of it, and does not say which of how many: (stretch-of NAME K N)".into()) };
    let n = of[0][1];
    if of.iter().any(|o| o[1] != n) {
        return Some("its stretches do not agree on how many there are".into());
    }
    let list = |v: Vec<usize>| v.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
    let missing: Vec<usize> = (1..=n).filter(|k| !of.iter().any(|o| o[0] == *k)).collect();
    if !missing.is_empty() {
        return Some(format!("of its {n} stretches, {} {} not placed", list(missing.clone()), if missing.len() == 1 { "is" } else { "are" }));
    }
    let twice: Vec<usize> = (1..=n).filter(|k| of.iter().filter(|o| o[0] == *k).count() > 1).collect();
    if !twice.is_empty() || of.len() > n {
        return Some(format!("more than one wire says it is its stretch {}", list(twice)));
    }
    let lines: Vec<&HarnessCutEntry> = stretches.iter().map(|s| &entries[s.0]).collect();
    if lines.iter().any(|l| l.quantity != lines[0].quantity) {
        return Some(format!("its stretches are placed {} times", list(lines.iter().map(|l| l.quantity).collect())));
    }
    // What it is jacketed in and how thick it is are said by a wire's make, and need not be by a body.
    type Stock = (Option<String>, Option<String>, [Option<String>; 4]);
    let stock = |(e, c, _): &(usize, usize, Option<[usize; 2]>)| -> Stock {
        let line = &entries[*e];
        let color = line.conductors[*c].color.clone().or_else(|| line.color.clone()).map(|c| if c.starts_with('#') { c.to_ascii_uppercase() } else { c });
        let mm = |x: Option<f64>, what: &str| x.map(|x| format!("{x:.2} mm {what}"));
        let sizes = [line.insulation.clone(), mm(line.jacket_diameter_mm, "across"), mm(line.width_mm, "wide"), mm(line.thickness_mm, "thick")];
        (line.gauge.clone(), color, sizes)
    };
    let stocks: Vec<Stock> = stretches.iter().map(stock).collect();
    let same = |a: &Stock, b: &Stock| a.0 == b.0 && a.1 == b.1 && a.2.iter().zip(&b.2).all(|(a, b)| a == b || a.is_none() || b.is_none());
    if stocks.iter().any(|a| stocks.iter().any(|b| !same(a, b))) {
        // How thick each is where that is all that tells them apart.
        let said = |(gauge, color, [jacket, sizes @ ..]): &Stock, thick: bool| {
            let first = [gauge.clone().or(Some("no gauge".into())), jacket.clone(), color.clone().or(Some("no colour".into()))];
            first.into_iter().chain(sizes.iter().filter(|_| thick).cloned()).flatten().collect::<Vec<_>>().join(" ")
        };
        let mut each: Vec<String> = stocks.iter().map(|s| said(s, false)).collect();
        each.dedup();
        if each.len() == 1 {
            each = stocks.iter().map(|s| said(s, true)).collect();
            each.dedup();
        }
        return Some(format!("its stretches are of different wire, {}", each.join(" and ")));
    }
    None
}

/// Wires drawn in stretches, on parts that move apart, each one wire again: on the line of the first, as long as all of
/// them. Those that are not all there, or are not of one wire, stay as they are and say so.
fn join_stretches(entries: &mut Vec<HarnessCutEntry>) {
    let mut wires: BTreeMap<(String, Option<String>), Vec<(usize, usize, Option<[usize; 2]>)>> = BTreeMap::new();
    for (e, entry) in entries.iter().enumerate() {
        for (c, wire) in entry.conductors.iter().enumerate() {
            if let Some(Stretch { of, which, within, .. }) = &wire.stretch_of {
                wires.entry((of.clone(), within.clone())).or_default().push((e, c, *which));
            }
        }
    }
    let mut gone: HashSet<(usize, usize)> = HashSet::new();
    let mut changed: HashSet<usize> = HashSet::new();
    for ((name, _), mut stretches) in wires {
        stretches.sort_by_key(|s| s.2.map(|w| w[0]));
        if let Some(why) = not_one_wire(entries, &stretches) {
            for (e, c, which) in stretches {
                let part = which.map_or("a stretch".to_owned(), |[k, n]| format!("stretch {k} of {n}"));
                entries[e].conductors[c].incomplete = Some(format!("{part} of wire {name}; {why}"));
            }
            continue;
        }
        let stretches: Vec<(usize, usize)> = stretches.into_iter().map(|(e, c, _)| (e, c)).collect();
        let kept = stretches[0];
        let each: Vec<HarnessConductor> = stretches.iter().map(|&(e, c)| entries[e].conductors[c].clone()).collect();
        let mut ends = each.iter().flat_map(|w| [&w.from, &w.to]).flatten().cloned();
        let also: Vec<String> = each.iter().filter_map(|w| w.also.clone()).collect();
        let wire = &mut entries[kept.0].conductors[kept.1];
        *wire = HarnessConductor {
            name: Some(name),
            from: ends.next(),
            to: ends.next_back(),
            also: Some(also.join(", ")).filter(|a| !a.is_empty()),
            stretch_of: None,
            cut_length_mm: round3(each.iter().map(|w| w.stretch_of.as_ref().map_or(w.cut_length_mm, |s| s.length_mm)).sum()),
            instance_paths: capped(each.iter().flat_map(|w| w.instance_paths.clone()).collect()),
            ..wire.clone()
        };
        changed.extend(stretches.iter().map(|s| s.0));
        gone.extend(stretches.into_iter().filter(|s| *s != kept));
    }
    for e in changed {
        let entry = &mut entries[e];
        let before = entry.conductors.len();
        let mut at = 0..;
        entry.conductors.retain(|_| !gone.contains(&(e, at.next().expect("endless"))));
        entry.conductors.iter_mut().enumerate().for_each(|(i, w)| w.index = i + 1);
        let cuts = || entry.conductors.iter().map(|w| w.cut_length_mm);
        (entry.min_cut_length_mm, entry.max_cut_length_mm) = (cuts().fold(f64::INFINITY, f64::min), cuts().fold(0.0, f64::max));
        entry.total_spool_length_mm = if entry.supplied_with.is_some() { 0.0 } else { round3(cuts().sum::<f64>() * entry.quantity as f64) };
        entry.conductor_count -= (before - entry.conductors.len()).min(entry.conductor_count);
    }
    entries.retain(|e| !e.conductors.is_empty());
}

/// The wiring of a design: what is cut from spools, and what each routed body must reach.
pub(super) struct Harnesses {
    pub cut_list: Vec<HarnessCutEntry>,
    /// Item → the run it covers: the exact cut of a single-conductor routed wire or ribbon body,
    /// and the longest wire a cable assembly body draws.
    pub routed_cuts: HashMap<usize, f64>,
    /// Every item the cut list accounts for whole: wire stock, never a part to fabricate.
    pub stocked: HashSet<usize>,
    /// Each routed bundle a cable assembly draws: per conductor, the cable assembly items drawing it.
    pub cable_bundles: Vec<Vec<Vec<usize>>>,
    /// Every item drawing a routed cable, measured or not, and the bindings a cable assembly draws.
    pub routed: HashMap<usize, Vec<String>>,
    /// The wires with no length to cut, those that could not be laid first, and what every view of the bill says of them.
    pub not_cut: Vec<WireNotCut>,
    pub not_cut_note: Option<String>,
}

impl Extractor<'_> {
    /// Extract all wire & ribbon harness cut-list entries for placed items in the assembly.
    ///
    /// `assemblies` are items bought as finished cable assemblies: never wire to cut, so never on the
    /// cut list, but each one's routed run (its longest conductor) is still measured.
    pub(super) fn extract_harnesses(
        &self,
        items: &[Item],
        unresolved: &[(usize, Resolution)],
        assemblies: &HashSet<usize>,
        short: &[ink::lang::NotLaid],
    ) -> Result<Harnesses, String> {
        let excluded: HashSet<usize> = unresolved.iter().filter_map(|(k, r)| matches!(r, Resolution::Reference).then_some(*k)).collect();
        let filed = |k: &usize| !excluded.contains(k) && self.item_attr(&items[*k], "harness-cut-list").is_some();
        if let Some(k) = (0..items.len()).find(filed) {
            return Err(format!(
                "{}: its wires are in the file its `harness-cut-list` names, written by `ink pcb harness`, which is gone. Nothing here says how long they are, so nothing is \
                 bought. Draw them in the assembly, (wiring NAME (wire NAME FROM TO MAKE) ...) (`ink spec --section Wiring`), in place of this body. For a cable bought \
                 with its ends on, take that attribute off and give its longest wire's length, (attr cut-length-mm MM)",
                items[k].label
            ));
        }
        // One proven too short has a length in the model, and none to cut.
        let (mut entries, mut item_cuts, unlaid) = self.harness_wires(items, &excluded, assemblies, short);
        let mut stocked: HashSet<usize> = item_cuts.keys().copied().collect();
        // One that does not lie is wire all the same, no part to make.
        let left_out = |w: &ink::lang::NotLaid| (0..items.len()).any(|k| (unlaid.contains(&k) || assemblies.contains(&k)) && w.bodies.contains(&items[k].label));
        let said = |w: &ink::lang::NotLaid| WireNotCut { wire: w.wire.clone(), why: w.why.clone() };
        let too_short: Vec<WireNotCut> = short.iter().filter(|w| left_out(w)).map(said).collect();
        // (Of one that is both, that it is proven too short says what to change.)
        let unlaid_there = |w: &&ink::lang::NotLaid| left_out(w) && !too_short.iter().any(|s| s.wire == w.wire);
        let not_laid: Vec<WireNotCut> =
            self.doc.wires_not_laid(items).iter().filter(unlaid_there).map(said).map(|w| WireNotCut { why: format!("Ink could not lay it: {}", w.why), ..w }).collect();
        let names: Vec<&str> = not_laid.iter().map(|w| w.wire.as_str()).collect();
        let notes: Vec<String> = [ink::lang::not_laid_note(&names), do_not_cut_note(&too_short)].into_iter().flatten().collect();
        let not_cut_note = (!notes.is_empty()).then(|| notes.join(" "));
        let not_cut = [not_laid, too_short].concat();
        stocked.extend(unlaid);

        // Map every routed cable (its tagged shape) to the placed items containing it.
        let mut node_to_items: HashMap<NodeId, Vec<usize>> = HashMap::new();
        let mut item_routed_tags: HashMap<usize, Vec<NodeId>> = HashMap::new();
        let mut only_routed: HashSet<usize> = HashSet::new();
        let mut flexible = HashSet::new();
        for (idx, it) in items.iter().enumerate() {
            if excluded.contains(&idx) {
                continue;
            }
            if ink::claims::cable_role(self.doc, self.ctx, it).map_err(|e| e.message)? == ink::claims::CableRole::Cable {
                flexible.insert(idx);
            }
            let (tags, only) = routed_in(&self.doc.g, it.shape);
            if !tags.is_empty() {
                if only {
                    only_routed.insert(idx);
                }
                // What a harness made is on the list by what its body says: another wire may be shaped like it.
                for &tag in tags.iter().filter(|_| !stocked.contains(&idx)) {
                    node_to_items.entry(tag).or_default().push(idx);
                }
                item_routed_tags.insert(idx, tags);
            }
        }

        let mut covered_items: HashSet<usize> = stocked.clone();
        let mut seen_defs: HashSet<Vec<NodeId>> = HashSet::new();
        let mut cable_bundles = Vec::new();
        let mut routed_by: HashMap<usize, Vec<String>> = item_routed_tags.keys().map(|&k| (k, Vec::new())).collect();

        // Source 1: the model's cables.
        for RoutedDef { name, conductors, ribbon_mm } in routed_defs(self.doc, self.ctx) {
            if !seen_defs.insert(conductors.iter().map(|c| c.shape).collect()) {
                continue;
            }
            let mut drawn: Vec<(Conductor, Vec<usize>)> =
                conductors.into_iter().map(|c| (node_to_items.get(&c.shape).cloned().unwrap_or_default(), c)).map(|(on, c)| (c, on)).collect();
            let mut bought: Vec<Vec<usize>> = vec![Vec::new(); drawn.len()];
            for ((c, on), cables) in drawn.iter_mut().zip(&mut bought) {
                on.retain(|&k| {
                    if !assemblies.contains(&k) {
                        return true;
                    }
                    covered_items.insert(k);
                    let run = item_cuts.entry(k).or_insert(c.length_mm);
                    *run = run.max(c.length_mm);
                    routed_by.entry(k).or_default().push(name.clone());
                    cables.push(k);
                    false
                });
            }
            if bought.iter().any(|cables| !cables.is_empty()) {
                cable_bundles.push(bought);
            }
            // Record exact per-item cut length for any item whose shape is a single routed conductor.
            for (c, on) in &drawn {
                for &k in on {
                    covered_items.insert(k);
                    if item_routed_tags.get(&k).is_some_and(|t| t.len() == 1) {
                        item_cuts.entry(k).or_insert(c.length_mm);
                    }
                }
            }
            // A wire drawn as a body of its own is of the colour that body says; the cable's is for one that says none.
            let coloured = |(c, on): (Conductor, Vec<usize>)| {
                let of = |k: &usize| {
                    let alone = only_routed.contains(k) && item_routed_tags.get(k).is_some_and(|t| t.len() == 1);
                    alone.then(|| self.item_attr(&items[*k], "color").and_then(|v| parse_color(self.doc, self.ctx, v))).flatten().or_else(|| c.color.clone())
                };
                let mut each: Vec<(Conductor, Vec<usize>)> = Vec::new();
                for k in on {
                    let color = of(&k);
                    match each.iter_mut().find(|(c, _)| c.color == color) {
                        Some((_, on)) => on.push(k),
                        None => each.push((Conductor { color, ..c.clone() }, vec![k])),
                    }
                }
                if each.is_empty() { vec![(c, Vec::new())] } else { each }
            };
            let drawn: Vec<(Conductor, Vec<usize>)> = drawn.into_iter().flat_map(coloured).collect();
            // Wires that say what they are cut from make a line a spool (stock, colour).
            type Spool = Option<(String, Option<String>)>;
            let mut spools: Vec<(Spool, Vec<(Conductor, Vec<usize>)>)> = Vec::new();
            for wire in drawn {
                let spool = wire.0.stock.clone().map(|s| (s, wire.0.color.clone()));
                match spools.iter_mut().find(|(s, _)| *s == spool) {
                    Some((_, wires)) => wires.push(wire),
                    None => spools.push((spool, vec![wire])),
                }
            }
            let many = spools.len() > 1;
            for (spool, wires) in spools {
                if wires.iter().all(|(_, on)| on.is_empty()) {
                    continue;
                }
                // Inspect attributes on the first matched placed item (body or instance) for gauge/vendor/SKU/notes.
                let first_item_idx = wires.iter().flat_map(|(_, on)| on).next().copied();
                let (gauge, vendor, sku, mpn, notes, declared_conductors, attr_width_mm) = self.harness_item_metadata(items, first_item_idx);
                let (stock_gauge, insulation) = spool.as_ref().map(|(s, _)| gauge_and_jacket(s)).unzip();
                let conductor = |index: usize, c: &Conductor, on: &[usize]| HarnessConductor {
                    index,
                    name: c.name.clone(),
                    from: c.ends[0].clone(),
                    to: c.ends[1].clone(),
                    also: c.also.clone(),
                    stretch_of: c.stretch_of.clone().or_else(|| on.first().and_then(|&k| self.item_stretch(&items[k], c.length_mm))),
                    incomplete: None,
                    cut_length_mm: c.length_mm,
                    color: c.color.clone(),
                    instance_paths: capped(on.iter().map(|&k| items[k].label.clone()).collect()),
                };
                let copies = wires[0].1.len();
                let (quantity, conductors): (usize, Vec<_>) = if copies > 0 && wires.iter().all(|(_, on)| on.len() == copies) {
                    (copies, wires.iter().enumerate().map(|(i, (c, on))| conductor(i + 1, c, on)).collect())
                } else {
                    (1, wires.iter().flat_map(|(c, on)| on.iter().map(move |&k| (c, k))).enumerate().map(|(i, (c, k))| conductor(i + 1, c, &[k])).collect())
                };
                let cuts = || conductors.iter().map(|c| c.cut_length_mm);
                let color = spool.as_ref().and_then(|(_, color)| color.clone());
                let kind = if ribbon_mm.is_some() { HarnessKind::RibbonCable } else { HarnessKind::WireBundle };
                entries.push(HarnessCutEntry {
                    name: if many { [Some(format!("{name}:")), spool.map(|s| s.0), color.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ") } else { name.clone() },
                    kind,
                    quantity,
                    conductor_count: if ribbon_mm.is_some() { declared_conductors.unwrap_or(conductors.len()) } else { conductors.len() },
                    gauge: gauge.or(stock_gauge),
                    jacket_diameter_mm: wires[0].0.jacket_diameter_mm,
                    width_mm: ribbon_mm.map(|r| r[0]).or(attr_width_mm),
                    thickness_mm: ribbon_mm.map(|r| r[1]),
                    insulation: insulation.flatten(),
                    color,
                    min_cut_length_mm: cuts().fold(f64::INFINITY, f64::min),
                    max_cut_length_mm: cuts().fold(0.0, f64::max),
                    total_spool_length_mm: round3(cuts().sum::<f64>() * quantity as f64),
                    conductors,
                    source: if ribbon_mm.is_some() { "ribbon_cable" } else { "wire_bundle" }.to_owned(),
                    manufacturer: first_item_idx.and_then(|k| self.maker(&items[k])),
                    vendor,
                    sku,
                    mpn,
                    or_equal: None,
                    supplied_with: None,
                    notes,
                });
            }
        }

        // Source 2: Explicit wire/ribbon bodies with `(attr cut-length-mm ...)` not already matched above.
        #[derive(PartialEq, Eq, PartialOrd, Ord)]
        struct AttrGroupKey {
            name: String,
            kind: HarnessKind,
            cut_um: i64,
            conductor_count: usize,
            gauge: Option<String>,
            width_um: Option<i64>,
            manufacturer: Option<String>,
            vendor: Option<String>,
            sku: Option<String>,
            mpn: Option<String>,
        }
        let mut attr_groups: BTreeMap<AttrGroupKey, (f64, Option<f64>, Option<String>, Option<String>, Vec<String>, HarnessConductor)> = BTreeMap::new();

        let mut stated = HashSet::new();
        for (idx, it) in items.iter().enumerate() {
            if excluded.contains(&idx) || covered_items.contains(&idx) || assemblies.contains(&idx) {
                continue;
            }
            let body = self.item_body(it);
            let Some(cut_mm) = self.item_attr_number(it, body, "cut-length-mm").or_else(|| self.item_attr_number(it, body, "cut-length")).map(round3) else {
                continue;
            };
            let is_routed = item_routed_tags.contains_key(&idx);
            let is_flexible = flexible.contains(&idx);
            let has_wire_attr = ["gauge", "wire-gauge", "awg", "ribbon-width-mm", "conductors", "conductor-count"]
                .iter()
                .any(|k| self.item_attr_text(it, body, k).is_some() || self.item_attr_number(it, body, k).is_some());
            let raw_name = it.instance.as_ref().map_or(it.label.as_str(), |(n, _)| n.as_str());
            let desc = self.item_attr_text(it, body, "description").unwrap_or_default();
            let stock = self.item_attr_text(it, body, "stock").unwrap_or_default();
            let hay = format!("{raw_name} {desc} {stock}");
            if !is_routed && !is_flexible && !has_wire_attr && !is_wiring_text(&hay) {
                continue;
            }

            let (gauge, vendor, sku, mpn, notes, declared_conductors, attr_width_mm) = self.harness_item_metadata(items, Some(idx));
            let lower_hay = hay.to_ascii_lowercase();
            let is_ribbon = attr_width_mm.is_some() || lower_hay.contains("ribbon") || lower_hay.contains("ffc") || lower_hay.contains("fpc");
            let kind = if is_ribbon { HarnessKind::RibbonCable } else { HarnessKind::Wire };
            let conductor_count = declared_conductors.unwrap_or(1);
            let color = self.item_attr(it, "color").and_then(|c| parse_color(self.doc, self.ctx, c));
            let name = display_name(raw_name);
            let key = AttrGroupKey {
                name,
                kind,
                cut_um: (cut_mm * 1000.0).round() as i64,
                conductor_count,
                gauge,
                width_um: attr_width_mm.map(|w| (w * 1000.0).round() as i64),
                manufacturer: self.maker(it),
                vendor,
                sku,
                mpn,
            };
            let said = |k: &str| self.item_attr_text(it, body, k);
            let facts = HarnessConductor { from: said("from"), to: said("to"), also: said("also"), stretch_of: self.item_stretch(it, cut_mm), ..Default::default() };
            let slot = attr_groups.entry(key).or_insert_with(|| (cut_mm, attr_width_mm, color, notes, Vec::new(), facts));
            slot.4.push(it.label.clone());
            stated.insert(idx);
        }

        for (key, (cut_mm, width_mm, color, notes, paths, facts)) in attr_groups {
            let quantity = paths.len();
            let total_spool = round3(cut_mm * quantity as f64);
            entries.push(HarnessCutEntry {
                name: key.name,
                kind: key.kind,
                quantity,
                conductor_count: key.conductor_count,
                gauge: key.gauge,
                jacket_diameter_mm: None,
                width_mm,
                thickness_mm: None,
                insulation: None,
                color: None,
                conductors: vec![HarnessConductor {
                    index: 1,
                    name: facts.stretch_of.as_ref().map(|s| s.of.clone()),
                    cut_length_mm: cut_mm,
                    color,
                    instance_paths: capped(paths),
                    ..facts
                }],
                min_cut_length_mm: cut_mm,
                max_cut_length_mm: cut_mm,
                total_spool_length_mm: total_spool,
                source: "attr_cut_length_mm".to_owned(),
                manufacturer: key.manufacturer,
                vendor: key.vendor,
                sku: key.sku,
                mpn: key.mpn,
                or_equal: None,
                supplied_with: None,
                notes,
            });
        }

        let listed = |k: &usize| (covered_items.contains(k) || stated.contains(k)) && !assemblies.contains(k);
        stocked.extend(only_routed.iter().filter(|k| listed(k)));
        join_stretches(&mut entries);
        self.offer_wire(&mut entries);
        Ok(Harnesses { cut_list: entries, routed_cuts: item_cuts, stocked, cable_bundles, routed: routed_by, not_cut, not_cut_note })
    }

    /// Names, of each wire nobody is named for, one of its insulation, gauge, thickness and colour from the makers' tables in the
    /// catalog. Where the tables have none such, none.
    fn offer_wire(&self, entries: &mut [HarnessCutEntry]) {
        let nameless =
            |e: &HarnessCutEntry| e.kind != HarnessKind::RibbonCable && e.supplied_with.is_none() && [&e.manufacturer, &e.mpn, &e.vendor, &e.sku].iter().all(|x| x.is_none());
        if !entries.iter().any(nameless) {
            return;
        }
        let Some(table) = self.parts_table("cable/hook-up-wire.json") else { return };
        let one = |e: &HarnessCutEntry| {
            let color = ink::lang::wire_color_name(e.color.as_deref()?)?;
            let (gauge, wires) = (e.gauge.as_deref()?, table["wires"].as_array()?);
            let of = |key: &str, is: &str| wires.iter().find(|w| w[key] == is);
            let (kind, size) = match gauge.strip_suffix(" AWG") {
                Some(awg) => of("insulation", e.insulation.as_deref()?).map(|w| (w, &w["awg"][awg])),
                // By what it is called, `H07V-K 2.5 mm2`.
                None => gauge.strip_suffix(" mm2").and_then(|g| g.rsplit_once(' ')).and_then(|(stock, mm2)| of("stock", stock).map(|w| (w, &w["mm2"][mm2]))),
            }?;
            // A maker's sheet gives its diameter to 0.1 mm, or from the least to the most.
            let over = &size["over-mm"];
            let [least, most] = [0, 1].map(|k| over.get(k).unwrap_or(over).as_f64());
            let near = (least? - 0.1..most? + 0.1).contains(&e.jacket_diameter_mm?);
            near.then(|| Some(crate::catalog::or_equal(kind["manufacturer"].as_str()?, size["numbers"][color].as_str()?))).flatten()
        };
        for e in entries.iter_mut().filter(|e| nameless(e)) {
            e.or_equal = one(e);
        }
    }

    /// A table of the catalog, `cable/cable-ties.json`.
    pub(super) fn parts_table(&self, name: &str) -> Option<serde_json::Value> {
        let text = self.catalogs.iter().find_map(|dir| std::fs::read_to_string(dir.join("parts").join(name)).ok())?;
        serde_json::from_str(&text).ok()
    }

    pub(super) fn item_attr<'a>(&'a self, it: &'a Item, key: &str) -> Option<&'a Value> {
        it.attrs.iter().chain(self.item_body(it).into_iter().flat_map(|b| b.attrs.iter())).find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// `(attr stretch-of (vec NAME K N))`, of a wire cut to `cut_mm` unless it says itself how long.
    fn item_stretch(&self, it: &Item, cut_mm: f64) -> Option<Stretch> {
        let body = self.item_body(it);
        let length_mm = self.item_attr_number(it, body, "cut-length-mm").or_else(|| self.item_attr_number(it, body, "cut-length")).unwrap_or(cut_mm);
        match self.item_attr(it, "stretch-of")? {
            Value::Vec(said) => stretch(self.doc, self.ctx, said, length_mm),
            name => stretch(self.doc, self.ctx, std::slice::from_ref(name), length_mm),
        }
    }

    /// The wires `(harness NAME CABLE ...)` made: each by what its own body says, a line a spool (stock, colour) of each
    /// harness, and every such item's cut; and those that have none, for they could not be laid or are `short`.
    fn harness_wires(
        &self,
        items: &[Item],
        excluded: &HashSet<usize>,
        assemblies: &HashSet<usize>,
        short: &[ink::lang::NotLaid],
    ) -> (Vec<HarnessCutEntry>, HashMap<usize, f64>, Vec<usize>) {
        type Spool = (String, Option<String>, Option<String>, Vec<i64>, [Option<String>; 3]);
        // Each wire is a body of its own, placed as often as its harness is.
        type Wire = (String, Vec<usize>);
        let (mut spools, mut cuts): (Vec<(Spool, Vec<Wire>)>, HashMap<usize, f64>) = (Vec::new(), HashMap::new());
        let mut not_laid: Vec<usize> = Vec::new();
        // The leads a part comes with are cut to length too, though they are no part of what is bought.
        let supplied = |it: &Item| self.item_attr_text(it, self.item_body(it), "supplied-with");
        let numbers = |it: &Item, key: &str| match self.item_attr(it, key) {
            Some(Value::Vec(v)) => v.iter().map(|x| eval_positive(self.doc, self.ctx, x).unwrap_or(0.0)).collect(),
            _ => Vec::new(),
        };
        for (idx, it) in items.iter().enumerate() {
            let body = self.item_body(it);
            let bought = !excluded.contains(&idx) && self.item_attr_text(it, body, "harness").as_deref() == Some("wire");
            if assemblies.contains(&idx) || !(bought || supplied(it).is_some()) {
                continue;
            }
            let cut = self.item_attr_number(it, body, "cut-length-mm").filter(|_| !short.iter().any(|w| w.bodies.contains(&it.label)));
            let Some(cut) = cut else {
                not_laid.push(idx);
                continue;
            };
            let Some((harness, _)) = body.and_then(|b| b.name.rsplit_once('/')) else { continue };
            cuts.insert(idx, round3(cut));
            let color = self.item_attr(it, "color").and_then(|c| parse_color(self.doc, self.ctx, c)).or_else(|| self.item_attr_text(it, body, "striped"));
            let size = numbers(it, "section-mm").iter().map(|mm: &f64| (mm * 1000.0).round() as i64).collect();
            let spool = (harness.to_owned(), self.item_attr_text(it, body, "description"), color, size, [self.maker(it), self.item_attr_text(it, body, "mpn"), supplied(it)]);
            let at = spools.iter().position(|(s, _)| *s == spool).unwrap_or_else(|| {
                spools.push((spool, Vec::new()));
                spools.len() - 1
            });
            let (name, wires) = (&body.expect("it has a name").name, &mut spools[at].1);
            match wires.iter_mut().find(|w| w.0 == *name) {
                Some(w) => w.1.push(idx),
                None => wires.push((name.clone(), vec![idx])),
            }
        }
        let line = |(spool, wires): &(Spool, Vec<Wire>)| {
            let (harness, stock, color, _, [_, _, with]) = spool;
            let harness = harness.rsplit('/').next().unwrap_or(harness);
            let first = &items[wires[0].1[0]];
            let (gauge, vendor, sku, mpn, _, declared, width) = self.harness_item_metadata(items, Some(wires[0].1[0]));
            let (stock_gauge, insulation) = stock.as_deref().map(gauge_and_jacket).unzip();
            let section = numbers(first, "section-mm");
            let ribbon = if let [w, t, _] = section[..] { Some([round3(w), round3(t)]) } else { None };
            let conductor = |(index, (_, on)): (usize, &Wire)| {
                let (it, body) = (&items[on[0]], self.item_body(&items[on[0]]));
                let said = |key: &str| self.item_attr_text(it, body, key);
                HarnessConductor {
                    index: index + 1,
                    name: it.label.rsplit('/').next().map(str::to_owned),
                    from: said("from"),
                    to: said("to"),
                    also: said("also"),
                    stretch_of: self.item_stretch(it, cuts[&on[0]]),
                    incomplete: None,
                    cut_length_mm: cuts[&on[0]],
                    color: color.clone(),
                    instance_paths: capped(on.iter().map(|&k| items[k].label.clone()).collect()),
                }
            };
            let conductors: Vec<HarnessConductor> = wires.iter().enumerate().map(conductor).collect();
            let lengths = || conductors.iter().map(|c| c.cut_length_mm);
            let quantity = wires[0].1.len();
            let came = with.as_ref().map(|part| {
                let long = self.item_attr_number(first, self.item_body(first), "supplied-mm").map_or(String::new(), |mm| format!(", {mm} mm long"));
                format!("the leads {part} comes with{long}: cut them to length, none to buy")
            });
            HarnessCutEntry {
                name: [Some(format!("{harness}:")), stock.clone(), color.clone()].into_iter().flatten().collect::<Vec<_>>().join(" "),
                kind: if ribbon.is_some() { HarnessKind::RibbonCable } else { HarnessKind::WireBundle },
                quantity,
                conductor_count: declared.filter(|_| ribbon.is_some()).unwrap_or(conductors.len()),
                gauge: gauge.or(stock_gauge),
                jacket_diameter_mm: if let [r] = section[..] { Some(round3(2.0 * r)) } else { None },
                width_mm: ribbon.map(|r| r[0]).or(width),
                thickness_mm: ribbon.map(|r| r[1]),
                insulation: insulation.flatten(),
                color: color.clone(),
                min_cut_length_mm: lengths().fold(f64::INFINITY, f64::min),
                max_cut_length_mm: lengths().fold(0.0, f64::max),
                total_spool_length_mm: if with.is_some() { 0.0 } else { round3(lengths().sum::<f64>() * quantity as f64) },
                conductors,
                source: "harness".to_owned(),
                manufacturer: self.maker(first),
                vendor,
                sku,
                mpn,
                or_equal: None,
                supplied_with: with.clone(),
                notes: came,
            }
        };
        let entries = spools.iter().map(line).collect();
        // (Of what is bought, only.)
        cuts.retain(|k, _| !excluded.contains(k));
        (entries, cuts, not_laid)
    }

    fn maker(&self, it: &Item) -> Option<String> {
        clean_ident(self.item_attr_text(it, self.item_body(it), "manufacturer"))
    }

    #[allow(clippy::type_complexity)]
    pub(super) fn harness_item_metadata(
        &self,
        items: &[Item],
        item_idx: Option<usize>,
    ) -> (Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<usize>, Option<f64>) {
        let Some(it) = item_idx.and_then(|i| items.get(i)) else {
            return (None, None, None, None, None, None, None);
        };
        let body = self.item_body(it);
        let text = |k: &str| self.item_attr_text(it, body, k);
        let number = |k: &str| self.item_attr_number(it, body, k);

        let desc = text("description");
        let mat_note = text("material-note");
        let stock = text("stock");
        let body_name = it.instance.as_ref().map(|(n, _)| n.as_str()).unwrap_or(&it.label);

        let gauge = text("gauge")
            .or_else(|| text("wire-gauge"))
            .or_else(|| text("awg"))
            .or_else(|| number("awg").map(|n| format!("{} AWG", n.round() as u16)))
            .or_else(|| desc.as_deref().and_then(extract_awg_gauge))
            .or_else(|| mat_note.as_deref().and_then(extract_awg_gauge))
            .or_else(|| stock.as_deref().and_then(extract_awg_gauge))
            .or_else(|| extract_awg_gauge(body_name));

        let vendor = clean_ident(text("supplier").or_else(|| text("vendor"))).map(|v| catalog::canonical_vendor(&v));
        let sku = clean_ident(text("sku"));
        let mpn = clean_ident(text("mpn").or_else(|| text("part-number")));
        let declared_conductors = number("conductors").or_else(|| number("conductor-count")).or_else(|| number("pins")).map(|n| n.round() as usize).filter(|&n| n > 0);
        let attr_width_mm = number("ribbon-width-mm").or_else(|| number("width-mm")).map(round3);
        (gauge, vendor, sku, mpn, desc, declared_conductors, attr_width_mm)
    }
}

/// Roll up total wire spool length, ribbon cable length, and grouped reel lengths across all harness entries.
pub(super) fn summarize_harnesses(entries: &[HarnessCutEntry]) -> Option<HarnessCutSummary> {
    crate::types::summarize_harness_entries(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drawn in stretches it is one cut, its length rounded once. Another wiring's wire of its name is another wire.
    #[test]
    fn stretches_join_to_the_wire_of_their_own_wiring() {
        let laid = |(within, k, length_mm): (&str, usize, f64)| HarnessConductor {
            stretch_of: Some(Stretch { of: "one".into(), which: Some([k, 3]), within: Some(within.into()), length_mm }),
            cut_length_mm: round3(length_mm),
            ..Default::default()
        };
        let all = [("a/loom", 1, 95.0004), ("b/loom", 1, 50.0), ("a/loom", 2, 361.8044), ("a/loom", 3, 116.3934), ("b/loom", 3, 60.0), ("b/loom", 2, 70.0)];
        let mut entries = vec![HarnessCutEntry { conductors: all.into_iter().map(laid).collect(), quantity: 1, conductor_count: 6, ..Default::default() }];
        join_stretches(&mut entries);
        let [e] = &entries[..] else { panic!("{entries:#?}") };
        assert_eq!(e.conductors.iter().map(|w| (w.cut_length_mm, w.incomplete.clone())).collect::<Vec<_>>(), [(573.198, None), (180.0, None)]);
        assert_eq!((e.conductor_count, e.total_spool_length_mm), (2, 753.198));
    }

    /// A body `ink pcb harness` wrote names its wires only in a file nothing reads now. Were it bought by the rest it says,
    /// a jumper too short for it would be in the cart.
    #[test]
    fn a_harness_whose_wires_are_in_a_cut_list_file_is_refused() {
        let dir = std::env::temp_dir().join(format!("ink-bom-cut-list-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("box.ink");
        let opts = crate::BomOptions { skip_volume: true, no_bench: true, ..Default::default() };
        for (says, bought) in [("", false), ("(attr sku \"TEST-GH-2\")", false), ("(attr role \"reference\")", true)] {
            let harness = format!("(body harness (shape (cylinder-z 0.9 100)) {says} (attr harness-cut-list \"link.harness-bom.json\"))");
            let plate = "(body plate (shape (box-bounds 9 19 0 10 0 3)) (attr material \"pla\") (attr process \"fdm\"))";
            std::fs::write(&file, format!("(import \"std\")\n{harness}\n{plate}\n(assembly root (instance a harness) (instance plate plate))\n")).unwrap();
            match crate::extract_bom(&file, &opts) {
                Ok(_) => assert!(bought, "{says} is bought"),
                Err(why) => assert!(!bought && ["root/a", "(wiring NAME", "cut-length-mm"].iter().all(|w| why.contains(w)), "{says}: {why}"),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_awg_gauge_from_descriptions_and_tokens() {
        assert_eq!(extract_awg_gauge("22 AWG hookup wire, NEMA 17 4-wire motor harness").as_deref(), Some("22 AWG"));
        assert_eq!(extract_awg_gauge("28AWG silicone wire").as_deref(), Some("28 AWG"));
        assert_eq!(extract_awg_gauge("AWG 18 power lead").as_deref(), Some("18 AWG"));
        assert_eq!(extract_awg_gauge("AWG20 twisted pair").as_deref(), Some("20 AWG"));
        assert_eq!(extract_awg_gauge("2020 aluminum extrusion"), None);
        assert_eq!(extract_awg_gauge("999 AWG invalid"), None);
    }

    /// A cable is wire to cut whichever word laid it, whatever else its value carries and wherever it is kept.
    #[test]
    fn every_kind_of_cable_is_on_the_cut_list_and_one_that_cannot_be_measured_says_so() {
        let dir = std::env::temp_dir().join(format!("ink-bom-cables-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("wired.ink");
        std::fs::write(
            &file,
            r##"(import "std")
(fn pin (x y z exit) (cable-port (vec x y z) (vec exit 0 0) 4 (vec 0 1 0)))
(def bench (box-bounds -10 90 -30 30 -4 0))
(def leads (settle-wires (vec
  (loose-wire (terminal "J1 pin 3" (at (rot-y 90) (move 0 0 12)) 4) (pin 80 0 12 -1) (fep-wire 24) (length 130) (called "sense") (coloured "red"))
  (loose-wire (pin 0 8 12 1) (pin 80 8 12 -1) (fep-wire 24) (length 120) (called "drive") (coloured "red"))
  (loose-wire (pin 0 16 12 1) (pin 80 16 12 -1) (wire-make 1.5 9 20 200 400 "H07V-K 1.5 mm2") (length 110) (called "earth"))) bench))
(def kept (vec 1 (vec (wire-bundle (pin 0 -20 12 1) (pin 80 -20 12 -1) inf 2.5 .8 .35 8 (vec "red" "black")))))
(body (lead (i 0)) (shape (nth (cable-shapes leads) i)))
(body pair (shape (cable-shape (nth (nth kept 1) 0))))
(body inline (shape (cable-shape (wire-bundle (pin 0 -20 42 1) (pin 80 -20 42 -1) inf 2.5 .8 .35 8 (vec "red" "black")))))
(assembly root (for i (range 3) (instance lead-$i (lead i))) (instance pair pair) (instance inline inline))
"##,
        )
        .unwrap();
        let report = crate::extract_bom(&file, &crate::BomOptions { skip_volume: true, no_bench: true, ..Default::default() }).expect("BOM");
        let lines: Vec<_> = report
            .harness_cut_list
            .iter()
            .map(|h| (h.name.as_str(), h.gauge.as_deref(), h.insulation.as_deref(), h.conductors.iter().map(|c| (c.name.as_deref(), c.cut_length_mm)).collect::<Vec<_>>()))
            .collect();
        assert_eq!(lines.len(), 3, "{lines:#?}");
        assert_eq!(lines[0], ("leads: 24 AWG FEP red", Some("24 AWG"), Some("FEP"), vec![(Some("sense"), 130.0), (Some("drive"), 120.0)]));
        assert_eq!((lines[1].1, lines[1].3.as_slice()), (Some("H07V-K 1.5 mm2"), [(Some("earth"), 110.0)].as_slice()));
        assert_eq!((lines[2].0, lines[2].3.len()), ("kept", 2));
        let sense = &report.harness_cut_list[0].conductors[0];
        assert_eq!((sense.from.as_deref(), sense.to.as_deref()), (Some("J1 pin 3"), None));
        let reels = &report.summary.harness_summary.as_ref().unwrap().reels;
        assert!(reels.iter().any(|r| (r.gauge.as_deref(), r.color.as_deref(), r.total_length_mm) == (Some("24 AWG"), Some("red"), 250.0)), "{reels:#?}");
        let left: Vec<_> = report.unclassified.iter().map(|u| (u.name.as_str(), u.reason.contains("its length is not known"))).collect();
        assert_eq!(left, [("inline", true)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A wire that could not be laid is on no cut list, and the bill says so.
    #[test]
    fn a_wire_that_is_not_laid_is_said_to_have_no_length() {
        let dir = std::env::temp_dir().join(format!("ink-bom-not-laid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("wired.ink");
        std::fs::write(
            &file,
            r#"(import "std") (body left (shape (box-bounds -8 0 -8 8 -8 8)) (port p (at (rot-y 90)) (pins a b) (pitch 6)))
(body right (shape (box-bounds 0 8 -8 8 -8 8)) (port p (at (rot-y -90)) (pins b a) (pitch 6)))
(assembly root (instance l left) (instance r right (at (move 60 0 0))) (wiring loom (wire long l/p/a r/p/a (fep-wire 24)) (wire short l/p/b r/p/b (fep-wire 24) (length 30))))"#,
        )
        .unwrap();
        let report = crate::extract_bom(&file, &crate::BomOptions { skip_volume: true, no_bench: true, ..Default::default() }).expect("BOM");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(report.not_laid, ["root/loom/short"]);
        // That is no proof that it does not reach, and is not said to be.
        let why = &report.wires_not_cut.as_ref().unwrap()[0];
        assert!(why.wire == "root/loom/short" && why.why.starts_with("Ink could not lay it: "), "{why:?}");
        assert!(report.unclassified.iter().all(|u| !u.name.contains("loom")), "{:?}", report.unclassified);
        let cut: Vec<_> = report.harness_cut_list.iter().flat_map(|h| &h.conductors).map(|c| c.name.as_deref()).collect();
        assert_eq!(cut, [Some("long")]);
        let bill = crate::render::render_markdown(&report);
        assert!(bill.contains("\n\nINCOMPLETE: Ink could not lay all of 1 wire: root/loom/short. These resu"), "{bill}");
        // A sheet of it has a row for the wire, before any length.
        let sheet = crate::render::render_csv(&report);
        assert!(sheet.lines().nth(1).unwrap().starts_with("Missing,,,,,root/loom/short,Wire,") && sheet.contains("INCOMPLETE"), "{sheet}");
    }

    /// A wire that lies where the model loads and is proven too short for its motion is on no cut list and in no total. One beside it
    /// that reaches is cut and bought as before, and so is the wire itself once it is long enough.
    #[test]
    fn a_wire_proven_too_short_for_its_motion_is_not_cut() {
        let bill = |tag: &str, axis: f64, other: f64| {
            let dir = std::env::temp_dir().join(format!("ink-bom-short-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("axis.ink"),
                format!(
                    r#"(import "std") (t-span 0 1s)
(body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
(assembly axis (instance fixed socket (at (rot-y 90))) (instance carriage socket (at (rot-y -90) (move (+ 110 (* 40 (/ t 1s))) 0 0)))
  (instance fixed-2 socket (at (rot-y 90) (move 0 60 0))) (instance carriage-2 socket (at (rot-y -90) (move (+ 110 (* 40 (/ t 1s))) 60 0)))
  (wiring loom (clearance 0.1) (wire lead fixed/p carriage/p (fep-wire 24 "red") (length {axis}))
    (wire other fixed-2/p carriage-2/p (fep-wire 24 "red") (length {other}))))
(assembly root (instance left axis) (instance right axis (at (move 0 0 200))))"#
                ),
            )
            .unwrap();
            let report = crate::extract_bom(&dir.join("axis.ink"), &crate::BomOptions { skip_volume: true, no_bench: true, ..Default::default() }).expect("BOM");
            let _ = std::fs::remove_dir_all(&dir);
            report
        };
        let cuts = |r: &crate::types::BomReport| -> Vec<(String, f64, usize)> {
            r.harness_cut_list.iter().flat_map(|h| h.conductors.iter().map(|c| (c.name.clone().unwrap(), c.cut_length_mm, h.quantity))).collect()
        };
        let reel = |r: &crate::types::BomReport| r.summary.harness_summary.as_ref().map_or(0.0, |s| s.total_spool_length_mm);

        let short = bill("short", 130.0, 180.0);
        let held = short.wires_not_cut.as_ref().unwrap();
        assert_eq!(held.iter().map(|w| w.wire.as_str()).collect::<Vec<_>>(), ["root/left/loom/lead", "root/right/loom/lead"]);
        assert!(held.iter().all(|w| w.why == "at t=1 its ends need at least 150.0 mm of it, and it is 130.0 mm long: 20.0 mm too short"), "{held:?}");
        assert_eq!(short.not_laid, ["root/left/loom/lead", "root/right/loom/lead"]);
        assert_eq!((cuts(&short), reel(&short)), (vec![("other".into(), 180.0, 2)], 360.0));
        assert!(short.unclassified.iter().all(|u| !u.name.contains("loom")), "{:?}", short.unclassified);
        for view in [crate::render::render_markdown(&short), crate::render::render_csv(&short), crate::render_html::render_html(&short)] {
            assert!(view.contains("root/left/loom/lead") && view.contains("20.0 mm too short") && view.to_lowercase().contains("do not cut"), "{view}");
        }

        let mended = bill("mended", 180.0, 180.0);
        assert_eq!((mended.wires_not_cut.as_deref(), mended.not_laid.len(), mended.not_laid_note.as_deref()), (Some(&[][..]), 0, None));
        assert_eq!((cuts(&mended), reel(&mended)), (vec![("lead".into(), 180.0, 2), ("other".into(), 180.0, 2)], 720.0));

        // With both of them short nothing is left to cut.
        let none = bill("none", 130.0, 130.0);
        assert!(none.harness_cut_list.is_empty() && none.summary.harness_summary.is_none() && none.wires_not_cut.unwrap().len() == 4);
    }

    /// The leads a part comes with are cut like any other wire, and none of them is bought.
    #[test]
    fn the_leads_a_part_comes_with_are_on_the_cut_list_and_off_the_spool() {
        let dir = std::env::temp_dir().join(format!("ink-bom-supplied-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("supplied.ink"),
            r#"(import "std")
(body supply (shape (box-bounds -20 20 -10 10 0 20)) (attr process "buy")
  (port out (at (rot-x 90) (move 0 -10 8)) (pins + -) (pitch 6) (lead 3) (gives (+ -) 24V 3A)))
(body fan (shape (box-bounds -20 20 -5 5 0 40)) (attr process "buy")
  (port lead (at (rot-x 90) (move 0 -5 6)) (pins + -) (pitch 2.54) (limit 5A) (leads (pvc-wire 22) 300 "red" "black") (takes (+ -) 24V 0.1A)))
(assembly root (instance psu supply) (instance fan fan (at (move 65 0 0)))
  (instance lamp supply (at (move -65 0 0)))
  (wiring loom (wire plus fan/lead/+ psu/out/+ (supplied) (length 90)) (wire minus fan/lead/- psu/out/- (supplied) (length 91))
    (wire own psu/out/+ lamp/out/+ (pvc-wire 22 "red") (length 100))))
"#,
        )
        .unwrap();
        let report = crate::extract_bom(&dir.join("supplied.ink"), &crate::BomOptions { skip_volume: true, no_bench: true, units: 2, ..Default::default() }).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let line =
            |h: &HarnessCutEntry| (h.supplied_with.clone(), h.quantity, h.conductors.iter().map(|c| (c.name.clone().unwrap(), c.cut_length_mm)).collect::<Vec<_>>(), h.spool_mm());
        let mut lines: Vec<_> = report.harness_cut_list.iter().map(line).collect();
        lines.sort_by(|a, b| a.2[0].0.cmp(&b.2[0].0));
        let (fan, cut) = (Some("fan".to_owned()), |name: &str, mm: f64| vec![(name.to_owned(), mm)]);
        assert_eq!(lines, [(fan.clone(), 2, cut("minus", 91.0), None), (None, 2, cut("own", 100.0), Some(200.0)), (fan, 2, cut("plus", 90.0), None)]);
        let reels = report.summary.harness_summary.as_ref().unwrap();
        assert_eq!((reels.total_conductors, reels.total_spool_length_mm, reels.reels.len()), (2, 200.0, 1));
        assert!(report.summary.cannot_be_ordered.iter().all(|l| !l.contains("black")), "{:?}", report.summary.cannot_be_ordered);
        let bill = crate::render::render_markdown(&report);
        assert!(bill.contains("(comes with fan)") && bill.contains("minus 91.000"), "{bill}");
    }

    /// The bill of these cables, (NAME WIRES), each placed so many times: its wires by name, length, how often, and what they lack.
    fn bill(name: &str, cables: &[(&str, &str, usize)]) -> Vec<(String, f64, usize, Option<String>)> {
        let dir = std::env::temp_dir().join(format!("ink-bom-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut src = "(import \"std\")\n(fn wire (name make mm opts ...) (loose-wire (port-at (axes (origin 0 0 0) (x 0 1 0) (z 1 0 0)) 4) (port-at (axes (origin 80 0 0) (x 0 1 0) (z -1 0 0)) 4) make (length mm) (called name) (coloured \"#C42A1E\") opts))\n".to_owned();
        let mut placed = String::new();
        for (k, (cable, wires, times)) in cables.iter().enumerate() {
            src += &format!("(def {cable} (settle-wires (vec {wires}) inf))\n(assembly on-{cable} (harness {cable} {cable}))\n");
            (0..*times).for_each(|i| placed += &format!(" (instance {cable}-{i} on-{cable} (at (move 0 {} {})))", 30 * i, 30 * k));
        }
        std::fs::write(dir.join("wired.ink"), format!("{src}(assembly root{placed})\n")).unwrap();
        let report = crate::extract_bom(&dir.join("wired.ink"), &crate::BomOptions { skip_volume: true, no_bench: true, ..Default::default() }).expect("BOM");
        let _ = std::fs::remove_dir_all(&dir);
        report.harness_cut_list.iter().flat_map(|h| h.conductors.iter().map(|c| (c.name.clone().unwrap(), c.cut_length_mm, h.quantity, c.incomplete.clone()))).collect()
    }

    /// Wires of one shape are each their own on the bill, by what each says and not by what is shaped like it.
    #[test]
    fn wires_of_one_shape_keep_their_own_names_and_lengths() {
        let (red, black) = ("(wire \"red\" (fep-wire 24) 100 (also 10 \"loop\"))", "(wire \"black\" (fep-wire 24) 100 (also 50 \"loop\"))");
        let whole = |name: &str, mm: f64, times| (name.to_owned(), mm, times, None);
        assert_eq!(bill("alike", &[("a", red, 1), ("b", black, 2)]), [whole("red", 110.0, 1), whole("black", 150.0, 2)]);
        assert_eq!(bill("unplaced", &[("a", red, 0), ("b", black, 1)]), [whole("black", 150.0, 1)]);
    }

    /// A stretch is no whole wire till the others of it are there, as many, of the same wire: it stays, and says so.
    #[test]
    fn stretches_that_are_no_whole_wire_stay_and_say_so() {
        let part = |make: &str, which: &str| format!("(wire \"s\" ({make}) 100 (stretch-of \"w\" {which}))");
        let fep = |which: &str| part("fep-wire 24", which);
        for (name, a, b, times, says) in [
            ("alone", fep("1 2"), fep("2 2"), [1, 0], "stretch 1 of 2 of wire w; of its 2 stretches, 2 is not placed"),
            ("middle", fep("1 3"), fep("3 3"), [1, 1], "of its 3 stretches, 2 is not placed"),
            ("unlike", fep("1 2"), part("pvc-wire 18", "2 2"), [1, 1], "of different wire, 24 AWG FEP #C42A1E and 18 AWG PVC #C42A1E"),
            (
                "thicker",
                part("stranded-wire 19 0.12 1.26 586 2.15 3 24 \"FEP\"", "1 2"),
                part("stranded-wire 19 0.12 3.0 586 2.15 3 24 \"FEP\"", "2 2"),
                [1, 1],
                "of different wire, 24 AWG FEP #C42A1E 1.26 mm across and 24 AWG FEP #C42A1E 3.00 mm across",
            ),
            ("oftener", fep("1 2"), fep("2 2"), [2, 1], "placed 2, 1 times"),
        ] {
            let got = bill(name, &[("a", &a, times[0]), ("b", &b, times[1])]);
            assert!(got.iter().all(|w| w.1 == 100.0 && w.3.as_ref().is_some_and(|why| why.contains(says))), "{name}: {got:?}");
        }
        let twice = bill("twice", &[("a", &fep("1 2"), 1), ("b", &fep("2 2"), 1), ("c", &fep("2 2"), 1)]);
        assert!(twice.len() == 3 && twice.iter().all(|w| w.3.as_ref().is_some_and(|why| why.contains("more than one wire says it is its stretch 2"))), "{twice:?}");
        assert_eq!(bill("both", &[("b", &fep("2 2"), 3), ("a", &fep("1 2"), 3)]), [("w".to_owned(), 200.0, 3, None)]);
    }

    /// A cable's wires each drawn as a body of its own are of the colours their bodies say, and so join the rest of their wire.
    #[test]
    fn a_wire_is_of_the_colour_its_body_says() {
        let dir = std::env::temp_dir().join(format!("ink-bom-coloured-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("wired.ink");
        std::fs::write(
            &file,
            r##"(import "std")
(fn end (x y exit) (terminal "" (axes (origin x y 12) (x 0 1 0) (z exit 0 0)) 4))
(def pack (settle-wires (vec
  (loose-wire (end 0 0 1) (end 80 0 -1) (fep-wire 24) (length 100) (called "a"))
  (loose-wire (end 0 8 1) (end 80 8 -1) (fep-wire 24) (length 90) (called "b"))) inf))
(body a (shape (nth (cable-shapes pack) 0)) (attr color "#C42A1E") (attr stretch-of (vec "a" 1 2)))
(body b (shape (nth (cable-shapes pack) 1)) (attr color "#1E2AC4"))
(body on (shape (rod-x 0.6 90 150 0 12)) (attr gauge "24 AWG") (attr color "#C42A1E") (attr cut-length-mm 60) (attr stretch-of (vec "a" 2 2)))
(assembly root (instance a a) (instance b b) (instance on on))
"##,
        )
        .unwrap();
        let report = crate::extract_bom(&file, &crate::BomOptions { skip_volume: true, no_bench: true, ..Default::default() }).expect("BOM");
        let wires = report
            .harness_cut_list
            .iter()
            .flat_map(|h| h.conductors.iter().map(move |c| (c.name.as_deref().unwrap(), c.cut_length_mm, h.color.as_deref(), c.incomplete.as_deref())));
        assert_eq!(wires.collect::<Vec<_>>(), [("a", 160.0, Some("#C42A1E"), None), ("b", 90.0, Some("#1E2AC4"), None)]);
    }

    /// Unions that share their parts, each of the two before it, are walked once each and not once for every way to them.
    #[test]
    fn a_cable_among_unions_that_share_their_parts_is_found_once() {
        let mut g = Graph::new();
        let [x, y] = [ink::graph::Var::X, ink::graph::Var::Y].map(|v| g.var(v));
        let cable = g.tag("routed-cable", x);
        let (mut a, mut b) = (cable, g.tag("jacket", cable));
        for k in 0..60 {
            let named = g.tag(&format!("u{k}"), b);
            (a, b) = (b, g.min(a, named));
        }
        assert_eq!(routed_in(&g, b), (vec![x], true));
        let with = g.min(b, y);
        assert_eq!(routed_in(&g, with), (vec![x], false));
    }

    /// A wire that runs on through a drag chain, drawn in stretches on parts that move apart, is one wire on the bill,
    /// as long as all of it, the length in the chain with it.
    #[test]
    fn stretches_of_a_wire_are_one_wire_with_what_lies_in_the_chain() {
        let dir = std::env::temp_dir().join(format!("ink-bom-stretches-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("wired.ink");
        std::fs::write(
            &file,
            r##"(import "std")
(fn end (name x y exit) (terminal name (axes (origin x y 12) (x 0 1 0) (z exit 0 0)) 4))
(def still (settle-wires (vec
  (loose-wire (end "board 1" 0 0 1) (end "" 80 0 -1) (fep-wire 24) (length 100) (called "still-1") (coloured "#C42A1E") (stretch-of "head-1" 1 3))
  (loose-wire (end "board 2" 0 8 1) (end "fan 2" 80 8 -1) (fep-wire 24) (length 90) (called "fan"))) inf))
(def head (settle-wires (vec (loose-wire (end "" 0 40 1) (end "head 1" 80 40 -1) (fep-wire 24) (length 120) (called "head-1") (coloured "#C42A1E") (stretch-of "head-1" 3 3) (also 412 "through the x chain"))) inf))
(def rod (rod-x 0.6 0 50 80 12))
(body hand (shape rod) (attr description "wire, 24 AWG") (attr color "#c42a1e") (attr cut-length-mm 50) (attr stretch-of (vec "head-1" 2 3)))
(assembly root (harness still still) (harness head head) (instance hand hand))
(def cuts (cut-lengths head))
"##,
        )
        .unwrap();
        let report = crate::extract_bom(&file, &crate::BomOptions { skip_volume: true, no_bench: true, ..Default::default() }).expect("BOM");
        let wires: Vec<_> = report.harness_cut_list.iter().flat_map(|h| &h.conductors).collect();
        let lines: Vec<_> = wires.iter().map(|c| (c.name.as_deref().unwrap(), c.cut_length_mm, c.from.as_deref(), c.to.as_deref())).collect();
        assert_eq!(lines, [("head-1", 682.0, Some("board 1"), Some("head 1")), ("fan", 90.0, Some("board 2"), Some("fan 2"))]);
        assert_eq!(wires[0].also.as_deref(), Some("412.0 mm through the x chain"));
        let summary = report.summary.harness_summary.as_ref().unwrap();
        assert_eq!((summary.total_conductors, summary.total_wire_spool_mm), (2, 772.0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
