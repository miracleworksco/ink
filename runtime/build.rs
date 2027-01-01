//! Turn the shipped plugins' descriptions into static Rust data. No JSON or filesystem work at startup.
//! Every `../plugins/NAME/*.ink-plugin.json` becomes a `Description` named for its command
//! (`ink print`'s is `PRINT`); lib.rs binds the ones built in.
use serde_json::Value;
use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::{env, fs};

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())).map(|e| e.unwrap().path())
}

fn main() {
    // Cargo watches a directory whole, so a new manifest is found too.
    println!("cargo::rerun-if-changed=../plugins");
    let mut paths = Vec::new();
    for dir in entries(Path::new("../plugins")).filter(|p| p.is_dir()) {
        paths.extend(entries(&dir).filter(|p| p.to_string_lossy().ends_with(".ink-plugin.json")));
    }
    paths.sort();

    let (mut out, mut manifests, mut names) = (String::new(), String::new(), BTreeSet::new());
    for path in paths {
        // `/` on every host: these are also repository paths.
        let file = path.strip_prefix("..").unwrap().to_string_lossy().replace('\\', "/");
        let path = path.display();
        let manifest: Value = serde_json::from_slice(&fs::read(format!("../{file}")).unwrap()).unwrap_or_else(|e| panic!("{path}: {e}"));
        let [command] = manifest["commands"].as_array().map(Vec::as_slice).unwrap_or_default() else { panic!("{path}: expected one command") };
        let required = |v: &Value, key: &str| v[key].as_str().unwrap_or_else(|| panic!("{path}: missing {key}")).to_owned();
        let name = required(command, "name");
        assert!(names.insert(name.clone()), "{path}: a second manifest for command {name}");
        // An old name of another command: it runs, and no list for people has it.
        let now = command["now"].as_str();
        let summary = required(&manifest, "summary");
        let section = required(&manifest, "spec_section");
        let help = required(command, "help");
        let read_help = command["read_help"].as_str().unwrap_or_default();
        let write_help = command["write_help"].as_str().unwrap_or_default();
        let strings = |key: &str| serde_json::from_value::<Vec<String>>(command[key].clone()).unwrap_or_else(|e| panic!("{path}: {key}: {e}"));
        let writes = match command["writes"].as_str().unwrap_or("no") {
            "yes" => "BuiltinWrites::Yes".into(),
            "no" => "BuiltinWrites::No".into(),
            "by_action" => format!("BuiltinWrites::ByAction {{writes: &{:?}, reads: Some(&{:?})}}", strings("writes_when_action"), strings("reads_when_action")),
            other => panic!("{path}: invalid writes {other}"),
        };
        let reads_words = command["reads_words"] == true;
        let image_fields = if command.get("image_fields").is_some() { strings("image_fields") } else { Vec::new() };

        // Not every plugin is built in (`hw`), nor in every build (`step`).
        writeln!(
            out,
            "#[allow(dead_code)]
        const {}: Description = Description {{
            name: {name:?}, now: {now:?}, summary: {summary:?}, section: {section:?},
            help: {help:?}, read_help: {read_help:?}, write_help: {write_help:?},
            writes: {writes}, reads_words: {reads_words}, image_fields: &{image_fields:?},
        }};",
            name.to_uppercase().replace('-', "_")
        )
        .unwrap();
        writeln!(manifests, "({name:?}, \"ink/{file}\", include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../{file}\"))),").unwrap();
    }
    // Command, repository path and text of each, for the tests.
    writeln!(out, "#[cfg(test)]\nconst MANIFESTS: &[(&str, &str, &str)] = &[\n{manifests}];").unwrap();
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("descriptions.rs"), out).unwrap();
}
