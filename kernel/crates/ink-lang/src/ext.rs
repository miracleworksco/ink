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

#[derive(Clone, Debug)]
pub struct UncheckedClaim {
    pub name: String,
    pub file: Arc<str>,
    pub line: u32,
    pub reason: &'static str,
    pub claim: &'static str,
    pub declared_at: Option<String>,
}

impl Doc {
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
        if !self.dropped_limits.is_empty()
            && let Some(root) = self.assembly("root")
        {
            self.placed_optional_limits(root, "root", &mut claims);
        }
        for package in self.registry.packages {
            claims.extend(package.unchecked_claims(self)?);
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
