fn main() {
    println!("cargo::metadata=package=ink_share::Share");
    println!("cargo::metadata=spec={}/../docs/SHARE.md", env!("CARGO_MANIFEST_DIR"));
}
