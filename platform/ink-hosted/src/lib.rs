use ink::lang;

const ADDED: &[&'static dyn lang::Package] = include!(concat!(env!("OUT_DIR"), "/packages.rs"));
const ADDED_SPEC: &str = include_str!(concat!(env!("OUT_DIR"), "/ADDED.md"));

pub fn registry() -> &'static lang::Registry {
    static REGISTRY: std::sync::OnceLock<lang::Registry> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| ink_ext::registry_with(ADDED))
}

pub fn spec() -> &'static str {
    static SPEC: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SPEC.get_or_init(|| format!("{}{ADDED_SPEC}", ink_ext::SPEC.trim_end()))
}

/// Distribution version banner (`ink-hosted <ver> share <N>`); `ink_cli` appends the kernel version.
pub fn version_string() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| format!("ink-hosted {} share {}", env!("CARGO_PKG_VERSION"), ink_share::VERSION))
}

/// A missing identity makes even a warm load read the entire executable.
#[test]
fn every_package_says_its_code() {
    for package in registry().packages {
        assert!(package.code().is_some(), "{}", package.name());
    }
    assert!(registry().code().is_some());
}
