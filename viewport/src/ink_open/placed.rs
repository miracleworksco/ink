//! Products in a loaded design, before pricing, packing, stock cutting or rendering.
//! Shared by the BOM and viewport. Member indices refer to the original Item slice,
//! so even duplicate labels retain their own shape, configuration and mounting.

use ink::lang::{Assembly, Body, Doc, Item, Value};
use std::collections::{BTreeMap, HashMap};

pub fn definition(b: &Body) -> String {
    b.of.clone().unwrap_or_else(|| b.name.clone())
}

type Shape = BTreeMap<String, usize>;

pub struct Piece<R> {
    pub family: String,
    pub def: String,
    pub wrapper: bool,
    pub record: Option<R>,
}

/// The display reads the loaded records. Procurement can also resolve a local
/// wrapper, a sibling JSON file, a configured SKU or a project override.
pub trait Records {
    type Record: Clone;
    type Other: Default;
    fn spec(body: &Body) -> Option<Self::Record>;
    fn same(a: &Self::Record, b: &Self::Record) -> bool;
    fn assembly(&mut self, a: &Assembly, spec: Option<Self::Record>) -> Option<Self::Record>;
    /// What a body that is no part to buy or make is: `is_reference`.
    fn reference() -> Self::Other {
        Self::Other::default()
    }
    /// What else is no part to buy or make: solder.
    fn exclude(&self, _it: &Item) -> Option<Self::Other> {
        None
    }
    /// Older board models can have a circuit beside them without electronics metadata.
    fn linked_board(_other: &Self::Other) -> bool {
        false
    }
    fn piece(&mut self, it: &Item) -> Result<Piece<Self::Record>, Self::Other>;
}

pub struct Occurrence<R> {
    /// Placed assembly, or a stable member path for a loose set.
    pub path: String,
    pub record: R,
    pub members: Vec<usize>,
    /// Absent definitions, distinct from present bodies culled by the renderer.
    pub missing: Shape,
}

pub enum Origin {
    Assembly,
    Parts { parent: String },
    Body,
}

/// Preserve the original traversal order for reports that list every piece
/// of a repeated product, even when mounting pairs interleaved bodies.
pub struct Batch<R> {
    pub origin: Origin,
    pub units: Vec<Occurrence<R>>,
    pub order: Vec<usize>,
}

/// Said of products counted from pieces that are `Batch::uneven`.
pub const UNEVEN: &str = "its loose pieces do not make full sets, and this is the fewest it can be: check how many to buy";

impl<R> Batch<R> {
    /// Whether its pieces make unlike sets, as two stators and one rotor do: they may be of more products than its units.
    pub fn uneven(&self) -> bool {
        self.units.windows(2).any(|u| u[0].missing != u[1].missing)
    }
}

pub struct Placed<R, O> {
    /// One anchor item per circuit placement, before any component expansion.
    pub boards: Vec<usize>,
    /// A definition also exposed on its own may be labelled by the renderer
    /// without changing which assembled product owns it.
    pub standalone: Vec<bool>,
    pub batches: Vec<Batch<R>>,
    pub unresolved: Vec<(usize, O)>,
}

struct Template<R> {
    shape: Shape,
    spec: Option<R>,
    /// The assemblies it places, however deep.
    of: Vec<String>,
}

/// The sets of pieces a part's file makes one product of: its assemblies, less any that shows its `root` beside another
/// of them, as a part's open and closed drawings side by side. Those are two. One made of others, as a drive is of its
/// moving pieces, is a set still, unless one of them is the `root` itself.
fn sets<C: Records>(doc: &Doc, file: u32) -> Vec<Template<C::Record>> {
    let all: Vec<(&str, Template<C::Record>)> = doc.assemblies.iter().filter(|a| a.scope().file == file).map(|a| (a.name.as_str(), template::<C>(doc, a))).collect();
    let held = |a: &Template<C::Record>, t: &Template<C::Record>| !a.shape.is_empty() && a.shape.keys().all(|d| t.shape.contains_key(d));
    let scene = |name: &str, t: &Template<C::Record>| {
        let Some((root, r)) = all.iter().find(|(n, _)| n.rsplit('.').next() == Some("root")) else { return false };
        let places = |n: &str| t.of.iter().any(|x| x == n);
        let beside = |n: &str, o: &Template<C::Record>| n != name && held(o, t) && o.shape.keys().all(|d| !r.shape.contains_key(d)) && (places(root) || !places(n));
        *root != name && held(r, t) && all.iter().any(|(n, o)| beside(n, o))
    };
    let scenes: Vec<bool> = all.iter().map(|(n, t)| scene(n, t)).collect();
    all.into_iter().zip(scenes).filter(|(_, scene)| !scene).map(|((_, t), _)| t).collect()
}

