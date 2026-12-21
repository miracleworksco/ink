#[allow(dead_code)]
mod build {
    include!("../../build/code.rs");
}
use build::{Code, SERDE};
use std::path::{Path, PathBuf};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("code-{tag}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    fn edit(&self, name: &str, from: &str, to: &str) {
        let text = std::fs::read_to_string(self.0.join(name)).unwrap();
        assert!(text.contains(from), "{name}: {from}");
        self.write(name, &text.replace(from, to));
    }
    /// The scratch crate's code.rs with this manifest.
    fn with(&self, manifest: &str, code: &Code) -> Result<String, String> {
        self.write("crate/Cargo.toml", manifest);
        code.generate(&self.0.join("crate"), "facts").map(|t| t.0)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

const NONE: Code = Code { also: &[], ours: &[], theirs: &[] };

/// What Cargo reads the dependencies of a scratch crate in: a workspace of its own
/// (not the one CARGO_TARGET_TMPDIR is in).
const ROOT: &str = "[workspace]\nmembers = [\"crate\"]\nresolver = \"3\"\n\n[workspace.dependencies]\nink-core = { path = \"ink-core\" }\nlibm = { path = \"libm\" }\n";

const LAST: &str = "include!(concat!(env!(\"OUT_DIR\"), \"/code.rs\"));";

#[test]
fn code_holds_every_file_of_the_crate_by_its_name() {
    let s = Scratch::new("files");
    s.write("Cargo.toml", ROOT);
    s.write("crate/Cargo.toml", "[package]\nname = \"a\"\n");
    s.write("crate/src/lib.rs", &format!("mod deep;\n{LAST}\n"));
    s.write("crate/src/deep/mod.rs", "const DATA: &str = include_str!(\"data.txt\");\n");
    s.write("crate/src/deep/data.txt", "1\n");
    s.write("crate/src/.lib.rs.swp", "");
    s.write("crate/src/lib.rs~", "");
    s.write("crate/tests/t.rs", "");
    let dir = s.0.join("crate");
    let text = NONE.generate(&dir, "facts").unwrap().0;
    let held =
        |text: &str| -> Vec<String> { text.lines().filter_map(|l| l.trim().strip_prefix("h = with(with(h, hash(\"")).map(|l| l.split('"').next().unwrap().to_string()).collect() };
    assert_eq!(held(&text), ["Cargo.toml", "src/deep/data.txt", "src/deep/mod.rs", "src/lib.rs"]);
    for name in held(&text) {
        let rel = format!("/{name}");
        assert!(text.contains(&format!("hash(include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {rel:?})))")), "{name}\n{text}");
    }
    let read = |name: &str| format!("== {:#034x}", build::hash(&std::fs::read(dir.join(name)).unwrap()));
    assert!(text.contains(&read("src/deep/data.txt")) && text.contains(&read("src/lib.rs")), "{text}");
    s.write("crate/src/deep/data.txt", "2\n");
    let changed = NONE.generate(&dir, "facts").unwrap().0;
    assert!(changed.contains(&read("src/deep/data.txt")) && changed != text, "a file's bytes");
    s.write("crate/src/deep/data.txt", "1\n");
    assert_eq!(NONE.generate(&dir, "facts").unwrap().0, text);
    assert_ne!(NONE.generate(&dir, "other facts").unwrap().0, text, "how it is compiled");
    s.write("crate/src/new.rs", "");
    assert_eq!(held(&NONE.generate(&dir, "facts").unwrap().0), ["Cargo.toml", "src/deep/data.txt", "src/deep/mod.rs", "src/lib.rs", "src/new.rs"], "a file added");
    s.write("std/std.ink", "");
    let also = Code { also: &["../std"], ..NONE };
    assert!(held(&also.generate(&dir, "facts").unwrap().0).contains(&"../std/std.ink".to_string()));
    assert!(Code { also: &["../none"], ..NONE }.generate(&dir, "facts").is_err(), "a named file that is not there");
    s.write("crate/src/lib.rs", &format!("{LAST}\nmod deep;\n"));
    assert!(NONE.generate(&dir, "facts").unwrap_err().contains("must end with"));
}

#[test]
fn a_source_that_includes_what_code_does_not_hold_stops_the_build() {
    let s = Scratch::new("includes");
    s.write("Cargo.toml", ROOT);
    s.write("crate/Cargo.toml", "[package]\nname = \"a\"\n");
    s.write("std/std.ink", "");
    s.write("crate/src/own.txt", "");
    let dir = s.0.join("crate");
    let with = |lib: &str, code: &Code| {
        s.write("crate/src/lib.rs", &format!("{lib}\n{LAST}\n"));
        code.generate(&dir, "facts")
    };
    let std = Code { also: &["../std"], ..NONE };
    for (source, outside) in [
        ("const S: &str = include_str!(\"../../std/std.ink\");", true),
        ("const S: &str = include_str![\"../../std/std.ink\"];", true),
        ("const S: &str = include_str!{\"../../std/std.ink\"};", true),
        ("const S: &str = include_str ! (\"../../std/std.ink\");", true),
        ("const S: &[u8] = include_bytes! ( \"../../std/std.ink\" );", true),
        ("include!(\"../../std/std.ink\");", true),
        ("#[path = \"../../std/std.ink\"]\nmod std;", true),
        ("#[cfg_attr(all(), path = \"../../std/std.ink\")]\nmod std;", true),
        ("const S: &str = include_str!(\"own.txt\");", false),
        ("// include_str!(\"../../std/std.ink\") was here", false),
        ("const WORDS: [&str; 2] = [\"include_str!\", \"#[path\"];", false),
    ] {
        assert_eq!(with(source, &NONE).is_err(), outside, "{source}");
        assert!(with(source, &std).is_ok(), "{source}, the folder named");
    }
    for source in ["include!(concat!(env!(\"OUT_DIR\"), \"/other.rs\"));", "const S: &str = include_str!(concat!(\"a\", \".txt\"));"] {
        assert!(with(source, &std).is_err(), "{source}");
    }
}

/// A scratch crate beside the packages its manifests name, in a workspace (ROOT).
fn dependents(tag: &str) -> Scratch {
    let s = Scratch::new(tag);
    let package = |name: &str, version: &str| format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2024\"\n");
    s.write("Cargo.toml", ROOT);
    s.write("crate/src/lib.rs", LAST);
    for (name, version) in [("ink-core", "0.3.0"), ("ink-io", "0.3.0"), ("libm", "0.2.0"), ("other", "0.2.0"), ("extra", "1.0.0")] {
        s.write(&format!("{name}/Cargo.toml"), &package(name, version));
        s.write(&format!("{name}/src/lib.rs"), "");
    }
    s.write("libm/README.md", "");
    s
}

