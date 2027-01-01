// The compiler hashes each source too (`include_bytes!` in a constant): Cargo runs
// the build script minutes before it compiles the crate, so lib.rs includes
// `code.rs` last and a file is trusted only where both hashes agree. Each
// dependency is named by one of its types, whose `TypeId` folds in the metadata
// Cargo compiles it with (version, features, profile, its own dependencies): not
// its source, which only a crates.io dependency cannot change under one version.
// What the manifest asks for is Cargo's to say (`cargo metadata`, which reads no
// network and resolves nothing): a folder's source is held by its files (`also`),
// anything else's by its own `code()` (`ours`). Not seen: what moves a crates.io
// dependency elsewhere (registry configuration, `[patch]`, `[replace]`, `paths`
// overrides, source replacement and vendoring), wherever configured, even in this
// crate's own manifest as a workspace's.

include!("hash.rs");

/// serde has no public type of its own: this is serde_core's, which serde pins.
pub const SERDE: (&str, &str) = ("serde", "serde::de::IgnoredAny");

pub struct Code<'a> {
    pub also: &'a [&'a str],
    pub ours: &'a [&'a str],
    pub theirs: &'a [(&'a str, &'a str)],
}

impl Code<'_> {
    pub fn write(&self) {
        let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is not set: a build script runs under Cargo"));
        let dir = std::path::PathBuf::from(var("CARGO_MANIFEST_DIR"));
        let rustc = std::process::Command::new(var("RUSTC")).arg("-vV").output().expect("rustc -vV");
        assert!(rustc.status.success(), "rustc -vV failed");
        let mut facts: Vec<String> = std::env::vars_os()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()))
            .filter(|(k, _)| {
                k.starts_with("CARGO_CFG_") || k.starts_with("CARGO_FEATURE_") || ["TARGET", "OPT_LEVEL", "CARGO_ENCODED_RUSTFLAGS", "CARGO_PKG_VERSION"].contains(&k.as_str())
            })
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        facts.sort();
        facts.push(String::from_utf8_lossy(&rustc.stdout).into_owned());
        let (text, watch) = self.generate(&dir, &facts.join("\n")).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        // Cargo rescans a folder named here whole: a file added is a change.
        for root in ["src", "Cargo.toml"].iter().chain(self.also) {
            println!("cargo::rerun-if-changed={root}");
        }
        for path in watch {
            println!("cargo::rerun-if-changed={}", path.display());
        }
        std::fs::write(std::path::Path::new(&var("OUT_DIR")).join("code.rs"), text).unwrap();
    }

    /// The text of code.rs, and what besides the crate's files Cargo must
    /// rerun the build script on.
    pub fn generate(&self, dir: &std::path::Path, facts: &str) -> Result<(String, Vec<std::path::PathBuf>), String> {
        use std::fmt::Write;
        let files = self.files(dir)?;
        Self::includes(dir, &files)?;
        let (watch, said) = self.dependencies(dir)?;
        let facts = &said.iter().fold(facts.to_string(), |facts, said| facts + "\n" + said);
        let ident = |name: &str| name.replace('-', "_");
        let mut s = String::from("// Made by the build script (ink-core's build/code.rs says of what).\n\n");
        s += "/// The identity of this crate's code and of all it is built on: its source\n";
        s += "/// as compiled, the compiler and its flags, and each dependency as\n";
        s += "/// resolved (the `code()` of the crates of ink among them). A cached\n";
        s += "/// result this crate computed holds it in its key (ink-kernel's `cache`):\n";
        s += "/// it is the same in every program built from the same code, wherever\n";
        s += "/// the checkout is, and changes with any of it.\n";
        s += "pub fn code() -> u128 {\n";
        s += "    static CODE: std::sync::OnceLock<u128> = std::sync::OnceLock::new();\n";
        s += "    *CODE.get_or_init(|| {\n";
        s += "        let built = [cfg!(debug_assertions), cfg!(panic = \"unwind\"), cfg!(test)];\n";
        s += "        let h = code_own::with(code_own::OWN, built.iter().fold(0, |bits, &b| (bits << 1) | b as u128));\n";
        for name in self.ours {
            writeln!(s, "        let h = code_own::with(h, {}::code());", ident(name)).unwrap();
        }
        for (_, ty) in self.theirs {
            writeln!(s, "        let h = code_own::with(h, code_own::hash(format!(\"{{:?}}\", std::any::TypeId::of::<{ty}>()).as_bytes()));").unwrap();
        }
        s += "        // A source changed while this crate was being built: which of the two\n";
        s += "        // it compiled is not known, so its code is this program's alone.\n";
        s += "        if code_own::SAME { h } else { code_own::with(h, code_own::program()) }\n";
        s += "    })\n}\n\n";
        s += "mod code_own {\n";
        s += HASH;
        s += PROGRAM;
        writeln!(s, "    const FACTS: u128 = hash({facts:?}.as_bytes());").unwrap();
        let mut read = Vec::new();
        for (i, (name, path)) in files.iter().enumerate() {
            read.push(hash(&std::fs::read(path).map_err(|e| format!("{name}: {e}"))?));
            let rel = format!("/{name}");
            writeln!(s, "    #[allow(long_running_const_eval)]\n    const F{i}: u128 = hash(include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {rel:?})));").unwrap();
        }
        s += "    /// The crate's own files, each by its name, and how it was compiled.\n";
        s += "    pub const OWN: u128 = {\n        let mut h = FACTS;\n";
        for (i, (name, _)) in files.iter().enumerate() {
            writeln!(s, "        h = with(with(h, hash({name:?}.as_bytes())), F{i});").unwrap();
        }
        s += "        h\n    };\n";
        s += "    /// Whether each file is, as the compiler read it, what the build script\n";
        s += "    /// read before the crate was compiled.\n";
        s += "    pub const SAME: bool = true";
        for (i, h) in read.iter().enumerate() {
            write!(s, "\n        && F{i} == {h:#034x}").unwrap();
        }
        s += ";\n";
        if !self.theirs.is_empty() {
            s += "\n    /// A type re-exported from another crate would name that crate, not\n";
            s += "    /// the dependency.\n";
            s += "    #[test]\n    fn each_dependency_is_named_by_a_type_of_its_own() {\n";
            for (name, ty) in self.theirs {
                let defines = if (*name, *ty) == SERDE { "serde_core::".to_string() } else { ident(name) + "::" };
                writeln!(s, "        assert!(std::any::type_name::<{ty}>().starts_with({defines:?}), \"{{}}\", std::any::type_name::<{ty}>());").unwrap();
            }
            s += "    }\n";
        }
        s += "}\n";
        Ok((s, watch))
    }

    /// What besides the crate's files the answer is read from: its workspace's
    /// manifest and each folder held by its files, which a `build.rs` added to changes.
    /// And what Cargo says of each such folder that its own manifest may not (a fact of how it is compiled).
    fn dependencies(&self, dir: &std::path::Path) -> Result<(Vec<std::path::PathBuf>, Vec<String>), String> {
        let canon = |p: &std::path::Path| p.canonicalize().map_err(|e| format!("{}: {e}", p.display()));
        let manifest = canon(&dir.join("Cargo.toml"))?;
        // A build script runs under Cargo; what is not run by Cargo asks the Cargo that compiled it.
        let cargo = std::env::var_os("CARGO").or(option_env!("CARGO").map(Into::into)).ok_or("CARGO is not set: a build script runs under Cargo")?;
        // From the crate's folder, as a build script runs: the configuration Cargo reads is its.
        let out = std::process::Command::new(cargo)
            .current_dir(dir)
            // On Windows, Cargo cannot match a verbatim (canonicalized) path to
            // a workspace member outside its root. The working directory is this crate.
            .args(["metadata", "--no-deps", "--offline", "--format-version", "1", "--manifest-path", "Cargo.toml"])
            .output()
            .map_err(|e| format!("cargo metadata: {e}"))?;
        if !out.status.success() {
            return Err(format!("cargo metadata: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        let metadata = Json::read(std::str::from_utf8(&out.stdout).map_err(|e| format!("cargo metadata: {e}"))?)?;
        let packages = metadata.get("packages")?.array()?;
        let package = |manifest: &std::path::Path| -> Result<Option<&Json>, String> {
            for p in packages {
                if canon(std::path::Path::new(p.get("manifest_path")?.str()?))? == manifest {
                    return Ok(Some(p));
                }
            }
            Ok(None)
        };
        let mut deps = Vec::new();
        for d in package(&manifest)?.ok_or("cargo metadata does not list this crate")?.get("dependencies")?.array()? {
            let (kind, target) = dependency(d)?;
            // A build-dependency reaches the crate only through its build script, this
            // file, which writes code.rs from none of them.
            if kind != "normal" {
                continue;
            }
            let name = d.get("name")?.str()?;
            if d.get("rename")? != &Json::Null {
                return Err(format!("Cargo.toml: {name}: code() does not read a renamed dependency"));
            }
            if let Some(target) = target {
                return Err(format!("Cargo.toml: {name} ({target}): code() does not read one target's dependencies"));
            }
            deps.push((name, d));
        }
        deps.sort_by_key(|d| d.0);
        let mut named: Vec<&str> = self.ours.iter().copied().chain(self.theirs.iter().map(|t| t.0)).collect();
        named.sort();
        let listed: Vec<&str> = deps.iter().map(|d| d.0).collect();
        if named != listed {
            return Err(format!("build.rs names the dependencies {named:?} and Cargo.toml has {listed:?}: code() must hold each (build/code.rs in ink-core says how)"));
        }
        let root = canon(&std::path::Path::new(metadata.get("workspace_root")?.str()?).join("Cargo.toml"))?;
        let mut watch: Vec<std::path::PathBuf> = if root == manifest { vec![] } else { vec![relative(&manifest, &root)] };
        let held = self.also.iter().map(|a| canon(&dir.join(a))).collect::<Result<Vec<_>, _>>()?;
        let mut said = Vec::new();
        for (name, _) in self.theirs {
            let d = deps.iter().find(|d| d.0 == *name).unwrap().1;
            if crates_io(d)? {
                continue;
            }
            let (source, registry) = (d.get("source")?, d.get("registry")?);
            let Json::Null = source else {
                return Err(format!(
                    "Cargo.toml: {name} is not crates.io's (source {source:?}, registry {registry:?}), whose crates alone cannot change under one version, all a type holds of it: name it in `ours`, with a code() of its own"
                ));
            };
            // A folder, held by its files: only the plain shape, all of whose code is in them.
            let folder = canon(std::path::Path::new(d.get("path")?.str()?))?;
            let refuse = |why: &str| {
                Err(format!(
                    "Cargo.toml: {name} is a folder's ({}), whose source can change under its version, all a type holds of it: {why}, or name it in `ours`, with a code() of its own",
                    folder.display()
                ))
            };
            for part in ["Cargo.toml", "src"] {
                if !held.contains(&canon(&folder.join(part))?) {
                    return refuse(&format!("hold its {part} (`also`)"));
                }
            }
            let Some(p) = package(&folder.join("Cargo.toml"))? else { return refuse("make it a member of this workspace, where cargo metadata lists its targets") };
            let mut libs = Vec::new();
            for t in p.get("targets")?.array()? {
                match target(t)? {
                    "build script" => return refuse("it has a build script, which can read what code() does not hold"),
                    "library" => libs.push(std::path::PathBuf::from(t.get("src_path")?.str()?)),
                    _ => {}
                }
            }
            // As Cargo names it and itself, not a link to it: Rust reads a library's modules beside the path it is given.
            let lib = std::path::Path::new(p.get("manifest_path")?.str()?).with_file_name("src").join("lib.rs");
            if libs != [lib.clone()] || canon(&lib)? != folder.join("src/lib.rs") {
                return refuse("its library is not src/lib.rs");
            }
            // What its manifest may take from the workspace's (`edition.workspace = true`), which no file held says.
            let mut says = format!("{name}:");
            for key in ["version", "edition", "rust_version", "description", "authors", "homepage", "repository", "documentation", "license", "license_file", "readme"] {
                says += &format!(" {key}={:?}", p.get(key)?);
            }
            said.push(says);
            for d in p.get("dependencies")?.array()? {
                if dependency(d)?.0 != "dev" && !crates_io(d)? {
                    return refuse(&format!("its dependency {} is not crates.io's", d.get("name")?.str()?));
                }
            }
            watch.push(relative(&manifest, &folder));
        }
        Ok((watch, said))
    }

    fn files(&self, dir: &std::path::Path) -> Result<Vec<(String, std::path::PathBuf)>, String> {
        fn walk(name: &str, path: &std::path::Path, into: &mut Vec<(String, std::path::PathBuf)>) -> Result<(), String> {
            if !path.is_dir() {
                std::fs::metadata(path).map_err(|e| format!("{name}: {e}"))?;
                into.push((name.to_string(), path.to_path_buf()));
                return Ok(());
            }
            for entry in std::fs::read_dir(path).map_err(|e| format!("{name}: {e}"))? {
                let entry = entry.map_err(|e| format!("{name}: {e}"))?;
                let file = entry.file_name().to_str().ok_or_else(|| format!("{name}: a name that is not UTF-8"))?.to_string();
                if !file.starts_with('.') && !file.ends_with('~') {
                    walk(&format!("{name}/{file}"), &entry.path(), into)?;
                }
            }
            Ok(())
        }
        let mut files = Vec::new();
        for root in ["Cargo.toml", "src"].iter().chain(self.also) {
            walk(root, &dir.join(root), &mut files)?;
        }
        files.sort();
        files.dedup();
        Ok(files)
    }

    fn includes(dir: &std::path::Path, files: &[(String, std::path::PathBuf)]) -> Result<(), String> {
        let lexical = |p: &std::path::Path| {
            let mut out = std::path::PathBuf::new();
            for c in p.components() {
                match c {
                    std::path::Component::ParentDir => _ = out.pop(),
                    std::path::Component::CurDir => {}
                    c => out.push(c),
                }
            }
            out
        };
        let held: Vec<std::path::PathBuf> = files.iter().map(|(_, p)| lexical(p)).collect();
        let lib = std::fs::read_to_string(dir.join("src/lib.rs")).map_err(|e| format!("src/lib.rs: {e}"))?;
        if !lib.trim_end().ends_with(INCLUDED) {
            return Err(format!("src/lib.rs must end with `{INCLUDED}`"));
        }
        let check = |name: &str, path: &std::path::Path, line: &str, rest: &str| -> Result<(), String> {
            let rest = rest.trim_start();
            if line.trim() == INCLUDED {
                return Ok(());
            }
            let literal = rest.strip_prefix('"').and_then(|r| r.split_once('"')).map(|(l, _)| l).filter(|l| !l.contains('\\'));
            let Some(literal) = literal else { return Err(format!("{name}: `{}`: code() cannot tell what this includes", line.trim())) };
            let target = lexical(&path.parent().unwrap_or(dir).join(literal));
            if !held.contains(&target) {
                return Err(format!("{name} includes {literal}, which code() does not hold: name it in build.rs (`also`)"));
            }
            Ok(())
        };
        let word_start = |line: &str, at: usize| !line[..at].bytes().next_back().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
        for (name, path) in files.iter().filter(|(name, _)| name.ends_with(".rs")) {
            let text = std::fs::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
            for line in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
                for word in ["include_str", "include_bytes", "include"] {
                    for (at, _) in line.match_indices(word) {
                        if !word_start(line, at) {
                            continue;
                        }
                        let Some(after_bang) = line[at + word.len()..].trim_start().strip_prefix('!') else { continue };
                        let after_bang = after_bang.trim_start();
                        let Some(rest) = after_bang.strip_prefix(['(', '[', '{']) else { continue };
                        check(name, path, line, rest)?;
                    }
                }
                if line.contains("#[") || line.contains("#![") {
                    for (at, _) in line.match_indices("path") {
                        if !word_start(line, at) {
                            continue;
                        }
                        let Some(rest) = line[at + 4..].trim_start().strip_prefix('=') else { continue };
                        check(name, path, line, rest)?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// The one registry whose crates cannot change under a version (cargo metadata's
/// name for it, whichever protocol reads it).
const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";

/// Whether a dependency is crates.io's and names no registry: a name, even
/// "crates-io", is for configuration to resolve, which may not be this Cargo's.
fn crates_io(d: &Json) -> Result<bool, String> {
    Ok(d.get("source")? == &Json::Str(CRATES_IO.into()) && d.get("registry")? == &Json::Null)
}

/// A dependency's kind ("normal", "dev" or "build") and the target it is limited to.
pub fn dependency(d: &Json) -> Result<(&str, Option<&str>), String> {
    let kind = match d.get("kind")? {
        Json::Null => "normal",
        Json::Str(k) if k == "dev" || k == "build" => k.as_str(),
        k => return Err(format!("cargo metadata: a dependency of kind {k:?}")),
    };
    match d.get("target")? {
        Json::Null => Ok((kind, None)),
        Json::Str(t) => Ok((kind, Some(t.as_str()))),
        t => Err(format!("cargo metadata: a dependency for target {t:?}")),
    }
}

/// What a target is built as: a library, a build script, or what no dependent
/// is built on (a program, test, bench or example).
pub fn target(t: &Json) -> Result<&'static str, String> {
    let mut kinds = Vec::new();
    for k in t.get("kind")?.array()? {
        kinds.push(match k.str()? {
            "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro" => "library",
            "custom-build" => "build script",
            "bin" | "test" | "bench" | "example" => "other",
            k => return Err(format!("cargo metadata: a target of kind {k:?}")),
        });
    }
    kinds.dedup();
    if let [is] = kinds[..] { Ok(is) } else { Err(format!("cargo metadata: a target of kinds {kinds:?}")) }
}

/// `to` from the folder of `from`, both canonical: what Cargo reads relative to
/// the crate stays the same in another checkout sharing its target folder.
fn relative(from: &std::path::Path, to: &std::path::Path) -> std::path::PathBuf {
    let (from, to): (Vec<_>, Vec<_>) = (from.parent().unwrap().components().collect(), to.components().collect());
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    std::iter::repeat_n(std::path::Component::ParentDir, from.len() - same).chain(to[same..].iter().copied()).collect()
}

/// A JSON value (RFC 8259), as cargo metadata writes it.
#[derive(PartialEq, Debug)]
pub enum Json {
    Null,
    Bool(bool),
    Number(String),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn read(text: &str) -> Result<Json, String> {
        let mut at = 0;
        let value = Self::value(text.as_bytes(), &mut at)?;
        Self::space(text.as_bytes(), &mut at);
        if at == text.len() { Ok(value) } else { Err(format!("JSON: more after the value, at byte {at}")) }
    }

    fn get(&self, key: &str) -> Result<&Json, String> {
        let Json::Object(fields) = self else { return Err(format!("JSON: `{key}` of what is not an object")) };
        fields.iter().find(|(k, _)| k == key).map(|(_, v)| v).ok_or_else(|| format!("JSON: no `{key}`"))
    }

    fn str(&self) -> Result<&str, String> {
        if let Json::Str(s) = self { Ok(s) } else { Err(format!("JSON: {self:?} is not a string")) }
    }

    fn array(&self) -> Result<&[Json], String> {
        if let Json::Array(a) = self { Ok(a) } else { Err(format!("JSON: {self:?} is not an array")) }
    }

    fn space(b: &[u8], at: &mut usize) {
        while b.get(*at).is_some_and(|c| b" \t\n\r".contains(c)) {
            *at += 1;
        }
    }

    fn value(b: &[u8], at: &mut usize) -> Result<Json, String> {
        let wrong = |at: usize| format!("JSON: not a value at byte {at}");
        Self::space(b, at);
        match b.get(*at) {
            Some(b'n' | b't' | b'f') => {
                let words = [("null", Json::Null), ("true", Json::Bool(true)), ("false", Json::Bool(false))];
                let (w, v) = words.into_iter().find(|(w, _)| b[*at..].starts_with(w.as_bytes())).ok_or_else(|| wrong(*at))?;
                *at += w.len();
                Ok(v)
            }
            Some(b'"') => Self::string(b, at).map(Json::Str),
            Some(&open @ (b'[' | b'{')) => {
                let (close, mut items, mut fields) = (if open == b'[' { b']' } else { b'}' }, Vec::new(), Vec::<(String, Json)>::new());
                *at += 1;
                Self::space(b, at);
                if b.get(*at) == Some(&close) {
                    *at += 1;
                } else {
                    loop {
                        if open == b'[' {
                            items.push(Self::value(b, at)?);
                        } else {
                            Self::space(b, at);
                            let key = Self::string(b, at)?;
                            Self::space(b, at);
                            if b.get(*at) != Some(&b':') || fields.iter().any(|(k, _)| *k == key) {
                                return Err(wrong(*at));
                            }
                            *at += 1;
                            fields.push((key, Self::value(b, at)?));
                        }
                        Self::space(b, at);
                        *at += 1;
                        match b.get(*at - 1) {
                            Some(b',') => {}
                            Some(&c) if c == close => break,
                            _ => return Err(wrong(*at - 1)),
                        }
                    }
                }
                Ok(if open == b'[' { Json::Array(items) } else { Json::Object(fields) })
            }
            // Kept as written: no number cargo metadata writes is read.
            Some(b'-' | b'0'..=b'9') => {
                let start = *at;
                while b.get(*at).is_some_and(|c| c.is_ascii_digit() || b"-+.eE".contains(c)) {
                    *at += 1;
                }
                Ok(Json::Number(String::from_utf8(b[start..*at].to_vec()).unwrap()))
            }
            _ => Err(wrong(*at)),
        }
    }

    fn string(b: &[u8], at: &mut usize) -> Result<String, String> {
        let wrong = |at: usize| format!("JSON: not a string at byte {at}");
        if b.get(*at) != Some(&b'"') {
            return Err(wrong(*at));
        }
        *at += 1;
        let mut s = Vec::new();
        loop {
            let c = *b.get(*at).ok_or_else(|| wrong(*at))?;
            *at += 1;
            match c {
                b'"' => return String::from_utf8(s).map_err(|_| wrong(*at)),
                0..0x20 => return Err(wrong(*at - 1)),
                b'\\' => {
                    let e = *b.get(*at).ok_or_else(|| wrong(*at))?;
                    *at += 1;
                    let c = match e {
                        b'"' | b'\\' | b'/' => e as char,
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        // A control character: cargo metadata writes the rest as they are.
                        b'u' => {
                            let hex = b.get(*at..*at + 4).and_then(|h| std::str::from_utf8(h).ok()).filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()));
                            *at += 4;
                            hex.and_then(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap())).ok_or_else(|| wrong(*at - 4))?
                        }
                        _ => return Err(wrong(*at - 1)),
                    };
                    s.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                c => s.push(c),
            }
        }
    }
}

const INCLUDED: &str = "include!(concat!(env!(\"OUT_DIR\"), \"/code.rs\"));";

const HASH: &str = include_str!("hash.rs");

const PROGRAM: &str = r#"
pub fn program() -> u128 {
    use std::hash::{BuildHasher, Hasher};
    let running = if cfg!(target_os = "linux") { std::fs::read("/proc/self/exe") } else { std::env::current_exe().and_then(std::fs::read) };
    running.map_or_else(|_| with(std::hash::RandomState::new().build_hasher().finish() as u128, std::process::id() as u128), |b| hash(&b))
}

"#;
