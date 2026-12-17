// The package this crate is, for a distribution depending on it
// (ink-ext/build.rs): its value and its part of the language
// reference. Cargo hands a build script's metadata only to those of the
// crates depending on it, through `links` (Cargo.toml).
include!("../../kernel/crates/ink-core/build/code.rs");

fn main() {
    println!("cargo::metadata=package=ink_flow::Flow");
    println!("cargo::metadata=spec={}/../docs/FLOW.md", env!("CARGO_MANIFEST_DIR"));
    Code {
        also: &["../examples/pipe.ink"],
        ours: &["ink-core", "ink-kernel", "ink-lang", "ink-lbm"],
        theirs: &[("rayon", "rayon::iter::Empty<()>"), ("serde_json", "serde_json::Value")],
    }
    .write();
}