fn template<C: Records>(doc: &Doc, assembly: &Assembly) -> Template<C::Record> {
    let mut shape = Shape::new();
    let mut common: Option<Option<C::Record>> = None;
    let mut stack = vec![assembly];
    let mut of = Vec::new();
    while let Some(a) = stack.pop() {
        for i in &a.instances {
            if let Some(body) = doc.body(&i.child) {
                *shape.entry(definition(body)).or_default() += 1;
                let own = (body.scope() == assembly.scope()).then(|| C::spec(body)).flatten();
                common = Some(match common {
                    None => own,
                    Some(first) => first.filter(|r| own.as_ref().is_some_and(|s| C::same(r, s))),
                });
            } else if let Some(child) = doc.assembly(&i.child) {
                of.push(child.name.clone());
                stack.push(child);
            }
        }
    }
    // A shared spec can identify one set of distinct members. Repeated
    // members belong to separate occurrences, resolved at their own paths.
    let spec = common.flatten().filter(|_| shape.len() > 1 && shape.values().all(|&n| n == 1));
    Template { shape, spec, of }
}

struct Member<R> {
    item: usize,
    piece: Piece<R>,
}

pub fn place<C: Records>(doc: &Doc, items: &[Item], target: Option<&str>, catalog: &mut C) -> Placed<C::Record, C::Other> {
    let mut out = Placed { boards: Vec::new(), standalone: vec![false; items.len()], batches: Vec::new(), unresolved: Vec::new() };
    let mut assemblies = HashMap::new();
    let mut lookup = |name: &str, catalog: &mut C| {
        let a = doc.assembly(name)?;
        assemblies.entry(&a.name).or_insert_with(|| catalog.assembly(a, template::<C>(doc, a).spec)).clone()
    };
    let top = target.and_then(|t| lookup(t, catalog).map(|r| (t, r)));
    let mut instances: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
    let mut whole = BTreeMap::new();
    let mut loose = BTreeMap::new();
    for (k, it) in items.iter().enumerate() {
        let body = it.instance.as_ref().and_then(|(n, _)| doc.body(n));
        if is_reference(doc, &it.attrs) || body.is_some_and(|b| is_reference(doc, &b.attrs)) {
            out.unresolved.push((k, C::reference()));
            continue;
        }
        if let Some(other) = catalog.exclude(it) {
            out.unresolved.push((k, other));
            continue;
        }
        let mut at = it.links.first().and_then(|l| l.path.split('/').next());
        let mut parent = at.unwrap_or("");
        let placed = top.clone().or_else(|| {
            it.links.iter().find_map(|link| {
                let name = relative(parent, &link.path);
                at = at.and_then(|a| {
                    let a = doc.assembly(a)?;
                    instances.entry(&a.name).or_insert_with(|| a.instances.iter().map(|i| (i.name.as_str(), i.child.as_str())).collect()).get(name).copied()
                });
                if link.path != it.label {
                    parent = &link.path;
                }
                lookup(at?, catalog).map(|r| (link.path.as_str(), r))
            })
        });
        if let Some((path, record)) = placed {
            let unit = whole.entry(path).or_insert_with(|| Occurrence { path: path.to_owned(), record, members: Vec::new(), missing: Shape::new() });
            unit.members.push(k);
            continue;
        }
        match catalog.piece(it) {
            Ok(piece) => {
                let family = if piece.family.is_empty() { format!("item:{k}") } else { piece.family.clone() };
                let parent = parent_of(&it.label);
                loose.entry((parent, family)).or_insert_with(Vec::new).push(Member { item: k, piece });
            }
            Err(other) => out.unresolved.push((k, other)),
        }
    }
    for unit in whole.into_values() {
        out.batches.push(Batch { origin: Origin::Assembly, order: unit.members.clone(), units: vec![unit] });
    }
    let mut files = HashMap::new();
    let mut splits = BTreeMap::new();
    let mut local = Vec::new();
    for ((parent, family), members) in loose {
        let templates = files.entry(family.clone()).or_insert_with(|| {
            let Some(file) = family.strip_prefix("scope:").and_then(|f| f.parse::<u32>().ok()) else { return Vec::new() };
            sets::<C>(doc, file)
        });
        for m in &members {
            out.standalone[m.item] = templates.is_empty() || templates.iter().any(|t| t.shape.len() == 1 && t.shape.get(&m.piece.def) == Some(&1));
        }
        // A one-body model of the entire drive is a separate purchase.
        // Only a standalone definition also used in a multipart template
        // (such as a spinner) can fill a gap across a kinematic boundary.
        let multipart = |m: &Member<C::Record>| templates.iter().any(|t| t.shape.len() > 1 && t.shape.contains_key(&m.piece.def));
        let members = if members.iter().any(multipart) {
            let (separate, rest) = members.into_iter().partition(|m| out.standalone[m.item] && !multipart(m));
            out.partition(items, parent, separate, None);
            rest
        } else {
            members
        };
        // Keep unrelated spares local when each parent has its own
        // complete drive. A parent with only half a drive opens a pool
        // for the matching loose pieces from other parents.
        let counts = counts_of(members.iter().map(|m| m.piece.def.as_str()));
        let chosen = best(&counts, templates);
        let (split, candidate) = match chosen.map(|k| &templates[k]) {
            Some(t) if t.shape.len() > 1 => {
                let count = |d: &str| counts.get(d).copied().unwrap_or(0);
                let units = t.shape.iter().map(|(d, n)| count(d).div_ceil(*n)).max().unwrap();
                (t.shape.keys().any(|d| count(d) == 0), t.shape.iter().any(|(d, n)| count(d) < units * n))
            }
            // A single-body rotor can also have a spin template. A wrapper
            // of a known complete motor is a separate unit.
            Some(_) => (false, members.iter().any(multipart)),
            None => (false, members.iter().all(|m| m.piece.wrapper)),
        };
        if split {
            splits.entry(family).or_insert_with(Vec::new).extend(members);
        } else {
            local.push((parent, family, members, candidate, chosen));
        }
    }
    for (parent, family, members, candidate, chosen) in local {
        if candidate && let Some(pool) = splits.get_mut(&family) {
            pool.extend(members);
        } else {
            out.partition(items, parent, members, chosen.map(|k| &files[&family][k]));
        }
    }
    for (family, mut members) in splits {
        members.sort_by_key(|m| parent_of(&items[m.item].label));
        let templates = &files[&family];
        let counts = counts_of(members.iter().map(|m| m.piece.def.as_str()));
        let chosen = best(&counts, templates);
        out.partition(items, "", members, chosen.map(|k| &templates[k]));
    }
    out.boards = board_anchors::<C>(doc, items, &out.unresolved);
    out
}

