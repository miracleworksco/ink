use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct CatalogModel {
    pub name: String,
    pub path: PathBuf,
}

const IGNORED_PROJECT_DIRS: &[&str] = &[
    "target",
    "node_modules",
    "dist",
    "build",
    "out",
    "vendor",
    "third_party",
    "__pycache__",
    "tmp",
    "cache",
    "exports",
    "artifacts",
    "custom",
    "prints",
    "sweeps",
    "renders",
    "generated",
];

fn is_ignored_dir(name: &str) -> bool {
    name.starts_with('.') || IGNORED_PROJECT_DIRS.iter().any(|ignored| ignored.eq_ignore_ascii_case(name))
}

fn readme_title(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("README.md")).ok().and_then(|r| r.lines().next().and_then(|l| l.strip_prefix("# ")).map(|t| t.trim().to_string())).filter(|t| !t.is_empty())
}

fn folder_entry_file(dir: &Path, folder: &str) -> Option<PathBuf> {
    let names = ["demo".to_string(), folder.to_string(), "main".to_string()].into_iter().chain(folder.split('-').map(str::to_string));
    names.map(|n| dir.join(format!("{n}.ink"))).find(|p| p.is_file())
}

fn canonical_or_self(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn is_primary_stem(stem: &str, folder_name: Option<&str>) -> bool {
    if matches!(stem, "demo" | "main" | "robot" | "assembly") {
        return true;
    }
    let Some(folder) = folder_name else { return false };
    stem == folder || folder.split('-').any(|part| !part.is_empty() && part == stem)
}

fn file_looks_like_assembly(path: &Path) -> bool {
    std::fs::read_to_string(path).ok().is_some_and(|text| text.contains("(assembly ") || text.contains("(assembly\n"))
}

/// Finds a `catalog/assemblies` directory strictly above one of the `near` paths.
/// Never falls back to compile-time repo paths so unrelated user projects stay isolated.
pub fn assemblies_dir(near: &[&Path]) -> Option<PathBuf> {
    near.iter().flat_map(|p| p.ancestors()).map(|a| a.join("catalog/assemblies")).find(|d| d.is_dir())
}

/// Lists built-in assembly folders inside a single examples directory (one entry file per subfolder).
pub fn list(dir: &Path) -> Vec<CatalogModel> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut folders: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    folders.sort();
    folders
        .into_iter()
        .filter_map(|f| {
            let folder = f.file_name()?.to_str()?.to_string();
            if folder.starts_with('.') {
                return None;
            }
            let path = folder_entry_file(&f, &folder)?;
            let name = readme_title(&f).unwrap_or(folder);
            Some(CatalogModel { name, path })
        })
        .collect()
}