const MANIFEST: &str = "[package]\nname = \"a\"\nedition = \"2024\"\n\n[dependencies]\n# the core\nink-core.workspace = true\nink-io = { path = \"../ink-io\" } # beside it\nlibm = \"0.2\"\nserde = { version = \"1\", features = [\"derive\"] }\n\n[dev-dependencies]\nsyn = \"3\"\n";

const ALL: Code = Code { also: &[], ours: &["ink-core", "ink-io"], theirs: &[("libm", "libm::Libm<f64>"), SERDE] };

#[test]
fn every_dependency_in_the_manifest_is_named() {
    let s = dependents("deps");
    let (manifest, all) = (MANIFEST, ALL);
    let text = s.with(manifest, &all).unwrap();
    for line in
        ["code_own::with(h, ink_core::code())", "code_own::with(h, ink_io::code())", "std::any::TypeId::of::<libm::Libm<f64>>()", "std::any::TypeId::of::<serde::de::IgnoredAny>()"]
    {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert!(
        text.contains("type_name::<libm::Libm<f64>>().starts_with(\"libm::\")") && text.contains("type_name::<serde::de::IgnoredAny>().starts_with(\"serde_core::\")"),
        "{text}"
    );
    assert!(s.with(manifest, &Code { theirs: &[SERDE], ..all }).unwrap_err().contains("libm"));
    assert!(s.with(manifest, &Code { ours: &["ink-core"], ..all }).is_err());
    assert!(s.with(&manifest.replace("libm = \"0.2\"\n", ""), &all).is_err());
    assert!(s.with(&manifest.replace("libm = \"0.2\"\n", "").replace("[dev-dependencies]", "[dependencies.libm]\nversion = \"0.2\"\n\n[dev-dependencies]"), &all).is_ok());
    assert!(s.with(&format!("{manifest}\n[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n"), &all).unwrap_err().contains("one target's"));
    assert!(s.with(&format!("{manifest}\n[target.'cfg(unix)'.dependencies.libc]\nversion = \"0.2\"\n"), &all).unwrap_err().contains("one target's"));
    assert!(s.with(&format!("{manifest}\n[target.'cfg(unix)'.dev-dependencies]\nlibc = \"0.2\"\n"), &all).is_ok());
    let renamed = manifest.replace("libm = \"0.2\"", "m = { version = \"0.2\", package = \"libm\" }");
    for code in [ALL, Code { theirs: &[("m", "m::Libm<f64>"), SERDE], ..ALL }] {
        assert_eq!(s.with(&renamed, &code), Err("Cargo.toml: libm: code() does not read a renamed dependency".into()));
    }
    // Spellings a reading by lines once missed: Cargo's reading has the
    // dependency, which build.rs does not name.
    let hidden =
        |e: Result<String, String>| e.is_err_and(|e| e.starts_with("build.rs names the dependencies") && e.contains("\"extra\"") || e.starts_with("Cargo.toml: extra (cfg("));
    for spelling in [
        "[dependencies . extra]\nversion = \"1\"\n",
        "[target.'cfg(unix)']\ndependencies.extra = { path = \"../extra\" }\n",
        "[target.'cfg(target_os = \"#\")'.dependencies]\nextra = \"1\"\n",
    ] {
        assert!(hidden(s.with(&format!("{manifest}\n{spelling}"), &all)), "{spelling}");
    }
}

#[test]
fn a_dependency_held_by_its_type_comes_from_crates_io_or_its_files_are_held() {
    let s = dependents("sources");
    let all = ALL;
    let libm = |spec: &str| MANIFEST.replace("libm = \"0.2\"\n", spec);
    // crates.io's, however asked for.
    for manifest in [libm("libm = \"0.2\"\n"), libm("libm = { version = \"0.2\", features = [\"path\", \"git\", \"a#b\"], default-features = false, optional = true }\n")] {
        assert!(s.with(&manifest, &all).is_ok(), "{manifest}");
    }
    // Anything else can change under one version; a registry named, even
    // crates.io, is for configuration to resolve.
    s.write(
        ".cargo/config.toml",
        "[registries.other]\nindex = \"sparse+https://example.com/index/\"\n\n[registries.alias]\nindex = \"https://github.com/rust-lang/crates.io-index\"\n",
    );
    for manifest in [
        libm("libm = { git = \"https://example.com/libm\" }\n"),
        libm("libm = { git = \"https://example.com/libm\", version = \"0.2\" }\n"),
        libm("libm = { version = \"0.2\", registry = \"other\" }\n"),
        libm("libm = { version = '0.2', registry = \"crates-io\" }\n"),
        libm("libm = { version = \"0.2\", registry = \"alias\" }\n"),
    ] {
        assert!(s.with(&manifest, &all).unwrap_err().starts_with("Cargo.toml: libm is not crates.io's (source "), "{manifest}");
    }
    // A folder: held by its files, which build.rs names.
    #[cfg(unix)]
    std::os::unix::fs::symlink(s.0.join("libm"), s.0.join("link")).unwrap();
    let mut folder = vec![
        libm("libm = { path = \"../libm\" }\n"),
        libm("libm = { version = \"0.2\", path = \"../libm/\" }\n"),
        libm("libm = { path = \"../other/../libm\" }\n"),
        libm("libm.workspace = true\n"),
    ];
    if cfg!(unix) {
        folder.push(libm("libm = { path = \"../link\" }\n"));
    }
    let whole: &[&str] = &["../libm/Cargo.toml", "../libm/src"];
    let refused = |manifest: &str, also: &[&str], why: &str| {
        let e = s.with(manifest, &Code { also, ..all }).unwrap_err();
        assert!(e.starts_with("Cargo.toml: libm is a folder's (") && e.contains(&format!("all a type holds of it: {why}, or name it in `ours`")), "{manifest} {also:?}: {e}");
    };
    let partial: [(&[&str], &str); 8] = [
        (&[], "Cargo.toml"),
        (&["../libm/src"], "Cargo.toml"),
        (&["../libm/Cargo.toml"], "src"),
        (&["../libm/README.md"], "Cargo.toml"),
        (&["../libm/Cargo.toml", "../libm/README.md"], "src"),
        (&["../libm/Cargo.toml", "../libm/../other/src"], "src"),
        (&["../other/Cargo.toml", "../other/src"], "Cargo.toml"),
        (&["../other/src", "../libm/README.md"], "Cargo.toml"),
    ];
    for manifest in &folder {
        for (also, part) in partial {
            refused(manifest, also, &format!("hold its {part} (`also`)"));
        }
        assert!(s.with(manifest, &Code { also: whole, ..all }).is_ok(), "{manifest}");
        let link: &[&str] = &["../link/Cargo.toml", "../link/src", "../libm/README.md"];
        assert!(!cfg!(unix) || s.with(manifest, &Code { also: link, ..all }).is_ok(), "{manifest}");
    }
    // Only the plain shape, all of whose code is in its Cargo.toml and src:
    // no build script, even held, which can read and pass on what is not;
    // its library src/lib.rs, not another file (one the walk of src skips);
    // what it depends on crates.io's; in the workspace, which lists its targets.
    let path = &folder[0];
    let script = "it has a build script, which can read what code() does not hold";
    s.write("libm/build.rs", "fn main() {}\n");
    refused(path, whole, script);
    refused(path, &["../libm/Cargo.toml", "../libm/src", "../libm/build.rs"], script);
    std::fs::remove_file(s.0.join("libm/build.rs")).unwrap();
    let libm_manifest = std::fs::read_to_string(s.0.join("libm/Cargo.toml")).unwrap();
    for file in ["libm/lib.rs", "libm/src/.real.rs", "libm/src/build.rs", "libm/alt/data.rs"] {
        s.write(file, "");
    }
    // A link to src/lib.rs from another folder is that folder's library: Rust reads its modules there.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../src/lib.rs", s.0.join("libm/alt/root.rs")).unwrap();
        s.write("libm/Cargo.toml", &format!("{libm_manifest}\n[lib]\npath = \"alt/root.rs\"\n"));
        refused(path, whole, "its library is not src/lib.rs");
    }
    let not_crates_io = |dep: &str| format!("its dependency {dep} is not crates.io's");
    for (manifest, why) in [
        (format!("{libm_manifest}build = \"src/build.rs\"\n"), script.to_string()),
        (format!("{libm_manifest}\n[lib]\npath = \"lib.rs\"\n"), "its library is not src/lib.rs".into()),
        (format!("{libm_manifest}\n[lib]\npath = \"src/.real.rs\"\n"), "its library is not src/lib.rs".into()),
        (format!("{libm_manifest}\n[dependencies]\nother = {{ path = \"../other\" }}\n"), not_crates_io("other")),
        (format!("{libm_manifest}\n[build-dependencies]\nother = {{ path = \"../other\" }}\n"), not_crates_io("other")),
        (format!("{libm_manifest}\n[dependencies]\nlibc = {{ version = \"0.2\", registry = \"crates-io\" }}\n"), not_crates_io("libc")),
    ] {
        s.write("libm/Cargo.toml", &manifest);
        refused(path, whole, &why);
    }
    s.write("libm/Cargo.toml", &format!("{libm_manifest}\n[dev-dependencies]\nother = {{ path = \"../other\" }}\n"));
    assert!(s.with(path, &Code { also: whole, ..all }).is_ok(), "a dependency of its tests");
    s.write("Cargo.toml", &ROOT.replace("resolver", "exclude = [\"libm\"]\nresolver"));
    refused(path, whole, "make it a member of this workspace, where cargo metadata lists its targets");
    s.write("Cargo.toml", ROOT);
    // One of ours says its own code().
    assert!(s.with(&MANIFEST.replace("ink-core.workspace = true", "ink-core = { path = \"../ink-core\" }"), &all).is_ok());
}

