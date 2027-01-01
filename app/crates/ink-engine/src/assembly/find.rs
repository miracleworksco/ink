//! Finding the parts a check or a request names.

use super::{Assembly, Part};

impl Assembly {
    /// The ids of the parts `name` says: a product's, a part's, else those under a path (or its
    /// end, or a word of it), else a line of the parts list. None where nothing matches.
    pub fn find(&self, name: &str) -> Option<Vec<String>> {
        let product_found = |target: &str| Some(self.product_part_ids(target)).filter(|ids| !ids.is_empty());
        let part_found = |id: &str| self.part(id).map(|p| vec![p.id.clone()]);
        if let Some(found) = product_found(name).or_else(|| part_found(name)) {
            return Some(found);
        }
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed != name
            && let Some(found) = product_found(trimmed).or_else(|| part_found(trimmed))
        {
            return Some(found);
        }
        let anchored = trimmed.starts_with('/');
        let name = trimmed.trim_matches(['/', ' ']);
        if name.is_empty() {
            return None;
        }
        if let Some(found) = part_found(name) {
            return Some(found);
        }
        let ends = |path: &str| {
            let sep = if path.contains('/') { b'/' } else { b'.' };
            path.len() > name.len() && path.ends_with(name) && path.as_bytes()[path.len() - name.len() - 1] == sep
        };
        let paths = || self.parts.iter().map(|p| p.path.as_str());
        let seg_prefix = || {
            paths().find_map(|path| {
                let sep = if path.contains('/') { '/' } else { '.' };
                let mut start = 0;
                for seg in path.split(sep) {
                    let end = start + seg.len();
                    if seg == name {
                        return Some(path[..end].to_string());
                    }
                    start = end + 1;
                }
                None
            })
        };
        let prefix = paths()
            .any(|p| ink_viewport::path_matches(p, name))
            .then(|| name.to_owned())
            .or_else(|| (!anchored).then(|| paths().find(|p| ends(p)).map(str::to_owned)).flatten())
            .or_else(|| (!anchored).then(seg_prefix).flatten());
        if let Some(found) = prefix.and_then(|path| found(self.parts.iter().filter(|p| ink_viewport::path_matches(&p.path, &path)))) {
            return Some(found);
        }
        if anchored {
            return None;
        }
        found(self.parts.iter().filter(|p| p.name == name || p.sku == name))
    }

    pub fn find_body(&self, body_name: &str) -> Option<Vec<String>> {
        let body_name = body_name.trim();
        if body_name.is_empty() {
            return None;
        }
        found(self.parts.iter().filter(|p| p.body_name.as_deref() == Some(body_name)))
    }

    pub fn find_prefixes(&self, prefixes: &[String]) -> Option<Vec<String>> {
        if prefixes.is_empty() {
            return None;
        }
        found(self.parts.iter().filter(|p| prefixes.iter().any(|pref| !pref.is_empty() && ink_viewport::path_matches(&p.path, pref))))
    }
}

/// The ids of the parts matched. None where nothing matched.
fn found<'a>(matched: impl Iterator<Item = &'a Part>) -> Option<Vec<String>> {
    Some(matched.map(|p| p.id.clone()).collect::<Vec<_>>()).filter(|ids| !ids.is_empty())
}
