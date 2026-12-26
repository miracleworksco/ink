//! `ink::load_file_importing` timed: the first load in a process, the same file loaded again, and
//! the file loaded after an edit to it alone (a comment appended, its imports untouched), N times,
//! interleaved. Each load after the first starts from where the last left its imports (a kept
//! copy, `warm` in ink-lang); with --check, each is also loaded from the start (`INK_NO_CACHE`,
//! which keeps nothing) and must make the same nodes, bodies, instances, params, warnings, sources
//! and files read. The edits are to a copy beside the file, removed after.
//!
//! Usage:
//!   cargo run --profile fast -p ink-ext --example load_times -- MODEL.ink [N] [--check] [IMPORT_DIR ...]
//!
//! With N = 0, MODEL.ink itself is loaded once, as a fresh process opening it does (no copy, no edits).

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Everything a load makes, in the order it made it.
fn made(d: &ink_ext::lang::Doc) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (shapes(d), &d.load_warnings, d.sources(), d.files_read()).hash(&mut h);
    h.finish()
}

/// What a load makes but the names of the files it read (the copy loaded is named for its
/// process): the same across processes and builds that make the same document.
fn shapes(d: &ink_ext::lang::Doc) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{:?}", d.g.nodes).hash(&mut h);
    for b in &d.bodies {
        (&b.name, b.shape).hash(&mut h);
    }
    for a in &d.assemblies {
        for i in &a.instances {
            (&a.name, &i.name, &i.child, format!("{:?}", i.at)).hash(&mut h);
        }
    }
    for p in &d.params {
        (&p.name, p.default.to_bits()).hash(&mut h);
    }
    h.finish()
}

/// What a load's bodies and placements are, whatever else is in its graph or where: a first load, which samples and
/// settles what later ones find in the cache, leaves nodes behind that nothing reads.
fn means(d: &ink_ext::lang::Doc) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let params: Vec<f64> = d.params.iter().map(|p| p.default).collect();
    let placed = d.assemblies.iter().flat_map(|a| &a.instances).flat_map(|i| i.at.r.into_iter().flatten().chain(i.at.t));
    let roots: Vec<u32> = d.bodies.iter().map(|b| b.shape).chain(placed).collect();
    d.g.fingerprint_roots(&roots, &params, true).hash(&mut h);
    (&d.load_warnings, d.asserts.iter().map(|a| (&a.name, &a.text)).collect::<Vec<_>>()).hash(&mut h);
    h.finish()
}

fn load(path: &Path, dirs: &[PathBuf], keep: bool) -> Result<(f64, ink_ext::lang::Doc), String> {
    // SAFETY: this program loads on its main thread alone, and reads no other variable as it sets this one.
    unsafe {
        if keep {
            std::env::remove_var("INK_NO_CACHE");
        } else {
            std::env::set_var("INK_NO_CACHE", "1");
        }
    }
    let t = Instant::now();
    let d = ink_ext::load_file_importing(path, &[], dirs).map_err(|e| e.message)?;
    Ok((t.elapsed().as_secs_f64() * 1e3, d))
}

fn main() -> Result<(), String> {
    let a: Vec<String> = std::env::args().collect();
    let model = PathBuf::from(a.get(1).ok_or("load_times MODEL.ink [N] [--check] [IMPORT_DIR ...]")?);
    let n: usize = a.get(2).map_or(Ok(5), |s| s.parse()).map_err(|e| format!("N: {e}"))?;
    let check = a.iter().any(|s| s == "--check");
    let dirs: Vec<PathBuf> = a.iter().skip(3).filter(|s| *s != "--check").map(PathBuf::from).collect();
    if n == 0 {
        // The file itself, as an open of it loads it: its last load's hints (`profile::prefetch`) are its own.
        let (ms, d) = load(&model, &dirs, true)?;
        println!(
            "{{\"what\":\"open\",\"ms\":{ms:.1},\"files\":{},\"nodes\":{},\"shapes\":\"{:016x}\",\"means\":\"{:016x}\"}}",
            d.files_read().len(),
            d.g.nodes.len(),
            shapes(&d),
            means(&d)
        );
        return Ok(());
    }
    let text = std::fs::read_to_string(&model).map_err(|e| format!("{}: {e}", model.display()))?;
    let copy = model.with_file_name(format!(".load-times-{}.ink", std::process::id()));
    std::fs::write(&copy, &text).map_err(|e| e.to_string())?;
    let run = || -> Result<(), String> {
        let (ms, d) = load(&copy, &dirs, true)?;
        println!("{{\"what\":\"cold\",\"ms\":{ms:.1},\"files\":{},\"nodes\":{},\"shapes\":\"{:016x}\"}}", d.files_read().len(), d.g.nodes.len(), shapes(&d));
        drop(d);
        for i in 0..n {
            for (what, edit) in [("same", None), ("edited", Some(i))] {
                if let Some(i) = edit {
                    std::fs::write(&copy, format!("{text}\n; edit {i}\n")).map_err(|e| e.to_string())?;
                }
                let (ms, d) = load(&copy, &dirs, true)?;
                let same = if check { Some(made(&d) == made(&load(&copy, &dirs, false)?.1)) } else { None };
                println!("{{\"what\":\"{what}\",\"ms\":{ms:.1},\"same_as_cold\":{}}}", same.map_or("null".into(), |s| s.to_string()));
                if same == Some(false) {
                    return Err(format!("{what} load {i} made other than a load from the start"));
                }
            }
        }
        Ok(())
    };
    let r = run();
    _ = std::fs::remove_file(&copy);
    r
}
