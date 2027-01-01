//! Grouping placed parts into BOM sections, lines and names.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::{Assembly, CatalogPart, FASTENERS, PlacedPart, from_labels, title_case};

struct Group<'a> {
    sec: String,
    members: Vec<usize>,
    names: Vec<Vec<String>>,
    product: Option<&'a CatalogPart>,
}

/// Groups in drawing order. A multi-body product contributes one name per placement,
/// even when its bodies are interleaved with other products in the drawing.
fn groups<'a>(a: &Assembly, placed: &'a [PlacedPart], class: &[u32]) -> Vec<Group<'a>> {
    let words: Vec<Vec<String>> = placed.iter().map(|p| human_words(p.path.rsplit(['/', '.']).next().unwrap_or(&p.path))).collect();
    let kinds: Vec<Option<&'static str>> = placed.iter().zip(&words).map(|(p, w)| kind(w).or_else(|| parent(&p.path).and_then(|q| kind(&human_words(q))))).collect();
    let mut body_kind: HashMap<u32, &'static str> = HashMap::new();
    for (c, k) in class.iter().zip(&kinds) {
        if let Some(k) = k {
            body_kind.entry(*c).or_insert(k);
        }
    }
    let mut catalog_section: HashMap<u32, String> = HashMap::new();
    for (p, c) in placed.iter().zip(class) {
        if p.catalog.is_some() {
            catalog_section.entry(*c).or_insert_with(|| body_kind.get(c).map_or_else(|| assembly_section(&p.path), |k| (*k).to_string()));
        }
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut by_body = HashMap::new();
    let mut by_product = HashMap::new();
    for (i, (p, name)) in placed.iter().zip(words).enumerate() {
        if let Some(pr) = &p.product
            && let Some(members) = a.product_index.get(&pr.id).filter(|m| m.len() > 1)
        {
            if i != members[0] {
                continue;
            }
            let mut defs: Vec<_> = members.iter().map(|&j| local_name(&placed[j])).collect();
            defs.sort_unstable();
            let name = match pr.placed.as_deref() {
                None => human_words(p.path.rsplit('/').next().unwrap_or(&p.path)),
                Some(at) => at.rsplit_once('/').map_or_else(|| vec![a.name.clone()], |(_, last)| human_words(last)),
            };
            let k = *by_product.entry((&pr.catalog, defs)).or_insert_with(|| {
                let at = pr.placed.as_deref().unwrap_or(&p.path);
                let sec = if pr.placed.is_some() && !at.contains('/') {
                    members.iter().find_map(|&j| kinds[j]).unwrap_or("Parts").to_owned()
                } else {
                    kind(&name).or_else(|| parent(at).and_then(|q| kind(&human_words(q)))).map_or_else(|| assembly_section(at), str::to_owned)
                };
                groups.push(Group { sec, members: Vec::new(), names: Vec::new(), product: Some(&pr.catalog) });
                groups.len() - 1
            });
            groups[k].members.extend_from_slice(members);
            groups[k].names.push(name);
        } else {
            let c = &class[i];
            let sec = if p.catalog.is_some() {
                catalog_section[c].clone()
            } else {
                kinds[i].or_else(|| body_kind.get(c).copied()).map_or_else(|| assembly_section(&p.path), str::to_owned)
            };
            let k = *by_body.entry((sec.clone(), p.body)).or_insert_with(|| {
                groups.push(Group { sec, members: Vec::new(), names: Vec::new(), product: None });
                groups.len() - 1
            });
            groups[k].members.push(i);
            groups[k].names.push(name);
        }
    }
    groups
}

