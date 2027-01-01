// Cargo passes build-script metadata only to direct dependents, via `links` (Cargo.toml).
include!("../../kernel/crates/ink-core/build/code.rs");

fn main() {
    println!("cargo::metadata=package=ink_parts::Parts");
    println!("cargo::metadata=spec={}/../docs/PARTS.md", env!("CARGO_MANIFEST_DIR"));
    // `code()`, what keys the search index and the export (search.rs): every
    // Cargo.toml dependency, and ink-parts-search's source, which makes their
    // lines and has no `code()` of its own (its rayon is optional).
    Code {
        also: &["../parts-search/Cargo.toml", "../parts-search/src"],
        ours: &["ink"],
        theirs: &[("ink-parts-search", "ink_parts_search::Part"), ("rayon", "rayon::iter::Empty<()>"), ("serde_json", "serde_json::Value"), ("libc", "libc::timespec")],
    }
    .write();
}