/// Lists `.ink` models living strictly inside `project_dir` (top-level `.ink` files and shallow
/// subfolder entry files, skipping hidden/build/vendor/generated directories).
/// Never walks upward to parent directories or falls back to repo-level examples.
pub fn list_project_models(project_dir: &Path) -> Vec<CatalogModel> {
    if !project_dir.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(project_dir) else { return Vec::new() };
    let mut top_files: Vec<PathBuf> = Vec::new();
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(OsStr::to_str) else { continue };
        if name.starts_with('.') {
            continue;
        }
        if path.is_file() && path.extension().and_then(OsStr::to_str) == Some("ink") {
            top_files.push(path);
        } else if path.is_dir() && !is_ignored_dir(name) {
            subdirs.push(path);
        }
    }

    let project_folder = project_dir.file_name().and_then(OsStr::to_str);
    top_files.sort_by(|a, b| {
        let sa = a.file_stem().and_then(OsStr::to_str).unwrap_or_default();
        let sb = b.file_stem().and_then(OsStr::to_str).unwrap_or_default();
        let pa = !is_primary_stem(sa, project_folder);
        let pb = !is_primary_stem(sb, project_folder);
        pa.cmp(&pb).then_with(|| sa.cmp(sb))
    });
    subdirs.sort();

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut models: Vec<CatalogModel> = Vec::new();
    let mut push_unique = |name: String, path: PathBuf| {
        if seen.insert(canonical_or_self(&path)) {
            models.push(CatalogModel { name, path });
        }
    };

    let project_title = readme_title(project_dir);
    for (idx, file) in top_files.iter().enumerate() {
        let stem = file.file_stem().and_then(OsStr::to_str).unwrap_or("model");
        let name =
            if idx == 0 && (top_files.len() == 1 || is_primary_stem(stem, project_folder)) { project_title.clone().unwrap_or_else(|| stem.to_string()) } else { stem.to_string() };
        push_unique(name, file.clone());
    }

    for sub in subdirs {
        let Some(folder) = sub.file_name().and_then(OsStr::to_str) else { continue };
        if let Some(entry) = folder_entry_file(&sub, folder) {
            let name = readme_title(&sub).unwrap_or_else(|| folder.to_string());
            push_unique(name, entry);
            continue;
        }
        let Ok(sub_entries) = std::fs::read_dir(&sub) else { continue };
        let mut sub_files: Vec<PathBuf> = sub_entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.file_name().and_then(OsStr::to_str).is_some_and(|n| !n.starts_with('.')) && p.extension().and_then(OsStr::to_str) == Some("ink"))
            .collect();
        sub_files.sort();
        // Large subfolders without a folder-entry file (e.g. a parts library) only expose assemblies.
        if sub_files.len() > 12 {
            sub_files.retain(|p| file_looks_like_assembly(p));
        }
        for file in sub_files {
            let stem = file.file_stem().and_then(OsStr::to_str).unwrap_or("model");
            push_unique(format!("{folder}/{stem}"), file);
        }
    }

    models
}

/// Resolves built-in starter example directories separately from user project models.
fn examples_dirs_with_env(near: &[&Path], ink_examples_dir: Option<&OsStr>, ink_path: Option<&OsStr>) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = ink_examples_dir.into_iter().flat_map(std::env::split_paths).collect();
    for p in ink_path.into_iter().flat_map(std::env::split_paths) {
        candidates.push(p.join("assemblies"));
        if let Some(parent) = p.parent() {
            candidates.extend([parent.join("assemblies"), parent.join("electronics/examples")]);
        }
    }
    let exe = std::env::current_exe().ok();
    let exe_ancestors = exe.as_deref().and_then(Path::parent).into_iter().flat_map(|d| d.ancestors().take(4));
    for anc in near.iter().flat_map(|base| base.ancestors()).chain(exe_ancestors) {
        candidates.extend([anc.join("catalog/assemblies"), anc.join("electronics/examples")]);
    }
    let dirs = existing_dirs(candidates);
    if !dirs.is_empty() {
        return dirs;
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    existing_dirs([repo.join("catalog/assemblies"), repo.join("electronics/examples")])
}

/// The candidates that are directories, the first of each (by canonical path) kept.
fn existing_dirs(candidates: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    candidates.into_iter().filter(|p| p.is_dir() && seen.insert(canonical_or_self(p))).collect()
}

/// Lists built-in starter examples resolved from `INK_EXAMPLES_DIR`, `INK_PATH`, or bundled catalog
/// assemblies, deduplicated by canonical path.
pub fn list_examples(near: &[&Path]) -> Vec<CatalogModel> {
    let examples_env = std::env::var_os("INK_EXAMPLES_DIR");
    let ink_path_env = std::env::var_os("INK_PATH");
    list_examples_with_env(near, examples_env.as_deref(), ink_path_env.as_deref())
}