pub fn from_placed_parts(file: &Path, mut placed: Vec<PlacedPart>, time_span: Option<(f64, f64)>) -> Assembly {
    let paths: Vec<String> = placed.iter().map(|p| p.path.clone()).collect();
    let mut a = from_labels(file, &paths, time_span);
    for (i, p) in placed.iter().enumerate() {
        if let Some(pr) = &p.product {
            a.product_index.entry(pr.id.clone()).or_default().push(i);
        }
    }
    let mut class_of: HashMap<(&CatalogPart, Result<&str, u32>), u32> = HashMap::new();
    let class: Vec<u32> = placed
        .iter()
        .map(|p| match &p.catalog {
            Some(c) => *class_of.entry((c, local_name(p))).or_insert(p.body),
            None => p.body,
        })
        .collect();
    let size = |p: &PlacedPart| {
        if p.local_size.iter().any(|&v| v > 0.0) { p.local_size } else { [p.hi[0] - p.lo[0], p.hi[1] - p.lo[1], p.hi[2] - p.lo[2]] }
    };
    let clean_mat = |p: &PlacedPart| p.material.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let clean_dens = |p: &PlacedPart| p.density_kg_m3.filter(|d| d.is_finite() && *d >= 0.0).map(|d| if d == 0.0 { 0.0 } else { d });
    struct BomGroup {
        sec: String,
        name: String,
        dims: [f32; 3],
        material: Option<String>,
        density: Option<f64>,
        catalog: Option<CatalogPart>,
        members: Vec<usize>,
        products: bool,
    }
    let mut lines: Vec<BomGroup> = Vec::new();
    let mut named: HashMap<(String, String), Vec<usize>> = HashMap::new();
    let mut alike: HashMap<(String, Result<u32, String>), Vec<usize>> = HashMap::new();
    for Group { sec, members, names, product } in groups(&a, &placed, &class) {
        let name = shared_name(&names, &sec);
        if let Some(catalog) = product {
            lines.push(BomGroup { sec, name, dims: [0.0; 3], material: None, density: None, catalog: Some(catalog.clone()), members, products: true });
            continue;
        }
        let rep = &placed[members[0]];
        let mut dims = size(rep);
        dims.sort_by(f32::total_cmp);
        let mat = clean_mat(rep);
        let dens = clean_dens(rep);
        let what = if rep.catalog.is_some() { Ok(class[members[0]]) } else { Err(name.clone()) };
        let same = alike.entry((sec.clone(), what)).or_default();
        let twin = same.iter().copied().find(|&k| {
            lines[k].material == mat && same_density(lines[k].density, dens) && lines[k].dims.iter().zip(&dims).all(|(a, b)| (a - b).abs() <= 1.5f32.max(0.05 * a.max(*b)))
        });
        match twin {
            Some(k) => lines[k].members.extend(members),
            None => {
                same.push(lines.len());
                named.entry((sec.clone(), name.clone())).or_default().push(lines.len());
                lines.push(BomGroup { sec, name, dims, material: mat, density: dens, catalog: rep.catalog.clone(), members, products: false });
            }
        }
    }
    let shown: Vec<String> = lines
        .iter()
        .map(|g| {
            if g.products {
                return g.name.clone();
            }
            let group_ks = named.get(&(g.sec.clone(), g.name.clone()));
            let alike_same_meta = group_ks
                .map_or(1, |ks| ks.iter().filter(|&&k| lines[k].material == g.material && same_density(lines[k].density, g.density) && lines[k].catalog == g.catalog).count());
            let my_len = g.dims[2].round() as i64;
            let differs_in_length = group_ks.is_some_and(|ks| ks.iter().any(|&k| lines[k].dims[2].round() as i64 != my_len));
            if alike_same_meta > 1 || differs_in_length { format!("{} · {:.0} mm", g.name, g.dims[2]) } else { g.name.clone() }
        })
        .collect();
    let mut bounds: Option<([f32; 3], [f32; 3])> = None;
    let mut undrawn: Vec<String> = Vec::new();
    let mut undrawn_seen: HashSet<String> = HashSet::new();
    for p in &placed {
        if p.lo.iter().chain(&p.hi).all(|v| v.is_finite()) && (0..3).all(|k| p.lo[k] <= p.hi[k]) {
            bounds = Some(match bounds {
                None => (p.lo, p.hi),
                Some((lo, hi)) => (std::array::from_fn(|k| lo[k].min(p.lo[k])), std::array::from_fn(|k| hi[k].max(p.hi[k]))),
            });
        }
        if let Some(pr) = &p.product {
            for u in &pr.undrawn {
                if undrawn_seen.insert(u.clone()) {
                    undrawn.push(u.clone());
                }
            }
        }
    }
    for (k, g) in lines.iter().enumerate() {
        let sku = format!("{}/{k}", g.sec);
        for &i in &g.members {
            let (part, p) = (&mut a.parts[i], &mut placed[i]);
            part.name = shown[k].clone();
            part.body_name = p.body_name.take();
            part.material = clean_mat(p);
            part.density_kg_m3 = clean_dens(p);
            part.sku = sku.clone();
            part.group = g.sec.clone();
            part.color = p.color;
            part.catalog = p.catalog.take();
            part.frames = std::mem::take(&mut p.frames);
            part.placed_on = std::mem::take(&mut p.placed_on);
            part.guess = p.guess.take();
            part.product = p.product.take();
            let s = size(p);
            part.size_mm = s.iter().any(|v| *v > 0.0).then_some(s);
        }
    }
    a.bounds = bounds;
    a.set_undrawn(&undrawn);
    a
}

