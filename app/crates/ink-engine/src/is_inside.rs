//! Whether a path stays inside the project once its symlinks are resolved.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// Whether `path` lands inside `root` once symlinks are resolved. Relative paths start at `root`;
/// absolute ones are walked from the filesystem root, so a symlinked ancestor (macOS `/var` ->
/// `/private/var`) still reaches it. Each symlink resolves before a later `..`, dangling links and
/// loops are refused, and once the walk is inside `root` it may not leave.
pub(crate) fn is_inside(root: &Path, path: &Path) -> bool {
    let Ok(root) = std::path::absolute(root).and_then(|root| root.canonicalize()) else { return false };
    if !root.is_dir() || path.as_os_str().is_empty() {
        return false;
    }
    let mut current = if path.is_absolute() { PathBuf::new() } else { root.clone() };
    for component in path.components() {
        let entered = current.starts_with(&root);
        match component {
            Component::Prefix(_) | Component::RootDir if path.is_absolute() => current.push(component),
            Component::CurDir => {}
            Component::ParentDir if current != root => {
                current.pop();
            }
            Component::Normal(name) => {
                current.push(name);
                match current.symlink_metadata() {
                    // Dangling symlinks and loops exist but fail to canonicalize.
                    Ok(_) => {
                        let Ok(resolved) = current.canonicalize() else { return false };
                        current = resolved;
                    }
                    // A missing component outside the root can never lead back into it.
                    Err(error) if error.kind() == ErrorKind::NotFound && entered => {}
                    Err(_) => return false,
                }
            }
            _ => return false,
        }
        if entered && !current.starts_with(&root) {
            return false;
        }
    }
    current.starts_with(&root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_inside_handles_dots_and_missing_paths() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        assert!(is_inside(r, r));
        assert!(is_inside(r, &r.join("a/b/../c")));
        assert!(!is_inside(r, &r.join("a/../../b")));
        assert!(is_inside(r, Path::new("./x")));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_resolved_before_parents_and_dangling_links_are_refused() {
        let dirs = tempfile::tempdir().unwrap();
        check_symlink_rules(dirs.path());
    }

    // macOS temp dirs sit under /var, a symlink to /private/var: absolute paths through it must still reach the project.
    #[cfg(unix)]
    #[test]
    fn absolute_paths_through_a_symlinked_ancestor_keep_the_symlink_rules() {
        let dirs = tempfile::tempdir().unwrap();
        std::fs::create_dir(dirs.path().join("private")).unwrap();
        std::os::unix::fs::symlink("private", dirs.path().join("var")).unwrap();
        check_symlink_rules(&dirs.path().join("var"));
    }

    #[cfg(unix)]
    fn check_symlink_rules(base: &Path) {
        use std::os::unix::fs::symlink;

        let project = base.join("proj");
        let sibling = base.join("proj-evil");
        std::fs::create_dir_all(project.join("parts/deep")).unwrap();
        std::fs::create_dir_all(sibling.join("deep")).unwrap();
        symlink(sibling.join("deep"), project.join("escape")).unwrap();
        symlink(sibling.join("missing"), project.join("dangling")).unwrap();
        symlink("loop", project.join("loop")).unwrap();
        symlink("parts/deep", project.join("inside")).unwrap();
        let alias = base.join("alias");
        symlink(&project, &alias).unwrap();

        assert!(!is_inside(&project, &sibling.join("deep/model.ink")));
        assert!(!is_inside(&project, Path::new("escape/../model.ink")));
        assert!(!is_inside(&project, Path::new("dangling")));
        assert!(!is_inside(&project, Path::new("loop/model.ink")));
        assert!(!is_inside(&project, Path::new("../proj/model.ink")));
        assert!(is_inside(&project, Path::new("inside/../../new/model.ink")));
        assert!(is_inside(&alias, &alias.join("parts/new/model.ink")));
        assert!(is_inside(&alias, &project.join("parts/new/model.ink")));
        assert!(!is_inside(&project.join("missing"), Path::new("model.ink")));
        for root in [&project, &alias] {
            assert!(is_inside(root, &project.join("inside/../../new/model.ink")));
            assert!(is_inside(root, &project.canonicalize().unwrap().join("parts/new/model.ink")));
            assert!(!is_inside(root, &project.join("escape/../model.ink")));
            assert!(!is_inside(root, &alias.join("escape/../model.ink")));
            assert!(!is_inside(root, &project.join("dangling")));
            assert!(!is_inside(root, &project.join("dangling/model.ink")));
            assert!(!is_inside(root, &project.join("loop/model.ink")));
            assert!(!is_inside(root, &project.join("../proj/model.ink")));
            assert!(!is_inside(root, &base.join("missing/../proj/model.ink")));
            assert!(!is_inside(root, &sibling.join("model.ink")));
            assert!(!is_inside(root, &base.join("proj-evil/deep/model.ink")));
        }
    }

    #[test]
    fn relative_project_roots_are_resolved_once() {
        let root = Path::new("src");
        assert!(is_inside(root, &std::path::absolute(root).unwrap().join("new.ink")));
        assert!(is_inside(root, Path::new("new.ink")));
        assert!(!is_inside(root, Path::new("../outside.ink")));
    }

    #[test]
    fn siblings_and_other_roots_are_outside() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        std::fs::create_dir_all(root.join("parts")).unwrap();
        assert!(is_inside(&root, &root.join("parts/new/deep.ink")));
        assert!(is_inside(&root, &root.join("parts/../gear.ink")));
        for outside in [root.join("../outside.ink"), dir.path().join("proj-sibling/gear.ink"), "/etc/passwd".into(), "../outside.ink".into(), "".into()] {
            assert!(!is_inside(&root, &outside), "{}", outside.display());
        }
    }
}