/// A board can draw its connector several times. Prefer the bare board or
/// generated electronics body. In older unmarked files use the least repeated
/// definition across the circuit file. A nested bank of connectors is
/// part of that board even when it has a different immediate parent.
fn board_anchors<C: Records>(doc: &Doc, items: &[Item], other: &[(usize, C::Other)]) -> Vec<usize> {
    let mut boards = BTreeMap::new();
    for (k, resolution) in other {
        let it = &items[*k];
        let Some(body) = it.instance.as_ref().and_then(|(n, _)| doc.body(n)) else { continue };
        let marked = it.attrs.iter().chain(body.attrs.iter()).any(|(key, value)| {
            key == "electronics" || (matches!(key.as_str(), "process" | "fabrication") && matches!(value, ink::lang::Value::Str(s) if s.to_ascii_lowercase().contains("pcb")))
        });
        if marked || C::linked_board(resolution) {
            let defs = boards.entry(body.scope().file).or_insert_with(BTreeMap::new);
            defs.entry((!marked, definition(body))).or_insert_with(Vec::new).push(*k);
        }
    }
    boards.into_values().filter_map(|defs| defs.into_iter().min_by_key(|((unmarked, _), placed)| (*unmarked, placed.len())).map(|(_, indices)| indices)).flatten().collect()
}

