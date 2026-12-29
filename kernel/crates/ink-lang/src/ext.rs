use super::*;

mod forms;
mod outcome;
mod package;
mod solve;
#[cfg(test)]
mod tests;

pub use self::forms::*;
pub use self::outcome::*;
pub use self::package::*;
pub use self::solve::*;

pub const CORE_FORMS: &[&str] = &["import", "param", "members", "def", "fn", "body", "assembly", "require", "t-span"];

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct UncheckedClaim {
    pub name: String,
    pub file: Arc<str>,
    pub line: u32,
    pub reason: &'static str,
    pub claim: &'static str,
    pub declared_at: Option<String>,
}
}

pub const SPRING_WARNING: &str = "This file simulates springs. Positions follow the written or simulated coordinates without the extra displacement from spring deflection.";

/// Only record placements known rigid in the world ("") or under one
/// joint. Missing entries, even two missing entries, prove nothing.
#[derive(Default)]
pub struct SpringMotion {
    pub active: bool,
    pub joints: Vec<String>,
    pub frames: HashMap<String, String>,
}

impl SpringMotion {
    pub fn warning(&self) -> String {
        // Prefer placed joints in the warning. Claims may still ask about other assemblies.
        let root = self.joints.iter().any(|j| j.starts_with("root/"));
        let mut joints = self.joints.iter().filter(|j| !root || j.starts_with("root/"));
        let Some(first) = joints.next() else { return SPRING_WARNING.to_owned() };
        let more = match joints.count() {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        format!(
            "This file simulates springs. Positions follow the written or simulated coordinates and omit the give of {first}{more}. (following-error {first}) estimates it. Check the gap again with the displacement written in."
        )
    }

    pub fn fixed(&self, label: &str) -> bool {
        self.frames.get(label).is_some_and(String::is_empty)
    }

    pub fn between(&self, a: &str, b: &str) -> bool {
        !matches!((self.frames.get(a), self.frames.get(b)), (Some(p), Some(q)) if p == q)
    }
}

impl Doc {
    pub fn spring_motion(&mut self) -> Option<SpringMotion> {
        self.spring_motion_for(std::iter::empty())
    }

    pub fn spring_motion_for<'a>(&mut self, labels: impl Iterator<Item = &'a str>) -> Option<SpringMotion> {
        if !self.ext.iter().any(|e| e.head == "springs") {
            return None;
        }
        // A claim can read an unplaced import. Merely importing it does
        // not add it to the machine whose proof was requested.
        let assembly = |p: &str| p.split('/').next().filter(|t| self.assembly(t).is_some()).map(str::to_owned);
        let mut targets: std::collections::BTreeSet<_> = labels.filter_map(assembly).collect();
        if targets.is_empty() {
            targets.extend(self.default_target_name().map(str::to_owned));
        }
        targets.extend(self.claim_placements.values().flat_map(|(paths, _)| paths).filter_map(|p| assembly(p)));
        let mut out = SpringMotion::default();
        for target in targets {
            for package in self.registry.packages {
                if let Some(known) = package.spring_motion(self, &target) {
                    out.active |= known.active;
                    out.joints.extend(known.joints);
                    out.frames.extend(known.frames);
                }
            }
        }
        out.joints.sort();
        out.joints.dedup();
        out.active.then_some(out)
    }

    fn placed_optional_limits(&self, assembly: &Assembly, path: &str, claims: &mut Vec<UncheckedClaim>) {
        if let Some(entries) = self.dropped_limits.get(&assembly.name) {
            for (instance, limit) in entries {
                claims.push(UncheckedClaim { name: format!("{}:{path}/{instance}", limit.name), ..limit.clone() });
            }
        }
        for i in &assembly.instances {
            if let Some(child) = self.assembly(&i.child) {
                self.placed_optional_limits(child, &format!("{path}/{}", i.name), claims);
            }
        }
    }

    pub fn unchecked_claims(&mut self) -> R<Vec<UncheckedClaim>> {
        let mut claims = Vec::new();
        if !self.dropped_limits.is_empty() {
            for top in self.top_assemblies() {
                self.placed_optional_limits(self.assembly(top).unwrap(), top, &mut claims);
            }
        }
        for package in self.registry.packages {
            claims.extend(package.unchecked_claims(self)?);
        }
        if self.unfounded.is_some() && self.asserts.is_empty() && self.requires.is_empty() && claims.is_empty() {
            claims.push(UncheckedClaim {
                name: "requirements".into(),
                file: self.file.clone(),
                line: 1,
                reason: "a number with no value, or that may be another, chose something as the file loaded, as its warning says: a requirement of the file may not be made",
                claim: "(require ...)",
                declared_at: None,
            });
        }
        if !claims.is_empty() {
            let mut names: HashSet<&str> = self.asserts.iter().map(|a| a.name.as_str()).collect();
            for claim in &claims {
                if !names.insert(&claim.name) {
                    return Err(InkError { file: claim.file.to_string(), line: claim.line, ..InkError::msg(format!("requirement '{}' already exists", claim.name)) });
                }
            }
        }
        Ok(claims)
    }
}