#[test]
fn json_is_read_exactly() {
    use build::Json::{self, *};
    let text = r#" {"a": [0, -0.5e+3, true, false, null, "\"\\\/\b\f\n\r\tə\u00e9\u001f"], "b": {}, "c": []} "#;
    let read = Object(vec![
        ("a".into(), Array(vec![Number("0".into()), Number("-0.5e+3".into()), Bool(true), Bool(false), Null, Str("\"\\/\u{8}\u{c}\n\r\tə\u{e9}\u{1f}".into())])),
        ("b".into(), Object(vec![])),
        ("c".into(), Array(vec![])),
    ]);
    assert_eq!(Json::read(text), Ok(read));
    let structure = ["", ".5", "+1", "[1,]", "[1 2]", "{\"a\":1,}", "{\"a\" 1}", "{\"a\":1,\"a\":2}", "{1:2}", "[", "{", "[1] 2", "'a'", "tru", "nul", "True"];
    let strings = ["\"", "\"\\ud800\"", "\"\\ud83d\\ude00\"", "\"\\u00g0\"", "\"\\u+0ff\"", "\"\u{1}\"", "\"\\x\""];
    for wrong in structure.into_iter().chain(strings) {
        assert!(Json::read(wrong).is_err(), "{wrong:?}");
    }
}