pub fn list_examples_with_env(near: &[&Path], ink_examples_dir: Option<&OsStr>, ink_path: Option<&OsStr>) -> Vec<CatalogModel> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut models: Vec<CatalogModel> = Vec::new();
    for dir in examples_dirs_with_env(near, ink_examples_dir, ink_path) {
        for m in list(&dir) {
            if seen.insert(canonical_or_self(&m.path)) {
                models.push(m);
            }
        }
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_model_a_folder_named_by_its_readme() {
        let root = std::env::temp_dir().join(format!("ink-app-catalog-{}", std::process::id()));
        let dir = root.join("catalog/assemblies");
        let file = |p: &str, text: &str| {
            let p = dir.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        file("corexy/corexy.ink", "");
        file("corexy/demo.ink", "");
        file("corexy/README.md", "# CoreXY gantry\n\nMore.");
        file("robot-arm/arm.ink", "");
        file("robot-arm/links.ink", "");
        file("notes/plan.ink", "");
        let models = list(&dir);
        let paths: Vec<_> = models.iter().map(|m| m.path.strip_prefix(&dir).unwrap().to_path_buf()).collect();
        assert_eq!(paths, [PathBuf::from("corexy/demo.ink"), PathBuf::from("robot-arm/arm.ink")], "demo first; a word of the folder; none: left out");
        assert_eq!((models[0].name.as_str(), models[1].name.as_str()), ("CoreXY gantry", "robot-arm"));
        assert_eq!(assemblies_dir(&[&dir.join("corexy/demo.ink")]), Some(dir.clone()), "found above the model");
        assert_eq!(assemblies_dir(&[Path::new("/"), &dir.join("robot-arm")]), Some(dir.clone()), "found above the second place");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_models_stay_strictly_inside_project_and_skip_ignored_dirs() {
        let root = std::env::temp_dir().join(format!("ink-app-project-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let empty = root.join("empty-robot");
        std::fs::create_dir_all(&empty).unwrap();

        assert!(list_project_models(&empty).is_empty(), "empty project must never leak repo demo catalog");
        assert_eq!(assemblies_dir(&[&empty]), None, "unrelated directory must not fall back to CARGO_MANIFEST_DIR");

        let proj = root.join("frc-bot");
        let write = |rel: &str, text: &str| {
            let p = proj.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write("robot.ink", "(assembly robot)");
        write("intake.ink", "(assembly intake)");
        write("subsystems/shooter.ink", "(assembly shooter)");
        write("climber/climber.ink", "(assembly climber)");
        write("climber/helper.ink", "(body pin (shape (box 1 1 1)))");
        write("climber/README.md", "# Climber Mechanism\n");
        write(".git/ignored.ink", "");
        write(".hidden.ink", "");
        write("target/generated.ink", "");
        write("node_modules/pkg/demo.ink", "");
        write("vendor/lib/part.ink", "");
        write("custom/spacer.ink", "");

        let models = list_project_models(&proj);
        let rels: Vec<_> = models.iter().map(|m| m.path.strip_prefix(&proj).unwrap().to_path_buf()).collect();
        assert_eq!(rels, vec![PathBuf::from("robot.ink"), PathBuf::from("intake.ink"), PathBuf::from("climber/climber.ink"), PathBuf::from("subsystems/shooter.ink"),]);
        assert_eq!(models[2].name, "Climber Mechanism");
        assert_eq!(models[3].name, "subsystems/shooter");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn examples_resolve_from_explicit_env_and_ink_path_separately() {
        let root = std::env::temp_dir().join(format!("ink-app-examples-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |rel: &str, text: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write("custom-examples/gimbal/gimbal.ink", "");
        write("custom-examples/gimbal/README.md", "# Pan-tilt gimbal\n");
        write("checkout/catalog/assemblies/corexy/demo.ink", "");
        write("checkout/catalog/assemblies/corexy/README.md", "# CoreXY gantry\n");
        write("checkout/electronics/examples/bench-fan-station/bench-fan-station.ink", "");

        let empty_proj = root.join("user-proj");
        std::fs::create_dir_all(&empty_proj).unwrap();

        let from_examples_dir = list_examples_with_env(&[&empty_proj], Some(root.join("custom-examples").as_os_str()), None);
        assert_eq!(from_examples_dir.len(), 1);
        assert_eq!(from_examples_dir[0].name, "Pan-tilt gimbal");

        let from_ink_path = list_examples_with_env(&[&empty_proj], None, Some(root.join("checkout/catalog").as_os_str()));
        let names: Vec<_> = from_ink_path.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["CoreXY gantry", "bench-fan-station"]);
        assert!(list_project_models(&empty_proj).is_empty());

        std::fs::remove_dir_all(root).unwrap();
    }
}