pub fn attr_bool(doc: &Doc, attrs: &[(String, Value)], key: &str) -> Option<bool> {
    attrs.iter().find(|(k, _)| k == key).and_then(|(_, v)| match v {
        Value::Field(f, _) => doc.g.as_const(*f).filter(|x| x.is_finite()).map(|x| x != 0.0),
        Value::Str(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Some(true),
            "false" | "no" | "0" => Some(false),
            _ => None,
        },
        Value::Data(d) => d.value().as_bool(),
        _ => None,
    })
}

/// Whether a body is no part to buy or make: a context body of `(attr role "reference")`, or one of `(attr bom "false")`,
/// as a nut that comes with its lamp.
pub fn is_reference(doc: &Doc, attrs: &[(String, Value)]) -> bool {
    let text = |key: &str| {
        attrs.iter().find(|(k, _)| k == key).and_then(|(_, v)| match v {
            Value::Str(s) => Some(s.trim()),
            Value::Data(d) => d.value().as_str().map(str::trim),
            _ => None,
        })
    };
    text("role").is_some_and(|r| matches!(r.to_ascii_lowercase().as_str(), "reference" | "context" | "reference-only"))
        || attr_bool(doc, attrs, "bom") == Some(false)
        || attr_bool(doc, attrs, "context") == Some(true)
        || attr_bool(doc, attrs, "reference") == Some(true)
        || text("reference-kind").is_some_and(|t| !t.is_empty())
}

pub fn parent_of(label: &str) -> &str {
    label.rsplit_once('/').map_or("", |(p, _)| p)
}

pub fn relative<'a>(parent: &str, label: &'a str) -> &'a str {
    label.strip_prefix(parent).and_then(|s| s.strip_prefix('/')).unwrap_or(label)
}

// A template can name every definition in a large assembly. Count once per pool,
// so scoring it and checking for missing pieces do not scan the pool per name.
fn counts_of<'a>(defs: impl Iterator<Item = &'a str>) -> HashMap<&'a str, usize> {
    let mut counts = HashMap::new();
    for def in defs {
        *counts.entry(def).or_default() += 1;
    }
    counts
}

/// Most definitions in common, then the smallest matching product.
fn best<R>(counts: &HashMap<&str, usize>, templates: &[Template<R>]) -> Option<usize> {
    let mut found = std::collections::HashSet::new();
    templates
        .iter()
        .enumerate()
        .filter(|(_, t)| found.insert(&t.shape))
        .filter_map(|(k, t)| {
            let count = t.shape.keys().filter(|&d| counts.contains_key(d.as_str())).count();
            (count > 0).then_some((count, std::cmp::Reverse(t.shape.values().sum::<usize>()), k))
        })
        .max_by_key(|(n, size, _)| (*n, *size))
        .map(|(_, _, k)| k)
}

