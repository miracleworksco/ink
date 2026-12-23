//! What a stranger's model may do: which files it reads, and how much it may ask of the machine.

use super::*;

fn write(at: &Path, text: &str) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

/// Loads `src` as `file`, both ways a file is loaded: whole, and to be drawn.
fn load(file: &Path, src: &str, dirs: &[PathBuf]) -> Result<Doc, String> {
    write(file, src);
    let drawn = Doc::load_drawing(&CORE, file, dirs).map_err(|e| e.message);
    let whole = Doc::load_file_importing(&CORE, file, &[], dirs).map_err(|e| e.message);
    assert_eq!(drawn.as_ref().err(), whole.as_ref().err(), "{src}");
    whole
}

/// A form that reads `path`, of each kind there is, and two imports side by side (`par_import`).
fn readers(path: &str) -> [String; 5] {
    [
        format!("(import \"{path}.ink\")"),
        format!("(import \"{path}.ink\" as a) (import \"{path}.ink\" as b)"),
        format!("(def d (read-json \"{path}.json\"))"),
        format!("(def f (font \"{path}.ttf\"))"),
        format!("(def s (import-stl \"{path}.stl\"))"),
    ]
}

#[cfg(unix)]
#[test]
fn only_a_regular_file_of_a_sensible_size_is_read() {
    let dir = Scratch::new("regular-files");
    let model = dir.join("model.ink");
    for ext in ["ink", "json", "ttf", "stl"] {
        std::fs::create_dir(dir.join(format!("folder.{ext}"))).unwrap();
        std::os::unix::fs::symlink("/dev/zero", dir.join(format!("device.{ext}"))).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(dir.join(format!("pipe.{ext}"))).status().unwrap().success());
        // Sparse: it takes no room on the disk.
        std::fs::File::create(dir.join(format!("huge.{ext}"))).unwrap().set_len(1 << 40).unwrap();
    }
    for (name, why) in [
        ("folder", "it is a directory, not a file"),
        ("device", "it is a device or a pipe, not a file"),
        ("pipe", "it is a device or a pipe, not a file"),
        ("huge", "the most Ink reads"),
    ] {
        for src in readers(name) {
            let e = load(&model, &src, &[]).err().unwrap_or_else(|| panic!("{src} loaded"));
            assert!(e.contains(why), "{src}: {e}");
        }
    }
    // A family's table is read for an import that never names it.
    std::os::unix::fs::symlink("/dev/zero", dir.join("sub-table")).unwrap();
    std::fs::create_dir(dir.join("sub")).unwrap();
    std::fs::rename(dir.join("sub-table"), dir.join("sub/families.json")).unwrap();
    assert!(load(&model, "(import \"sub/part.ink\")", &[]).is_err());
}

#[test]
fn a_published_project_reads_only_its_folder_and_the_catalog() {
    let dir = Scratch::new("published");
    let (project, catalog) = (dir.join("project"), dir.join("catalog"));
    for (at, text) in [
        ("secret.ink", "(def secret 1)"),
        ("secret.json", "{\"a\": 1}"),
        ("catalog/parts/m/part.ink", "(import \"../common.ink\")"),
        ("catalog/parts/common.ink", "(def common 2)"),
    ] {
        write(&dir.join(at), text);
    }
    for (at, text) in [("lib/a.ink", "(import \"../b.ink\") (def d (read-json \"../data.json\"))"), ("b.ink", "(def b 1)"), ("data.json", "{\"a\": 1}")] {
        write(&project.join(at), text);
    }
    let model = project.join("models/m.ink");
    let inside = "(import \"../lib/a.ink\") (import \"../models/../b.ink\" as b) (import \"parts/m/part.ink\")";
    let secret = dir.join("secret");
    let outside = ["../../secret", "../lib/../../secret", secret.to_str().unwrap(), "//host/share/x", "\\\\\\\\host\\\\share\\\\x", "C:/x"];

    // Not a published project: all of it as ever, the reads outside it too.
    load(&model, inside, std::slice::from_ref(&catalog)).unwrap();
    load(&model, "(import \"../../secret.ink\") (def d (read-json \"../../secret.json\"))", &[]).unwrap();

    write(&project.join(".ink/origin.json"), "{}");
    load(&model, inside, std::slice::from_ref(&catalog)).unwrap();
    for path in outside {
        for src in readers(path) {
            let e = load(&model, &src, std::slice::from_ref(&catalog)).err().unwrap_or_else(|| panic!("{src} loaded"));
            assert!(e.contains("a published project (.ink/origin.json) reads only"), "{src}: {e}");
        }
    }
    // Nor by way of the catalog, or of a folder above that is taken for one as it has a parts/.
    std::fs::create_dir(dir.join("parts")).unwrap();
    for (src, dirs) in [("(import \"parts/../../secret.ink\")", &catalog), ("(import \"secret.ink\")", &dir.join("."))] {
        assert!(load(&model, src, std::slice::from_ref(dirs)).is_err(), "{src}");
    }
    // Source given as text, for a file of the project.
    assert!(Doc::load_str_in(&CORE, "(import \"../../secret.ink\")", "m", &project.join("models"), &[]).is_err());
}

