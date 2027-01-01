//! Check the files selected for a portable project before its origin marker confines imports.

use super::*;
use std::collections::BTreeMap;

/// First import the snapshot would lose. Missing files and unfinished forms are ordinary edits.
/// Check every model, even when a different model in the folder would fail to load.
pub fn project_import_problem(root: &Path, files: &BTreeMap<PathBuf, String>) -> Option<String> {
    let Ok(root) = root.canonicalize() else { return Some("Could not open the project folder.".into()) };
    let root: Arc<Path> = root.into();
    let mut sources: Vec<_> = files.keys().filter(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("ink"))).rev().collect();
    let mut seen = HashSet::new();
    while let Some(source) = sources.pop() {
        if !seen.insert(source) {
            continue;
        }
        if !source.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
            return Some(format!("Invalid project path “{}”.", source.display()));
        }
        let dir = root.join(source.parent()?);
        let _dirs = ImportDirs::set(&import_dirs_for(&dir), Some(&root), &dir);
        let mut check = |op: &str, name: &str| {
            if allowed(&dir, name).is_err() {
                return Some(format!("“{name}” would be blocked. Use a path inside the project or a parts/ catalog import."));
            }
            let path = if op == "members" { dir.join(family::INDEX) } else { paths::resolve(&dir, name, false).0 };
            let path = files::flat(&path);
            if !path.starts_with(&root) && name.starts_with("parts/") && path.ancestors().any(|p| p.ends_with("parts") && is_catalog(p)) {
                return None;
            }
            let mut require = |file: &Path, model: bool| {
                let relative = file.strip_prefix(&root).ok();
                if let Some((key, _)) = relative.and_then(|p| files.get_key_value(p)) {
                    if model {
                        sources.push(key);
                    }
                    return None;
                }
                let missing = relative.and_then(Path::to_str).unwrap_or(name).replace(std::path::MAIN_SEPARATOR, "/");
                Some(format!("“{missing}” is not included in sync. Check which files are excluded or change the import “{name}”. Only supported text files can sync."))
            };
            if path.is_file() {
                return require(&path, op == "import");
            }
            let json = op == "read-json" && path.extension().is_some_and(|s| s == "json");
            let model = if json { path.with_extension("ink") } else { path };
            let member = family::member_of(&model).ok()??;
            require(&member.index, false).or_else(|| if json { None } else { require(&member.family, true) })
        };
        for form in sexp::forms(&files[source]).map_while(Result::ok) {
            if let Some((line, problem)) = inspect(&form, &mut check) {
                return Some(format!("{}:{line}: {problem}", source.display()));
            }
        }
    }
    None
}

fn inspect(form: &Sexp, check: &mut impl FnMut(&str, &str) -> Option<String>) -> Option<(u32, String)> {
    let (op, args) = form.head_args()?;
    let problem = match (op, args) {
        ("members", _) => check(op, family::INDEX),
        ("import" | "import-stl" | "read-json" | "font", [arg, ..]) => match &arg.k {
            SK::Str(s) if op == "import" && s == "std" || op == "font" && font::VENDORED.iter().any(|v| v.0 == s) => None,
            SK::Str(s) if !s.contains('$') => check(op, s),
            _ => Some(format!("Use a literal path for {op} so Ink can check what to sync.")),
        },
        _ => None,
    };
    problem.map(|m| (form.line, m)).or_else(|| form.list()?.iter().find_map(|e| inspect(e, check)))
}
