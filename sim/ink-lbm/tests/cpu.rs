//! Flow without a GPU: the same kernels on Mesa's lavapipe (llvmpipe), as a
//! host with no GPU runs them. This file holds one test: a process
//! enumerates its adapters once, keeping those INK_GPU names.
// test: gpu

mod common;
use common::*;
use ink_lbm::solve;

/// A duct with a velocity inlet runs on lavapipe and delivers its
/// velocity. Every flow there was refused before it ran while the step
/// bound more storage buffers (90) than wgpu gives lavapipe (48).
#[test]
fn a_flow_runs_on_the_cpu() {
    // SAFETY: the test is its process's only one, and no thread has read
    // the environment yet.
    unsafe { std::env::set_var("INK_GPU", "llvmpipe") };
    // A machine with no lavapipe installed (no lvp ICD among Vulkan's driver
    // lists) cannot run this: it says so and passes, where one with it
    // installed and holding no lattice fails.
    let lists = ["/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d", "/usr/local/share/vulkan/icd.d"];
    let lavapipe = lists.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().any(|e| e.file_name().to_string_lossy().starts_with("lvp_icd"));
    if !lavapipe && std::env::var_os("VK_ICD_FILENAMES").is_none() {
        eprintln!("skipped: no lavapipe on this machine (no lvp_icd*.json in {}); install Mesa's lavapipe (vulkan-swrast) to run it", lists.join(", "));
        return;
    }
    if let Err(e) = ink_lbm::gpu_available() {
        panic!("lavapipe (Mesa's Vulkan driver on the CPU, which runs flow where there is no GPU) holds no lattice: {e}");
    }
    let s = velocity_duct();
    let sol = solve(&s, &ctx()).unwrap();
    let r = &sol.report;
    let p = &r.ports[0];
    // its edge's density: 1 + 3 p / (rho c^2)
    let c = r.lattice.unwrap().dx / r.lattice.unwrap().dt * 1e-3;
    let rho = 1.0 + 3.0 * p.pressure / (1000.0 * c * c);
    eprintln!("on {}: {} mm^3/s against {} (10 mm/s over 16 mm^2 at density {rho:.5}); steady {}", r.adapter, p.flow, 160.0 * rho, r.converged);
    assert!(r.adapter.contains("llvmpipe"), "ran on {}", r.adapter);
    assert!(r.converged && (p.flow / (160.0 * rho) - 1.0).abs() < 1e-3, "{} mm^3/s", p.flow);
}