#[test]
fn any_file_a_model_names_is_found_as_an_import_is() {
    let dir = Scratch::new("found-as-imports");
    let (catalog, design) = (dir.join("catalog"), dir.join("elsewhere/design"));
    let table = "{\"fam\": {\"members\": {\"one\": {\"size\": 4}}}}";
    let mesh = "solid s\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid s\n";
    for (at, text) in [("record.json", "{\"size\": 3}"), ("families.json", table), ("face.ttf", "no font"), ("mesh.stl", mesh)] {
        write(&catalog.join("parts/m").join(at), text);
    }
    let (model, dirs) = (design.join("m.ink"), std::slice::from_ref(&catalog));
    let size = |record: &str| {
        let src = format!("(def size (get (read-json \"parts/m/{record}.json\") \"size\"))");
        let d = load(&model, &src, dirs).unwrap_or_else(|e| panic!("{src}: {e}"));
        let Some((_, Value::Field(f, _))) = d.defs.iter().find(|(n, _)| n == "size") else { panic!("no size") };
        d.load_eval(*f)
    };
    // Published or not: a design that reads a catalog part's data opens anywhere.
    for published in [false, true] {
        if published {
            write(&design.join(".ink/origin.json"), "{}");
        }
        assert_eq!(size("record"), 3.0);
        // A part of a family has its record in the family's table alone.
        assert_eq!(size("one"), 4.0);
        load(&model, "(def s (import-stl \"parts/m/mesh.stl\"))", dirs).unwrap();
        let e = load(&model, "(def f (font \"parts/m/face.ttf\"))", dirs).err().unwrap();
        assert!(e.ends_with("is not a font ink reads"), "found, and read: {e}");
    }
    // Beside the file first, as soon as there is one there.
    write(&design.join("parts/m/record.json"), "{\"size\": 5}");
    assert_eq!(size("record"), 5.0);
}

#[cfg(unix)]
#[test]
fn a_published_projects_links_lead_nowhere_outside_it() {
    use std::os::unix::fs::symlink;
    let dir = Scratch::new("published-links");
    let project = dir.join("project");
    write(&project.join(".ink/origin.json"), "{}");
    write(&project.join("real/part.ink"), "(def part 1)");
    write(&dir.join("secret/part.ink"), "(def part 2)");
    write(&dir.join("secret/families.json"), "{\"fam\": {\"members\": {\"one\": {}}}}");
    symlink("real", project.join("within")).unwrap();
    symlink(project.canonicalize().unwrap().join("real"), project.join("within-absolute")).unwrap();
    symlink("../secret", project.join("out")).unwrap();
    symlink(dir.join("secret/part.ink"), project.join("out.ink")).unwrap();
    symlink("loop", project.join("loop")).unwrap();
    std::fs::create_dir(project.join("table")).unwrap();
    symlink("../../secret/families.json", project.join("table/families.json")).unwrap();
    let model = project.join("m.ink");
    for path in ["within/part.ink", "within-absolute/part.ink", "within/../real/part.ink"] {
        load(&model, &format!("(import \"{path}\")"), &[]).unwrap();
    }
    for path in ["out/part.ink", "out.ink", "within/../out/part.ink", "loop/part.ink", "table/one.ink"] {
        let e = load(&model, &format!("(import \"{path}\")"), &[]).err().unwrap_or_else(|| panic!("{path} loaded"));
        assert!(e.contains("goes through the link"), "{path}: {e}");
    }
    // The model itself.
    assert!(Doc::load_file_in(&CORE, &project.join("out.ink"), &[]).is_err());
}

/// Doubles its work at each of 200 levels.
const RUNAWAY: &str = "(fn twice (n) (if (< n 1) 1 (+ (twice (- n 1)) (twice (- n 1))))) (def a (twice 200))";

#[test]
fn a_load_nobody_waits_for_any_more_stops() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = Scratch::new("cancelled-load");
    write(&dir.join("runaway.ink"), RUNAWAY);
    // On this thread, and on those of imports side by side.
    for src in [RUNAWAY, "(import \"runaway.ink\" as a) (import \"runaway.ink\" as b)"] {
        let (model, cancel) = (dir.join("m.ink"), Arc::new(AtomicBool::new(false)));
        write(&model, src);
        let (done, ended) = std::sync::mpsc::channel();
        let given_up = cancel.clone();
        std::thread::spawn(move || _ = done.send(Doc::load_drawing_swept(&CORE, &model, &[], true, &[], None, Some(&given_up)).map_err(|(e, _)| e.message).err()));
        assert!(ended.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "it ended by itself");
        cancel.store(true, Ordering::Relaxed);
        let e = ended.recv_timeout(std::time::Duration::from_secs(20)).expect("still running after it was cancelled");
        assert_eq!(e.as_deref(), Some("cancelled"));
    }
}

#[test]
fn a_list_or_text_that_doubles_is_refused_before_it_fills_memory() {
    for (from, doubled) in [("(vec 1 2)", "(concat a a)"), ("(vec 1 2)", "(flatten (vec a a))"), ("\"ab\"", "(concat a a)")] {
        let src = format!("(def l (fold (lambda (a i) {doubled}) {from} (range 24)))");
        let e = Doc::load_str_in(&CORE, &src, "m", Path::new("."), &[]).err().unwrap_or_else(|| panic!("{src} loaded"));
        assert!(e.message.contains("(limit 1e6)"), "{e:?}");
    }
}
