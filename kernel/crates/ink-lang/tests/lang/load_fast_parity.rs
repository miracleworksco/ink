//! A load made faster makes the nodes it made before: a cold load that parses its sources,
//! solves its polygons, reads its families' indexes and outlines its glyphs ahead from the
//! last load's hints, and the rewrites and polygon lowerings a load keeps, change no node,
//! name or message.
use ink_lang::{Doc, Registry};
use std::path::{Path, PathBuf};
use std::process::Command;

static CORE: Registry = Registry::new(&[]);

/// Drafted and flat polygons, one drawn twice, and one body placed twice at one frame
/// (its rewrite kept) and once elsewhere, by an assembly built at two arguments.
fn model(w: f64) -> String {
    format!(
        "(import \"std\")
(param w {w})
(def drafted (polygon (vec (vec -5 -2) (vec 5 -2 0 1) (vec 5 2) (vec -5 2 0.3)) (vec 4 2 4 2) 0 w))
(def rounded (polygon (vec (vec 0 0) (vec 3 0 0 0.5) (vec 3 2) (vec 0 2))))
(def again (polygon (vec (vec 0 0) (vec 3 0 0 0.5) (vec 3 2) (vec 0 2))))
(body plate (shape (max (min drafted rounded again) (- z w))))
(assembly (pair (gap 2))
  (instance a plate (at (move 0 0 1)))
  (instance b plate (at (move 0 0 1) (rot-z 90)))
  (instance c plate (at (move gap 0 0))))
(assembly root (instance p (pair 3)) (instance q (pair 3)) (instance r (pair 5)))
"
    )
}

/// Everything a load makes, in the order it made it.
fn made(path: &Path) -> String {
    match Doc::load_file_in(&CORE, path, &[]) {
        Ok(d) => {
            let bodies: Vec<_> = d.bodies.iter().map(|b| (&b.name, b.shape)).collect();
            let instances: Vec<_> = d.assemblies.iter().flat_map(|a| a.instances.iter().map(move |i| (&a.name, &i.name, &i.child, i.at))).collect();
            let params: Vec<_> = d.params.iter().map(|p| (&p.name, p.default)).collect();
            format!("loaded {} bodies\n{:?}\n{bodies:?}\n{instances:?}\n{params:?}\n{:?}\n{:x}", d.bodies.len(), d.g.nodes, d.load_warnings, d.sources())
        }
        Err(e) => format!("{e:?}"),
    }
}

/// Run by `a_cold_load`, in a process of its own: what its file loads to, and that a
/// second (warm) load in the same process produces the exact same nodes.
#[test]
fn cold_load_child() {
    let Some(path) = std::env::var_os("INK_PARITY_LOAD") else { return };
    let first = made(Path::new(&path));
    assert_eq!(made(Path::new(&path)), first, "warm load in the same process makes the same nodes");
    println!("MADE<{first}>MADE");
}

fn a_cold_load(path: &Path, cache: Option<&Path>) -> String {
    cold_load_in(path, cache, None)
}

