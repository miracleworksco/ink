//! The `.ink` models a project holds, and the examples Ink ships.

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

fn readme_title(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().and_then(|r| r.lines().next().and_then(|l| l.strip_prefix("# ")).map(|t| t.trim().to_string())).filter(|t| !t.is_empty())
}

fn folder_entries<'a>(dir: &'a Path, folder: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
    ["demo", folder, "main"].into_iter().chain(folder.split('-')).map(|n| dir.join(format!("{n}.ink")))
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
    use std::io::{BufRead, BufReader};
    let Ok(file) = std::fs::File::open(path) else { return false };
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return false,
            Ok(_) => {
                if line.contains("(assembly ") || line.contains("(assembly\n") {
                    return true;
                }
            }
            Err(_) => return false,
        }
    }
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
            let path = folder_entries(&f, &folder).find(|p| p.is_file())?;
            let name = readme_title(&f.join("README.md")).unwrap_or(folder);
            Some(CatalogModel { name, path })
        })
        .collect()
}

/// Lists `.ink` models living strictly inside `project_dir` (top-level `.ink` files and shallow
/// subfolder entry files, skipping hidden/build/vendor/generated directories).
/// Never walks upward to parent directories or falls back to repo-level examples.
pub fn list_project_models(project_dir: &Path) -> Vec<CatalogModel> {
    try_list_project_models(project_dir).unwrap_or_default()
}

/// Like `list_project_models`, but report failure to open the project to callers switching projects.
pub fn try_list_project_models(project_dir: &Path) -> std::io::Result<Vec<CatalogModel>> {
    let root = project_dir.canonicalize()?;
    // Resolve before choosing entry files or reading content. Keep the visible path for the
    // catalog (including .ink aliases), and use the target for reads and deduplication.
    let resolve = |path: &Path| path.canonicalize().ok().filter(|p| p != &root && p.starts_with(&root));
    let file_target = |path: &Path| resolve(path).filter(|p| p.is_file());
    let title = |dir: &Path| readme_title(&file_target(&dir.join("README.md"))?);
    let mut top_files = Vec::new();
    let mut subdirs = Vec::new();
    for entry in std::fs::read_dir(&root)? {
        let entry = entry?;
        let path = project_dir.join(entry.file_name());
        let Some(name) = path.file_name().and_then(OsStr::to_str) else { continue };
        if is_ignored_dir(name) {
            continue;
        }
        let Some(target) = resolve(&entry.path()) else { continue };
        if path.extension().and_then(OsStr::to_str) == Some("ink") && target.is_file() {
            top_files.push((path, target));
        } else if target.is_dir() {
            subdirs.push((path, target));
        }
    }

    let project_folder = project_dir.file_name().and_then(OsStr::to_str);
    top_files.sort_by(|(a, _), (b, _)| {
        let sa = a.file_stem().and_then(OsStr::to_str).unwrap_or_default();
        let sb = b.file_stem().and_then(OsStr::to_str).unwrap_or_default();
        let pa = !is_primary_stem(sa, project_folder);
        let pb = !is_primary_stem(sb, project_folder);
        pa.cmp(&pb).then_with(|| sa.cmp(sb))
    });
    subdirs.sort();

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut models: Vec<CatalogModel> = Vec::new();
    let mut push_unique = |name: String, path: PathBuf, target: PathBuf| {
        if seen.insert(target) {
            models.push(CatalogModel { name, path });
        }
    };

    let only_file = top_files.len() == 1;
    for (idx, (file, target)) in top_files.into_iter().enumerate() {
        let stem = file.file_stem().and_then(OsStr::to_str).unwrap_or("model");
        let name = if idx == 0 && (only_file || is_primary_stem(stem, project_folder)) { title(&root) } else { None };
        push_unique(name.unwrap_or_else(|| stem.to_string()), file, target);
    }

    for (sub, dir) in subdirs {
        let Some(folder) = sub.file_name().and_then(OsStr::to_str) else { continue };
        if let Some((entry, target)) = folder_entries(&sub, folder).find_map(|path| file_target(&path).map(|target| (path, target))) {
            let name = title(&dir).unwrap_or_else(|| folder.to_string());
            push_unique(name, entry, target);
            continue;
        }
        let Ok(sub_entries) = std::fs::read_dir(&dir) else { continue };
        let mut sub_files: Vec<_> = sub_entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(OsStr::to_str).is_some_and(|n| !n.starts_with('.')) && p.extension().and_then(OsStr::to_str) == Some("ink"))
            .filter_map(|p| Some((sub.join(p.file_name()?), file_target(&p)?)))
            .collect();
        sub_files.sort();
        // Large subfolders without a folder-entry file (e.g. a parts library) only expose assemblies.
        if sub_files.len() > 12 {
            sub_files.retain(|(_, target)| file_looks_like_assembly(target));
        }
        for (file, target) in sub_files {
            let stem = file.file_stem().and_then(OsStr::to_str).unwrap_or("model");
            push_unique(format!("{folder}/{stem}"), file, target);
        }
    }

    Ok(models)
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
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn project_models_follow_only_links_inside_the_project() {
        use std::fs;
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("ink-app-model-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let project = root.join("bot");
        let alias = root.join("workspace");
        let outside = root.join("bot-other");
        for dir in [project.join(".sources"), project.join("arm"), project.join("wrist"), outside.clone()] {
            fs::create_dir_all(dir).unwrap();
        }
        symlink(&project, &alias).unwrap();
        for file in ["demo.ink", "top.ink", "arm.ink", "bolt.ink"] {
            fs::write(outside.join(file), "").unwrap();
        }
        fs::write(outside.join("README.md"), "# Other").unwrap();
        fs::write(project.join(".sources/main.ink"), "").unwrap();
        fs::write(project.join("design.txt"), "").unwrap();
        fs::write(project.join("arm/main.ink"), "").unwrap();
        fs::write(project.join("wrist/pin.ink"), "").unwrap();
        symlink("design.txt", project.join(".source")).unwrap();
        symlink(".source", project.join("robot.ink")).unwrap();
        symlink("design.txt", project.join("duplicate.ink")).unwrap();
        symlink("missing", project.join("broken.ink")).unwrap();
        symlink("loop.ink", project.join("loop.ink")).unwrap();
        symlink(".sources", project.join("links")).unwrap();
        symlink(&outside, project.join("other")).unwrap();
        symlink("other", project.join("chain")).unwrap();
        symlink("chain/top.ink", project.join("demo.ink")).unwrap();
        symlink(outside.join("README.md"), project.join("README.md")).unwrap();
        symlink(outside.join("arm.ink"), project.join("arm/demo.ink")).unwrap();
        symlink(outside.join("bolt.ink"), project.join("wrist/bolt.ink")).unwrap();

        let models = list_project_models(&alias);
        let entries: Vec<_> = models.iter().map(|m| (m.name.as_str(), m.path.strip_prefix(&alias).unwrap())).collect();
        assert_eq!(
            entries,
            [("robot", Path::new("robot.ink")), ("arm", Path::new("arm/main.ink")), ("links", Path::new("links/main.ink")), ("wrist/pin", Path::new("wrist/pin.ink"))]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_models_stay_strictly_inside_project_and_skip_ignored_dirs() {
        let root = std::env::temp_dir().join(format!("ink-app-project-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let empty = root.join("empty-robot");
        std::fs::create_dir_all(&empty).unwrap();

        assert!(list_project_models(&empty).is_empty(), "empty project must never leak repo demo catalog");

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
