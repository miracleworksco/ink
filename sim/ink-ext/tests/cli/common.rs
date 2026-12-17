// Included by path from sibling crates that use subsets of these helpers.
#![allow(dead_code)]

#[path = "../../../../kernel/crates/ink-cli/tests/cli/common.rs"]
mod kernel;
pub use kernel::*;

#[path = "roots.rs"]
mod roots;
pub use crate::INK;
pub use roots::{KERNEL, ROOT};

pub fn kernel_fixture(name: &str) -> String {
    format!("{KERNEL}/tests/fixtures/{name}")
}

pub fn num(v: &serde_json::Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

/// Whether this host has a Vulkan (GPU or Mesa lavapipe), Metal, or DX12
/// driver installed: mirrors `ink-lbm/tests/cpu.rs` so headless Linux CPU
/// sandboxes without `mesa-vulkan-drivers` skip only GPU-requiring `ink flow`
/// executions while hosts with any driver (including CI and GPUs) run them.
pub fn has_vulkan_driver() -> bool {
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("VK_ICD_FILENAMES").is_some() || std::env::var_os("VK_DRIVER_FILES").is_some() || std::env::var_os("VK_ADD_DRIVER_FILES").is_some() {
            return true;
        }
        ["/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d", "/usr/local/share/vulkan/icd.d"]
            .iter()
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flatten()
            .flatten()
            .any(|e| e.path().extension().is_some_and(|x| x == "json"))
    }
}
