//! Reading subsystems, part names and ids from the kernel's instance paths.

use std::collections::HashSet;
use std::path::Path;

use super::{Assembly, Part, SubsystemInfo, Undrawn, WHOLE, title_case};

impl Assembly {
    pub fn set_undrawn(&mut self, paths: &[String]) {
        if paths.is_empty() && self.undrawn.is_empty() {
            return;
        }
        let undrawn_words: Vec<Vec<&str>> = paths.iter().map(|p| words_of(p)).collect();
        let (shared, nested, rebuilt, prefix) = {
            let drawn: Vec<Vec<&str>> = self.parts.iter().map(|p| words_of(&p.path)).collect();
            let mut shared = shared_words(&drawn);
            let mut nested = drawn.iter().any(|w| w.len() > shared + 1);
            let mut rebuilt = false;
            if !drawn.is_empty() && !undrawn_words.is_empty() {
                let root = drawn[0].first().copied();
                let deep_undrawn: Vec<Vec<&str>> = undrawn_words.iter().filter(|w| w.len() > 2 && w.first().copied() == root).cloned().collect();
                let combined: Option<Vec<Vec<&str>>> = if !deep_undrawn.is_empty() {
                    Some(drawn.iter().cloned().chain(deep_undrawn).collect())
                } else if !nested {
                    Some(drawn.iter().cloned().chain(undrawn_words.iter().cloned()).collect())
                } else {
                    None
                };
                if let Some(combined) = combined {
                    let s = shared_words(&combined);
                    let n = combined.iter().any(|w| w.len() > s + 1);
                    if n && (s != shared || n != nested) {
                        shared = s;
                        nested = n;
                        rebuilt = true;
                    }
                }
            }
            let prefix: Option<Vec<String>> = drawn.first().map(|f| f[..shared].iter().map(|s| (*s).to_owned()).collect());
            (shared, nested, rebuilt, prefix)
        };
        if rebuilt || !self.undrawn.is_empty() {
            for part in &mut self.parts {
                let w = words_of(&part.path);
                part.subsystem = if nested && w.len() > shared + 1 { w[shared].to_owned() } else { WHOLE.to_owned() };
            }
            self.subsystems.clear();
            for part in &self.parts {
                if !self.subsystems.iter().any(|s| s.id == part.subsystem) {
                    let title = if part.subsystem == WHOLE { if nested { "Other parts".into() } else { self.name.clone() } } else { title_case(&part.subsystem) };
                    self.subsystems.push(SubsystemInfo { id: part.subsystem.clone(), name: title });
                }
            }
        }
        let subsystem = |w: &[&str]| {
            let under = prefix.as_ref().is_some_and(|f| w.len() > shared && w[..shared].iter().zip(f).all(|(a, b)| a == b));
            match (nested, under) {
                (false, _) => WHOLE.to_owned(),
                (true, true) if w.len() > shared + 1 => w[shared].to_owned(),
                (true, true) => WHOLE.to_owned(),
                (true, false) => String::new(),
            }
        };
        self.undrawn = paths
            .iter()
            .zip(&undrawn_words)
            .map(|(path, w)| Undrawn {
                path: path.clone(),
                subsystem: subsystem(w),
                product: self.parts.iter().find_map(|q| q.product.as_ref().filter(|pr| pr.undrawn.contains(path)).map(|pr| pr.id.clone())),
            })
            .collect();
        if nested {
            for u in &self.undrawn {
                if !u.subsystem.is_empty() && u.subsystem != WHOLE && !self.subsystems.iter().any(|s| s.id == u.subsystem) {
                    let info = SubsystemInfo { id: u.subsystem.clone(), name: title_case(&u.subsystem) };
                    if let Some(pos) = self.subsystems.iter().position(|s| s.id == WHOLE) {
                        self.subsystems.insert(pos, info);
                    } else {
                        self.subsystems.push(info);
                    }
                }
            }
            if let Some(i) = self.subsystems.iter().position(|s| s.id == WHOLE) {
                let top = self.subsystems.remove(i);
                self.subsystems.push(top);
            }
        }
    }
}

fn words_of(label: &str) -> Vec<&str> {
    label.split(['/', '.']).filter(|w| !w.is_empty()).collect()
}

fn shared_words(words: &[Vec<&str>]) -> usize {
    let mut k = 0;
    while words.iter().all(|w| w.len() > k + 1) && words.first().is_some_and(|f| words.iter().all(|w| w[k] == f[k])) {
        k += 1;
    }
    k
}

pub fn from_labels(file: &Path, labels: &[String], time_span: Option<(f64, f64)>) -> Assembly {
    let name = file.file_stem().map_or_else(|| file.display().to_string(), |s| s.to_string_lossy().into_owned());
    let mut words: Vec<Vec<&str>> = labels.iter().map(|l| words_of(l)).collect();
    let shared = shared_words(&words);
    for w in &mut words {
        w.drain(..shared);
    }
    let nested = words.iter().any(|w| w.len() > 1);
    let mut subsystems: Vec<SubsystemInfo> = Vec::new();
    let mut parts: Vec<Part> = Vec::new();
    let mut ids: HashSet<String> = HashSet::new();
    for (k, w) in words.iter().enumerate() {
        let (sub, rest) = match (nested, w.len()) {
            (true, n) if n > 1 => (w[0].to_string(), w[1..].join(".")),
            _ => (WHOLE.to_string(), w.join(".")),
        };
        if !subsystems.iter().any(|s| s.id == sub) {
            let title = if sub == WHOLE { if nested { "Other parts".into() } else { name.clone() } } else { title_case(&sub) };
            subsystems.push(SubsystemInfo { id: sub.clone(), name: title });
        }
        let label = if labels[k].is_empty() { format!("part {k}") } else { labels[k].clone() };
        let mut id = label.clone();
        let mut n = 2;
        while ids.contains(&id) {
            id = format!("{label}#{n}");
            n += 1;
        }
        ids.insert(id.clone());
        let rest = if rest.is_empty() { label.clone() } else { rest };
        parts.push(Part {
            id,
            path: label,
            body_name: None,
            material: None,
            density_kg_m3: None,
            sku: unnumbered(&rest).to_string(),
            name: rest,
            subsystem: sub,
            color: [0.6, 0.6, 0.6],
            group: String::new(),
            size_mm: None,
            catalog: None,
            frames: Vec::new(),
            placed_on: Vec::new(),
            product: None,
        });
    }
    if let Some(i) = subsystems.iter().position(|s| s.id == WHOLE).filter(|_| nested) {
        let top = subsystems.remove(i);
        subsystems.push(top);
    }
    Assembly {
        name,
        file: file.to_path_buf(),
        subsystems,
        parts,
        time_span: time_span.unwrap_or((0.0, 0.0)),
        bounds: None,
        sources: None,
        what: String::new(),
        undrawn: Vec::new(),
        studies: Vec::new(),
    }
}

pub fn path_prefix<'a>(paths: impl IntoIterator<Item = &'a str>, word: &str) -> Option<String> {
    if word.is_empty() {
        return None;
    }
    paths.into_iter().find_map(|path| {
        let path = super::path_of(path);
        let mut start = 0;
        for seg in path.split(['/', '.']) {
            let end = start + seg.len();
            if seg == word {
                return Some(path[..end].to_string());
            }
            start = end + 1;
        }
        None
    })
}

pub(super) fn unnumbered(name: &str) -> &str {
    let t = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if t.len() == name.len() || t.is_empty() {
        return name;
    }
    t.trim_end_matches(['-', '_', '#'])
}
