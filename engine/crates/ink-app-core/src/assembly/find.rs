//! Finding the parts a check or a request names.

use super::{Assembly, Found, Part, common_path};

impl Assembly {
    pub fn find(&self, name: &str) -> Option<Found> {
        let product_found = |target: &str| -> Option<Found> {
            let ids: Vec<String> = self.parts.iter().filter(|p| p.product.as_ref().is_some_and(|q| q.id == target)).map(|p| p.id.clone()).collect();
            if ids.is_empty() {
                return None;
            }
            let path = self.frame_path(&ids).or_else(|| common_path(ids.iter().filter_map(|id| self.part(id)).map(|p| p.path.as_str())))?;
            Some(Found { path, ids })
        };
        if let Some(found) = product_found(name) {
            return Some(found);
        }
        if let Some(p) = self.part(name) {
            return Some(Found { path: p.path.clone(), ids: vec![p.id.clone()] });
        }
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed != name {
            if let Some(found) = product_found(trimmed) {
                return Some(found);
            }
            if let Some(p) = self.part(trimmed) {
                return Some(Found { path: p.path.clone(), ids: vec![p.id.clone()] });
            }
        }
        let anchored = trimmed.starts_with('/');
        let name = trimmed.trim_matches(['/', ' ']);
        if name.is_empty() {
            return None;
        }
        if let Some(p) = self.part(name) {
            return Some(Found { path: p.path.clone(), ids: vec![p.id.clone()] });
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
        if let Some(path) = prefix {
            let ids: Vec<String> = self.parts.iter().filter(|p| ink_viewport::path_matches(&p.path, &path)).map(|p| p.id.clone()).collect();
            if !ids.is_empty() {
                return Some(Found { path, ids });
            }
        }
        if anchored {
            return None;
        }
        found(self.parts.iter().filter(|p| p.name == name || p.sku == name))
    }

    pub fn find_body(&self, body_name: &str) -> Option<Found> {
        let body_name = body_name.trim();
        if body_name.is_empty() {
            return None;
        }
        found(self.parts.iter().filter(|p| p.body_name.as_deref() == Some(body_name)))
    }

    pub fn find_prefixes(&self, prefixes: &[String]) -> Option<Found> {
        if prefixes.is_empty() {
            return None;
        }
        found(self.parts.iter().filter(|p| prefixes.iter().any(|pref| !pref.is_empty() && ink_viewport::path_matches(&p.path, pref))))
    }

    pub fn find_target(&self, part: &str, target: &ink_agent::checks::CheckTarget) -> Option<Found> {
        match target {
            ink_agent::checks::CheckTarget::PathOrName => self.find(part),
            ink_agent::checks::CheckTarget::Body => self.find_body(part),
            ink_agent::checks::CheckTarget::Witness { .. } => None,
            ink_agent::checks::CheckTarget::Prefixes(prefixes) => self.find_prefixes(prefixes),
        }
    }
}

/// The parts matched, at the path they share; none where nothing matched.
fn found<'a>(matched: impl Iterator<Item = &'a Part>) -> Option<Found> {
    let matched: Vec<&Part> = matched.collect();
    let path = common_path(matched.iter().map(|p| p.path.as_str()))?;
    Some(Found { path, ids: matched.into_iter().map(|p| p.id.clone()).collect() })
}
