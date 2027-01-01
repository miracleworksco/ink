use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let mut found: Vec<(String, String, Option<String>)> = std::env::vars()
        .filter_map(|(k, v)| {
            let links = k.strip_prefix("DEP_")?.strip_suffix("_PACKAGE")?.to_string();
            let spec = std::env::var(format!("DEP_{links}_SPEC")).ok();
            Some((links, v, spec))
        })
        .collect();
    found.sort();
    let list: String = found.iter().map(|(_, p, _)| format!("&{p}, ")).collect();
    std::fs::write(out.join("packages.rs"), format!("&[{list}]")).unwrap();
    let mut spec = String::new();
    for f in found.iter().filter_map(|(_, _, s)| s.as_ref()) {
        let text = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("{f}: {e}"));
        spec.push_str(&format!("\n\n{}\n", text.trim_end()));
        println!("cargo::rerun-if-changed={f}");
    }
    std::fs::write(out.join("ADDED.md"), spec).unwrap();
}