fn cold_load_in(path: &Path, cache: Option<&Path>, project: Option<&Path>) -> String {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["load_fast_parity::cold_load_child", "--exact", "--nocapture", "--test-threads=1"]).env("INK_PARITY_LOAD", path).env_remove("INK_NO_CACHE");
    if let Some(root) = project {
        c.current_dir(root).env("INK_PROJECT_PREFETCH", "1");
    }
    match cache {
        Some(dir) => c.env("XDG_CACHE_HOME", dir),
        None => c.env("INK_NO_CACHE", "1"),
    };
    let out = c.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let made = text.split_once("MADE<").and_then(|(_, r)| r.split_once(">MADE")).map(|(m, _)| m.to_string());
    made.unwrap_or_else(|| panic!("no load: {text}{}", String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn the_same_project_in_a_new_sandbox_keeps_one_unchanged_hint() {
    let dir = scratch("project");
    let cache = dir.join("cache");
    let load = |name: &str| {
        let root = dir.join(name);
        std::fs::create_dir(&root).unwrap();
        let file = root.join("main.ink");
        std::fs::write(&file, "(import \"part.ink\" as p)\n(assembly root (instance a p.root))").unwrap();
        std::fs::write(root.join("part.ink"), model(10.0)).unwrap();
        let plain = a_cold_load(&file, None);
        assert!(plain.starts_with("loaded"), "{plain}");
        assert_eq!(cold_load_in(&file, Some(&cache), Some(&root)), plain);
        let h = hints(&cache); // Also checks there is exactly one entry.
        std::fs::remove_dir_all(root).unwrap();
        h
    };
    assert_eq!(load("100000"), load("100001"));
    std::fs::remove_dir_all(dir).unwrap();
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ink-load-fast-parity-{name}-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_cold_load_from_hints_makes_what_one_without_makes() {
    let dir = scratch("hints");
    let (file, cache) = (dir.join("m.ink"), dir.join("cache"));
    std::fs::write(&file, model(10.0)).unwrap();
    let plain = a_cold_load(&file, None);
    assert!(plain.starts_with("loaded 1 bodies"), "{plain}");
    assert_eq!(a_cold_load(&file, Some(&cache)), plain, "the first cold load, which leaves hints");
    let hints = std::fs::read_dir(cache.join("ink/load-hints")).map_or(0, |d| d.count());
    assert_eq!(hints, 1, "a load leaves its hints for the next");
    assert_eq!(a_cold_load(&file, Some(&cache)), plain, "a cold load solving ahead from them");
    // Edited, its old hints solve polygons it no longer has, and miss the one it does.
    std::fs::write(&file, model(12.0)).unwrap();
    assert_eq!(a_cold_load(&file, Some(&cache)), a_cold_load(&file, None), "edited, from the old hints");
    _ = std::fs::remove_dir_all(&dir);
}

/// The hints the one load of `cache` left (`profile::prefetch`), as JSON.
fn hints(cache: &Path) -> serde_json::Value {
    let mut files = std::fs::read_dir(cache.join("ink/load-hints")).unwrap().map(|f| f.unwrap().path());
    let (file, None) = (files.next().unwrap(), files.next()) else { panic!("one file's hints") };
    let bytes = std::fs::read(file).unwrap();
    serde_json::from_slice(&miniz_oxide::inflate::decompress_to_vec(&bytes[16..]).unwrap()).unwrap()
}

/// A part whose label is set in a vendored font, imported by a model that sets more.
fn label(text: &str) -> String {
    format!(
        "(import \"std\")\n(def face (font \"sans\"))\n(def run (glyph-run face \"{text}\"))\n\
         (body tag (shape (max (reduce min (map (lambda (g) (nth g 0)) (nth (nth run 0) 0))) (- (abs z) 1))))\n"
    )
}

#[test]
fn sources_and_glyphs_made_ahead_are_what_a_load_makes_of_what_it_reads() {
    let dir = scratch("ahead");
    let (file, part, cache) = (dir.join("m.ink"), dir.join("part.ink"), dir.join("cache"));
    std::fs::write(&part, label("Ink")).unwrap();
    std::fs::write(&file, "(import \"std\")\n(import \"part.ink\" as p)\n(def more (glyph-run p.face \"AB\"))\n(assembly root (instance t p.tag))\n").unwrap();
    let plain = a_cold_load(&file, None);
    assert!(plain.starts_with("loaded 1 bodies"), "{plain}");
    assert_eq!(a_cold_load(&file, Some(&cache)), plain, "the first cold load, which leaves hints");
    let h = hints(&cache);
    let sources: Vec<&str> = h["sources"].as_array().unwrap().iter().filter_map(|s| s.as_str()).collect();
    assert!(sources.iter().any(|s| s.ends_with("part.ink")), "the import is parsed ahead: {sources:?}");
    let glyphs = h["glyphs"].as_array().unwrap();
    assert!(glyphs.len() >= 5 && glyphs.iter().all(|g| g["font"] == "sans"), "each glyph set is outlined ahead: {glyphs:?}");
    assert_eq!(a_cold_load(&file, Some(&cache)), plain, "a cold load parsing and outlining ahead from them");
    // The import edited at its length and time: parsed ahead, it is what its new bytes parse to.
    let at = std::fs::metadata(&part).unwrap().modified().unwrap();
    std::fs::write(&part, label("Inq")).unwrap();
    std::fs::File::options().write(true).open(&part).unwrap().set_modified(at).unwrap();
    let edited = a_cold_load(&file, None);
    assert_ne!(edited, plain, "another glyph is another shape");
    assert_eq!(a_cold_load(&file, Some(&cache)), edited, "edited, from the old hints");
    _ = std::fs::remove_dir_all(&dir);
}