impl<R: Clone, O: Default> Placed<R, O> {
    fn partition(&mut self, items: &[Item], parent: &str, members: Vec<Member<R>>, chosen: Option<&Template<R>>) {
        if members.iter().all(|m| m.piece.record.is_none()) && chosen.is_none_or(|t| t.spec.is_none()) {
            self.unresolved.extend(members.into_iter().map(|m| (m.item, O::default())));
            return;
        }
        let mut parts = Vec::new();
        let mut wrappers = Vec::new();
        let mut order = Vec::new();
        let mut records = Vec::new();
        for Member { item, piece } in members {
            if piece.wrapper && chosen.is_some_and(|t| !t.shape.contains_key(&piece.def)) {
                wrappers.push(item);
                order.push(item);
                continue;
            }
            let single = chosen.is_none_or(|t| !t.shape.contains_key(&piece.def));
            if single {
                if let Some(record) = piece.record {
                    let unit = Occurrence { path: items[item].label.clone(), record, members: vec![item], missing: Shape::new() };
                    self.batches.push(Batch { origin: Origin::Body, order: vec![item], units: vec![unit] });
                } else {
                    self.unresolved.push((item, O::default()));
                }
            } else {
                records.push(piece.record);
                order.push(item);
                parts.push(Part { item, def: piece.def, label: &items[item].label, on: mounts(&items[item]) });
            }
        }
        if parts.is_empty() {
            return;
        }
        let template = chosen.expect("template member");
        let mut units = Vec::new();
        let mut groups = group_pieces(&parts, &template.shape);
        if groups.len() > 1 && parts.iter().any(|p| !p.on.is_empty()) {
            // A mount can span two products. If keeping every mount would
            // inflate the count, pack the same members without those ties.
            let counts = counts_of(parts.iter().map(|p| p.def.as_str()));
            let needed = template.shape.iter().map(|(d, n)| counts.get(d.as_str()).copied().unwrap_or(0).div_ceil(*n)).max().unwrap_or(0);
            if groups.len() > needed {
                for p in &mut parts {
                    p.on.clear();
                }
                groups = group_pieces(&parts, &template.shape);
            }
        }
        for ks in groups {
            let spec = template.spec.clone();
            let Some(record) = records[ks[0]].clone().or(spec) else {
                self.unresolved.extend(ks.into_iter().map(|k| (parts[k].item, O::default())));
                continue;
            };
            let mut missing = template.shape.clone();
            let mut members = Vec::new();
            for k in ks {
                let part = &parts[k];
                if let Some(count) = missing.get_mut(&part.def) {
                    *count -= 1;
                }
                members.push(part.item);
            }
            missing.retain(|_, n| *n > 0);
            let path = members.iter().map(|&i| &items[i].label).min().unwrap().clone();
            units.push(Occurrence { path, record, members, missing });
        }
        // A wrapper carrying the product's spec can stand in for an absent
        // definition without increasing the number of purchased products.
        for item in wrappers {
            let on = mounts(&items[item]);
            let unit = units
                .iter_mut()
                .min_by_key(|u| {
                    let mounted = u.members.iter().any(|&k| on.contains(&items[k].label) || mounts(&items[k]).contains(&items[item].label));
                    (!mounted, u.missing.is_empty(), std::cmp::Reverse(shared_parent(&u.path, &items[item].label)), u.members.len(), u.members[0].abs_diff(item))
                })
                .expect("wrapper beside template member");
            if unit.missing.len() == 1 {
                unit.missing.retain(|_, remaining| {
                    *remaining -= 1;
                    *remaining > 0
                });
            }
            unit.members.push(item);
        }
        if !units.is_empty() {
            self.batches.push(Batch { origin: Origin::Parts { parent: parent.to_owned() }, order, units });
        }
    }
}

struct Part<'a> {
    item: usize,
    def: String,
    on: Vec<String>,
    label: &'a str,
}

pub fn mounts(it: &Item) -> Vec<String> {
    let Some(link) = it.links.last().filter(|l| l.path == it.label) else { return vec![] };
    link.on
        .iter()
        .filter_map(|r| {
            let mut path = parent_of(&it.label);
            for _ in 0..r.up {
                if path.is_empty() {
                    return None;
                }
                path = parent_of(path);
            }
            Some(if path.is_empty() { r.path.clone() } else { format!("{path}/{}", r.path) })
        })
        .collect()
}

// Prefer the nearest common assembly over the nearest line in the file.
fn shared_parent(a: &str, b: &str) -> usize {
    parent_of(a).split('/').zip(parent_of(b).split('/')).take_while(|(a, b)| a == b).count()
}