#[test]
fn what_cargo_metadata_says_of_a_dependency_or_a_target_is_read_exactly() {
    use build::{Json, dependency, target};
    let read = |text: &str| Json::read(text).unwrap();
    for (text, why) in [
        (r#"{"kind": "normal", "target": null}"#, r#"cargo metadata: a dependency of kind Str("normal")"#),
        (r#"{"kind": "Dev", "target": null}"#, r#"cargo metadata: a dependency of kind Str("Dev")"#),
        (r#"{"kind": [], "target": null}"#, "cargo metadata: a dependency of kind Array([])"),
        (r#"{"kind": null, "target": 1}"#, r#"cargo metadata: a dependency for target Number("1")"#),
        (r#"{"target": null}"#, "JSON: no `kind`"),
        (r#"{"kind": null}"#, "JSON: no `target`"),
    ] {
        assert_eq!(dependency(&read(text)).unwrap_err(), why, "{text}");
    }
    let of = |kinds: &str| target(&read(&format!(r#"{{"kind": {kinds}}}"#)));
    for (kinds, is) in
        [(r#"["lib"]"#, "library"), (r#"["rlib", "cdylib"]"#, "library"), (r#"["proc-macro"]"#, "library"), (r#"["custom-build"]"#, "build script"), (r#"["bin"]"#, "other")]
    {
        assert_eq!(of(kinds), Ok(is), "{kinds}");
    }
    // A target of no kind, or of one not known, is neither built on nor not.
    for (kinds, why) in [
        ("[]", "cargo metadata: a target of kinds []"),
        (r#"["lib", "custom-build"]"#, r#"cargo metadata: a target of kinds ["library", "build script"]"#),
        (r#"["lib", "bin", "lib"]"#, r#"cargo metadata: a target of kinds ["library", "other", "library"]"#),
        (r#"["plugin"]"#, r#"cargo metadata: a target of kind "plugin""#),
        ("[null]", "JSON: Null is not a string"),
        ("null", "JSON: Null is not an array"),
    ] {
        assert_eq!(of(kinds), Err(why.to_string()), "{kinds}");
    }
}

fn workspace(s: &Scratch) {
    let helper = format!("include!({:?});", concat!(env!("CARGO_MANIFEST_DIR"), "/build/code.rs"));
    let package = |name: &str, deps: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n{deps}");
    s.write("ws/Cargo.toml", "[workspace]\nmembers = [\"base\", \"mid\", \"top\"]\nresolver = \"3\"\n\n[workspace.dependencies]\ndep = \"0.1\"\n");
    s.write("ws/base/Cargo.toml", &package("base", ""));
    s.write("ws/base/build.rs", &format!("{helper}\nfn main() {{\n    Code {{ also: &[], ours: &[], theirs: &[] }}.write();\n}}\n"));
    s.write("ws/base/src/lib.rs", &format!("pub fn one() -> u32 {{\n    1\n}}\n{LAST}\n"));
    // dep is crates.io's, as a dependency held by a type is: here a copy of it (`vendor`).
    s.write("ws/.cargo/config.toml", "[source.crates-io]\nreplace-with = \"vendor\"\n\n[source.vendor]\ndirectory = \"vendor\"\n");
    s.write("ws/vendor/dep/Cargo.toml", &package("dep", ""));
    s.write("ws/vendor/dep/src/lib.rs", "pub struct Theirs;\n");
    s.write("ws/vendor/dep/.cargo-checksum.json", "{\"files\":{}}");
    s.write("ws/mid/Cargo.toml", &package("mid", "base = { path = \"../base\" }\ndep.workspace = true\n"));
    s.write("ws/mid/build.rs", &format!("{helper}\nfn main() {{\n    Code {{ also: &[], ours: &[\"base\"], theirs: &[(\"dep\", \"dep::Theirs\")] }}.write();\n}}\n"));
    s.write("ws/mid/src/lib.rs", &format!("{LAST}\n"));
    s.write("ws/top/Cargo.toml", &package("top", "base = { path = \"../base\" }\nmid = { path = \"../mid\" }\n"));
    s.write("ws/top/src/main.rs", "fn main() {\n    println!(\"{:032x} {:032x}\", base::code(), mid::code());\n}\n");
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        if e.file_name() == "target" || e.file_name() == "Cargo.lock" {
            continue;
        }
        let dst = to.join(e.file_name());
        if e.path().is_dir() {
            copy_tree(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

fn cargo(dir: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(|k| (k.starts_with("CARGO_") && k != "CARGO_HOME") || k == "RUSTFLAGS" || k == "OUT_DIR") {
            cmd.env_remove(k);
        }
    }
    // Compiler caches can read sources again, obscuring the order of rustc's reads.
    cmd.env_remove("RUSTC_WRAPPER").env_remove("RUSTC_WORKSPACE_WRAPPER");
    cmd.current_dir(dir).env("CARGO_TARGET_DIR", dir.join("target")).args(["--quiet", "--offline"]);
    cmd
}

fn built(dir: &Path) -> (String, String) {
    let out = cargo(dir).args(["run", "-p", "top"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let said = String::from_utf8(out.stdout).unwrap();
    let (base, mid) = said.trim().split_once(' ').unwrap();
    assert!(base.len() == 32 && mid.len() == 32 && base != mid, "{said}");
    (base.to_string(), mid.to_string())
}

#[test]
fn code_changes_with_the_crate_and_what_it_is_built_on_and_with_nothing_else() {
    let s = Scratch::new("built");
    workspace(&s);
    let ws = s.0.join("ws");
    let (base, mid) = built(&ws);
    assert_eq!(built(&ws), (base.clone(), mid.clone()), "built again");
    s.edit("ws/top/src/main.rs", "fn main() {", "fn main() {\n    println!();");
    assert_eq!(built(&ws), (base.clone(), mid.clone()), "a change to the program built on them");
    s.edit("ws/mid/src/lib.rs", "include!(", "// a note\ninclude!(");
    let (b, mid2) = built(&ws);
    assert!(b == base && mid2 != mid, "a change to mid: base {base} -> {b}, mid {mid} -> {mid2}");
    s.edit("ws/base/src/lib.rs", "    1\n", "    2\n");
    let (base3, mid3) = built(&ws);
    assert!(base3 != base && mid3 != mid2, "a change to base: base {base} -> {base3}, mid {mid2} -> {mid3}");
    s.edit("ws/base/src/lib.rs", "    2\n", "    1\n");
    assert_eq!(built(&ws), (base.clone(), mid2), "base as it was");
    std::fs::write(ws.join("base/src/data.txt"), "1").unwrap();
    s.edit("ws/base/src/lib.rs", "pub fn one", "pub const DATA: &str = include_str!(\"data.txt\");\npub fn one");
    let (base4, _) = built(&ws);
    std::fs::write(ws.join("base/src/data.txt"), "2").unwrap();
    let (base5, mid5) = built(&ws);
    assert!(base4 != base && base5 != base4, "a file base includes: {base} -> {base4} -> {base5}");
    s.edit("ws/vendor/dep/Cargo.toml", "version = \"0.1.0\"", "version = \"0.1.1\"");
    // The lock holds the version the registry no longer has.
    std::fs::remove_file(ws.join("Cargo.lock")).unwrap();
    let (b, mid6) = built(&ws);
    assert!(b == base5 && mid6 != mid5, "dep at another version: base {base5} -> {b}, mid {mid5} -> {mid6}");
    // A feature of dep's on by default: no file mid holds changes, only what dep is compiled with.
    s.edit("ws/vendor/dep/Cargo.toml", "[dependencies]\n", "[features]\ndefault = [\"extra\"]\nextra = []\n\n[dependencies]\n");
    let (b, mid6b) = built(&ws);
    assert!(b == base5 && mid6b != mid6, "dep feature change: base {base5} -> {b}, mid {mid6} -> {mid6b}");
    s.edit("ws/Cargo.toml", "resolver = \"3\"\n", "resolver = \"3\"\n\n[profile.dev]\nopt-level = 1\n");
    let (base7, mid7) = built(&ws);
    assert!(base7 != base5 && mid7 != mid6b, "another optimization level");
    s.edit("ws/Cargo.toml", "opt-level = 1\n", "opt-level = 1\noverflow-checks = false\n");
    let (base7b, mid7b) = built(&ws);
    // `overflow-checks` reaches crates through their dependencies' TypeIds (`mid`
    // has `dep`, `base` has none).
    assert!(base7b == base7 && mid7b != mid7, "overflow-checks change: {base7} -> {base7b}, {mid7} -> {mid7b}");
    let (base7, mid7) = (base7b, mid7b);
    let copy = s.0.join("elsewhere/deeper/ws");
    copy_tree(&ws, &copy);
    assert_eq!(built(&copy), (base7, mid7), "the same sources in another folder");
}

#[test]
fn a_folder_held_by_its_files_moves_its_dependents_code_and_one_it_cannot_hold_stops_the_build() {
    let s = Scratch::new("held");
    workspace(&s);
    let ws = s.0.join("ws");
    let refused = |why: &[&str]| {
        let out = cargo(&ws).args(["build", "-p", "top"]).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && why.iter().all(|w| said.contains(w)), "{why:?}: {said}");
    };
    s.write("ws/held/Cargo.toml", "[package]\nname = \"held\"\nversion = \"0.1.0\"\nedition = \"2024\"\n");
    s.write("ws/held/src/lib.rs", "pub struct Held;\npub fn n() -> u32 {\n    1\n}\n");
    s.edit("ws/mid/Cargo.toml", "dep.workspace = true\n", "dep.workspace = true\nheld = { path = \"../held\" }\n");
    s.edit(
        "ws/mid/build.rs",
        "also: &[], ours: &[\"base\"], theirs: &[(\"dep\", \"dep::Theirs\")]",
        "also: &[\"../held/Cargo.toml\", \"../held/src\"], ours: &[\"base\"], theirs: &[(\"dep\", \"dep::Theirs\"), (\"held\", \"held::Held\")]",
    );
    let (base, mid) = built(&ws);
    s.edit("ws/held/src/lib.rs", "    1\n", "    2\n");
    let (b, mid2) = built(&ws);
    assert!(b == base && mid2 != mid, "held's source under one version: base {base} -> {b}, mid {mid} -> {mid2}");
    // A build script added to the folder: Cargo runs mid's again, which refuses it.
    s.write("ws/held/build.rs", "fn main() {}\n");
    refused(&["Cargo.toml: held is a folder's", ": it has a build script, which can read what code() does not hold, or"]);
    std::fs::remove_file(ws.join("held/build.rs")).unwrap();
    assert_eq!(built(&ws), (base.clone(), mid2), "held as it was");
    // What held's manifest takes from the workspace's is no file's that mid holds: it is in mid's code as Cargo reads it.
    s.edit("ws/Cargo.toml", "[workspace]\n", "[workspace.package]\nedition = \"2021\"\n\n[workspace]\n");
    s.edit("ws/held/Cargo.toml", "edition = \"2024\"", "edition.workspace = true");
    let (b, mid3) = built(&ws);
    s.edit("ws/Cargo.toml", "edition = \"2021\"", "edition = \"2018\"");
    let (b2, mid4) = built(&ws);
    assert!(b == base && b2 == base && mid4 != mid3, "the edition held inherits: base {base} -> {b} -> {b2}, mid {mid3} -> {mid4}");
    // The workspace's manifest says where an inherited dependency comes from.
    s.edit("ws/Cargo.toml", "dep = \"0.1\"", "dep = { path = \"vendor/dep\" }");
    refused(&["Cargo.toml: dep is a folder's", ": hold its Cargo.toml (`also`), or"]);
}

#[cfg(target_os = "linux")]
fn said_and_padded(path: &Path) -> (String, String) {
    use std::io::Write;
    // A file just written cannot be run while a process another test just forked
    // still holds it open.
    let said = |p: &Path| loop {
        match std::process::Command::new(p).output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => std::thread::sleep(std::time::Duration::from_millis(10)),
            out => break String::from_utf8(out.unwrap().stdout).unwrap(),
        }
    };
    let copy = path.with_extension("padded");
    std::fs::copy(path, &copy).unwrap();
    std::fs::File::options().append(true).open(&copy).unwrap().write_all(b"another program").unwrap();
    (said(path), said(&copy))
}

#[cfg(target_os = "linux")]
#[test]
fn a_source_changed_while_its_crate_was_built_leaves_the_code_the_programs_alone() {
    // Cargo runs a build script when the build starts and compiles its crate after
    // the dependencies: here the build script edits a source after reading it.
    let s = Scratch::new("changed");
    workspace(&s);
    let ws = s.0.join("ws");
    let top = ws.join("target/debug/top");
    built(&ws);
    let (ours, theirs) = said_and_padded(&top);
    assert_eq!(ours, theirs, "a program's bytes are not in the code");
    let script = std::fs::read_to_string(ws.join("base/build.rs")).unwrap();
    let edits = "    let lib = std::fs::read_to_string(\"src/lib.rs\").unwrap();\n    if lib.contains(\"    1\\n\") {\n        std::fs::write(\"src/lib.rs\", lib.replace(\"    1\\n\", \"    2\\n\")).unwrap();\n    }\n}\n";
    std::fs::write(ws.join("base/build.rs"), format!("{}{edits}", script.trim_end().strip_suffix('}').unwrap())).unwrap();
    let (base, mid) = built(&ws);
    assert!(std::fs::read_to_string(ws.join("base/src/lib.rs")).unwrap().contains("    2\n"));
    let (ours, theirs) = said_and_padded(&top);
    assert_eq!(ours.trim(), format!("{base} {mid}"), "the same program run again");
    let (theirs_base, theirs_mid) = theirs.trim().split_once(' ').unwrap();
    assert!(theirs_base != base && theirs_mid != mid, "another program: {ours} {theirs}");
    let (base2, mid2) = built(&ws);
    assert!(base2 != base && mid2 != mid);
    let (ours, theirs) = said_and_padded(&top);
    assert_eq!((ours.trim(), ours.trim()), (theirs.trim(), format!("{base2} {mid2}").as_str()));
}

#[cfg(target_os = "linux")]
#[test]
fn two_checkouts_sharing_a_target_dir_do_not_report_the_others_code() {
    // Two checkouts built into one CARGO_TARGET_DIR: Cargo may reuse ws1's
    // generated code.rs for ws2's mid. Hashing relative to CARGO_MANIFEST_DIR
    // catches the mismatch, falling back to the program-only key.
    let s = Scratch::new("shared-target");
    workspace(&s);
    let ws1 = s.0.join("ws");
    std::fs::write(ws1.join("mid/src/lib.rs"), format!("pub fn val() -> u32 {{\n    1\n}}\n{LAST}\n")).unwrap();
    std::fs::write(ws1.join("top/src/main.rs"), "fn main() {\n    println!(\"{} {:032x} {:032x}\", mid::val(), base::code(), mid::code());\n}\n").unwrap();
    let ws2 = s.0.join("ws2");
    copy_tree(&ws1, &ws2);
    let shared_target = s.0.join("shared-target");
    let run_in = |dir: &Path| -> (u32, String, String) {
        let out = cargo(dir).env("CARGO_TARGET_DIR", &shared_target).args(["run", "-p", "top"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let said = String::from_utf8(out.stdout).unwrap();
        let parts: Vec<&str> = said.split_whitespace().collect();
        (parts[0].parse().unwrap(), parts[1].to_string(), parts[2].to_string())
    };
    let (val1, base1, mid1) = run_in(&ws1);
    assert_eq!(val1, 1);
    // Backdate ws2's mid files so Cargo skips its build script, then bump base's
    // mtime (same bytes) so Cargo recompiles mid in ws2 against ws1's code.rs.
    let mid_lib2 = ws2.join("mid/src/lib.rs");
    std::fs::write(&mid_lib2, std::fs::read_to_string(&mid_lib2).unwrap().replace("    1\n", "    424242\n")).unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    for rel in ["Cargo.toml", "mid/Cargo.toml", "mid/build.rs", "mid/src/lib.rs"] {
        std::fs::File::options().write(true).open(ws2.join(rel)).unwrap().set_modified(old).unwrap();
    }
    let future = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
    std::fs::File::options().write(true).open(ws2.join("base/src/lib.rs")).unwrap().set_modified(future).unwrap();
    let (val2, base2, mid2) = run_in(&ws2);
    assert_eq!(val2, 424242, "ws2 did not compile its own mid");
    assert_eq!(base2, base1, "unchanged base kept its key");
    assert_ne!(mid2, mid1, "ws2 compiled mid={val2} but reported ws1's code key {mid1}");
    let (ours, theirs) = said_and_padded(&shared_target.join("debug/top"));
    let theirs_mid = theirs.split_whitespace().nth(2).unwrap();
    assert_ne!(theirs_mid, mid2, "ws2 did not fall back to program-only key: {ours} {theirs}");
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
fn opened(dirs: &[PathBuf], run: impl FnOnce()) -> Vec<PathBuf> {
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn inotify_init1(flags: i32) -> i32;
        fn inotify_add_watch(fd: i32, path: *const std::ffi::c_char, mask: u32) -> i32;
    }
    const NONBLOCK: i32 = 0o4000;
    const OPEN: u32 = 0x20;
    // SAFETY: `NONBLOCK` is a valid `inotify_init1` flag with no pointer arguments.
    let fd = unsafe { inotify_init1(NONBLOCK) };
    assert!(fd >= 0);
    // SAFETY: `fd >= 0` is a newly created inotify descriptor owned solely by `events`.
    let mut events = unsafe { std::fs::File::from_raw_fd(fd) };
    let watches: Vec<i32> = dirs
        .iter()
        .map(|d| {
            let path = std::ffi::CString::new(d.as_os_str().as_bytes()).unwrap();
            // SAFETY: `fd` is owned and live in `events`, and `path.as_ptr()` is a valid NUL-terminated string.
            let w = unsafe { inotify_add_watch(fd, path.as_ptr(), OPEN) };
            assert!(w >= 0, "{}", d.display());
            w
        })
        .collect();
    run();
    // Each event: the watch, its mask, a cookie and the name's length, then the name
    // padded with 0s.
    let (mut seen, mut buf) = (Vec::new(), vec![0u8; 1 << 16]);
    while let Ok(n) = events.read(&mut buf) {
        let mut at = 0;
        while at < n {
            let word = |k: usize| i32::from_ne_bytes(buf[at + 4 * k..at + 4 * k + 4].try_into().unwrap());
            let len = word(3) as usize;
            let name: Vec<u8> = buf[at + 16..at + 16 + len].iter().copied().take_while(|&b| b != 0).collect();
            let dir = &dirs[watches.iter().position(|&w| w == word(0)).unwrap()];
            seen.push(dir.join(std::ffi::OsStr::from_bytes(&name)));
            at += 16 + len;
        }
    }
    seen
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn the_compiler_reads_the_crate_before_the_constants_read_it_again() {
    // A source is hashed by the build script, read by the compiler, then hashed in
    // code.rs's constants, which lib.rs includes last: read first, a later change
    // would compile under the old hash.
    let s = Scratch::new("order");
    workspace(&s);
    let ws = s.0.join("ws");
    std::fs::write(ws.join("base/src/data.txt"), "1").unwrap();
    std::fs::write(ws.join("base/src/deep.rs"), "pub const DATA: &str = include_str!(\"data.txt\");\n").unwrap();
    let lib = std::fs::read_to_string(ws.join("base/src/lib.rs")).unwrap();
    std::fs::write(ws.join("base/src/lib.rs"), format!("pub mod deep;\n{lib}")).unwrap();
    built(&ws);
    fn find(dir: &Path, into: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                find(&e.path(), into);
            } else if e.file_name() == "code.rs" && e.path().to_string_lossy().contains("base") {
                into.push(e.path());
            }
        }
    }
    let mut code = Vec::new();
    find(&ws.join("target/debug/build"), &mut code);
    assert_eq!(code.len(), 1, "{code:?}");
    let src = ws.join("base/src");
    std::fs::write(src.join("data.txt"), "2").unwrap();
    let seen = opened(&[src.clone(), code[0].parent().unwrap().to_path_buf()], || _ = built(&ws));
    let at = |path: &Path| -> Vec<usize> { seen.iter().enumerate().filter(|(_, p)| *p == path).map(|(i, _)| i).collect() };
    let (written, included) = match at(&code[0])[..] {
        [w, c] => (w, c),
        _ => panic!("code.rs opened {:?}:\n{seen:#?}", at(&code[0])),
    };
    for name in ["lib.rs", "deep.rs", "data.txt"] {
        let opens = at(&src.join(name));
        let (script, compiler, constant) =
            (opens.iter().filter(|&&i| i < written).count(), opens.iter().filter(|&&i| i > written && i < included).count(), opens.iter().filter(|&&i| i > included).count());
        assert!(script >= 1 && compiler == 1 && constant == 1, "{name}: opened {script} times by the build script, then {compiler}, then {constant} after code.rs:\n{seen:#?}");
    }
}