/// Equal to twelve digits: a unit conversion's last bits split no line of the parts list.
fn same_density(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x == y || format!("{x:.11e}") == format!("{y:.11e}"),
        _ => false,
    }
}

fn kind(words: &[String]) -> Option<&'static str> {
    const KINDS: &[(&str, &[&str])] = &[
        (FASTENERS, &["screw", "bolt", "nut", "washer", "grub", "insert", "rivet", "standoff", "tnut"]),
        ("Belts", &["belt"]),
        ("Motors", &["motor", "pulley", "stepper"]),
        ("Idlers", &["bearing", "axle", "spacer", "idler", "wheel"]),
        ("Rails", &["rail", "carriage"]),
    ];
    KINDS.iter().find(|(_, list)| words.iter().any(|w| list.contains(&w.as_str()))).map(|(k, _)| *k)
}

fn local_name(p: &PlacedPart) -> Result<&str, u32> {
    p.def_key.as_deref().or_else(|| p.body_name.as_deref().map(|n| n.rsplit('.').next().unwrap_or(n))).ok_or(p.body)
}

fn parent(path: &str) -> Option<&str> {
    let segs: Vec<&str> = path.split(['/', '.']).filter(|w| !w.is_empty()).collect();
    (segs.len() >= 3).then(|| segs[segs.len() - 2])
}

fn assembly_section(path: &str) -> String {
    let segs: Vec<&str> = path.split(['/', '.']).filter(|w| !w.is_empty()).collect();
    match segs.len() {
        n if n >= 3 => match human_words(segs[n - 2]).as_slice() {
            [w] if ["fixed", "static", "base", "chassis"].contains(&w.as_str()) => "Frame".into(),
            w => sentence(w),
        },
        2 if segs[0] != "root" => sentence(&human_words(segs[0])),
        _ => "Parts".into(),
    }
}

fn human_words(name: &str) -> Vec<String> {
    const TAGS: &[&str] = &["lr", "rr", "rf", "lf", "l", "r", "a", "b", "left", "right", "low", "high", "top", "bottom", "start", "end", "fl", "fr", "bl", "br"];
    let words: Vec<String> = name
        .split(['-', '_', ' ', '#'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let t = w.trim_end_matches(|c: char| c.is_ascii_digit());
            let t = if t.is_empty() { w } else { t };
            let mut cs = t.chars();
            match (cs.next_back(), cs.as_str()) {
                (Some(c), rest) if c.is_ascii_uppercase() && rest.len() > 1 && rest.chars().all(|c| c.is_ascii_lowercase()) => rest.to_string(),
                _ => t.to_string(),
            }
            .to_lowercase()
        })
        .collect();
    let kept: Vec<String> = words.iter().filter(|w| !TAGS.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit())).cloned().collect();
    if kept.is_empty() { words } else { kept }
}

fn sentence(words: &[String]) -> String {
    title_case(&words.join(" "))
}

fn shared_name(members: &[Vec<String>], section: &str) -> String {
    let first = &members[0];
    let common: Vec<String> = first.iter().filter(|w| members.iter().all(|m| m.contains(w))).cloned().collect();
    if !common.is_empty() {
        return sentence(&common);
    }
    if let Some(w) = first.iter().find(|w| kind(std::slice::from_ref(w)) == Some(section)) {
        return sentence(std::slice::from_ref(w));
    }
    let mut names: Vec<String> = Vec::new();
    for m in members {
        let n = m.join(" ");
        if !names.contains(&n) {
            names.push(n);
        }
    }
    if names.len() <= 3 { title_case(&names.join(" / ")) } else { sentence(first) }
}