/// First join mounted pieces while they still fit a template. Fill complete
/// products from the rarest remaining definition, then retain partial sets.
fn group_pieces(pieces: &[Part<'_>], shape: &Shape) -> Vec<Vec<usize>> {
    // If the only definition present fits once per product, even mounted
    // pieces must stay separate. Other slots in the template remain missing.
    if let Some(first) = pieces.first()
        && shape.get(&first.def) == Some(&1)
        && pieces.iter().all(|p| p.def == first.def)
    {
        return (0..pieces.len()).map(|i| vec![i]).collect();
    }
    let fits = |have: &Shape, room: &Shape| have.iter().all(|(d, n)| room.get(d).is_some_and(|r| r >= n));
    let at: HashMap<&str, usize> = pieces.iter().enumerate().map(|(i, p)| (p.label, i)).collect();
    let on: Vec<Vec<usize>> = pieces.iter().map(|p| p.on.iter().filter_map(|o| at.get(o.as_str()).copied()).collect()).collect();
    let mut depth = vec![0usize; pieces.len()];
    for _ in 0..pieces.len() {
        let mut changed = false;
        for i in 0..pieces.len() {
            let d = on[i].iter().map(|&j| depth[j] + 1).max().unwrap_or(0).min(pieces.len());
            changed |= d != depth[i];
            depth[i] = d;
        }
        if !changed {
            break;
        }
    }
    let mut edges: Vec<(usize, usize)> = on.iter().enumerate().flat_map(|(i, js)| js.iter().map(move |&j| (i, j))).collect();
    edges.sort_by_key(|&(i, j)| (std::cmp::Reverse(depth[i]), pieces[i].def == pieces[j].def));
    let mut root: Vec<usize> = (0..pieces.len()).collect();
    fn find(root: &mut [usize], i: usize) -> usize {
        let mut r = i;
        while root[r] != r {
            r = root[r];
        }
        root[i] = r;
        r
    }
    let mut held: Vec<Shape> = pieces.iter().map(|p| Shape::from([(p.def.clone(), 1)])).collect();
    // Each group fits on its own. Only definitions present in both can overflow.
    let can_join = |a: &Shape, b: &Shape| a.iter().all(|(d, n)| n + b.get(d).copied().unwrap_or(0) <= shape[d]);
    for (i, j) in edges {
        let (a, b) = (find(&mut root, i), find(&mut root, j));
        if a == b || !can_join(&held[a], &held[b]) {
            continue;
        }
        let (keep, merge) = (a.min(b), a.max(b));
        root[merge] = keep;
        for (d, n) in std::mem::take(&mut held[merge]) {
            *held[keep].entry(d).or_default() += n;
        }
    }
    // The root is the first piece in each unit, so root order is traversal order.
    let mut groups = vec![Vec::new(); pieces.len()];
    for i in 0..pieces.len() {
        groups[find(&mut root, i)].push(i);
    }
    let (units, counts): (Vec<_>, Vec<_>) = groups.into_iter().zip(held).filter(|(u, _)| !u.is_empty()).unzip();
    // Complete the closest siblings first, even if unrelated spare halves
    // precede and follow the drives in traversal order.
    let mut near = vec![0; units.len()];
    if pieces.iter().any(|p| parent_of(p.label) != parent_of(pieces[0].label)) {
        for (i, a) in units.iter().enumerate() {
            for (j, b) in units[..i].iter().enumerate() {
                if can_join(&counts[i], &counts[j]) {
                    let depth = shared_parent(pieces[a[0]].label, pieces[b[0]].label);
                    near[i] = near[i].max(depth);
                    near[j] = near[j].max(depth);
                }
            }
        }
    }
    let mut used = vec![false; units.len()];
    let mut out = Vec::new();
    while used.contains(&false) {
        let free = || (0..units.len()).filter(|&u| !used[u]);
        let left = |d: &str| free().map(|u| counts[u].get(d).copied().unwrap_or(0)).sum::<usize>();
        let seed = shape
            .keys()
            .filter_map(|d| {
                let first = free().filter(|&u| counts[u].contains_key(d)).min_by_key(|&u| std::cmp::Reverse(near[u]))?;
                Some((left(d), first))
            })
            .min()
            .expect("at least one unused member")
            .1;
        let anchor = units[seed][0];
        let mut want = shape.clone();
        let mut members = Vec::new();
        let mut next = Some(seed);
        while let Some(u) = next {
            used[u] = true;
            members.extend_from_slice(&units[u]);
            for (d, n) in &counts[u] {
                *want.get_mut(d).unwrap() -= n;
            }
            next = (0..units.len())
                .filter(|&v| !used[v] && fits(&counts[v], &want))
                .min_by_key(|&v| (std::cmp::Reverse(shared_parent(pieces[anchor].label, pieces[units[v][0]].label)), units[v][0].abs_diff(anchor), units[v][0]));
        }
        members.sort_unstable();
        out.push(members);
    }
    out.sort_by_key(|ks| ks[0]);
    out
}
