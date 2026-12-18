//! A pack of fits baked ahead (ink_open/cache.rs `Layers`): each `.ink` given (a folder: every one
//! beneath it) opened and fitted whole into PACK, a part smaller than most assemblies at their
//! scale (`assembly_fit_mm`) rather than its own finer one, so a part fitted once is found by every
//! assembly that places it, on any machine and by any build with the same `FIT_VERSION` (a lone
//! part's own fit, at 1/8 mm, was 240 MB). Each body a file defines is opened on its own too, as an
//! assembly may place one its file's own root does not (a motor's housing, rotor and light pipe).
//! Their paints' cells and formula windows are kept too; their motion, an assembly's own, is not.
//! A pack is read where an open looks for one: `.fit-cache` beside a catalog's `parts`, or a folder
//! named in `$INK_CATALOG_FIT_CACHE`.
//!
//! `--verify`: each opened instead in a cache of its own left empty, PACK its only pack: how many
//! of its fitted bodies the pack held, and the fit's seconds.
//!
//! Usage:
//!   cargo run --release --example prebake_fits -- PACK FILE.ink|DIR... [--verify]

use ink_viewport::ink_open::{self, BodyCache, Options};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn inks(p: &Path, out: &mut Vec<PathBuf>) {
    if p.is_dir() {
        let mut kids: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
        kids.sort();
        for k in kids.iter().filter(|k| !k.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))) {
            inks(k, out);
        }
    } else if p.extension().is_some_and(|e| e == "ink") {
        out.push(p.to_path_buf());
    }
}

/// Every motion table under `dir`: an assembly's own.
fn drop_motion(dir: &Path) {
    for sub in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(sub.path()).into_iter().flatten().flatten() {
            if f.path().extension().is_some_and(|e| e == "motion") {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
}

/// The bodies `file` itself defines.
fn own_bodies(file: &Path) -> Vec<String> {
    let Ok(at) = file.canonicalize() else { return Vec::new() };
    let roots: Vec<PathBuf> = ink_open::import_root(&at).into_iter().collect();
    let Ok(doc) = ink::load_file_importing(&at, &[], &roots) else { return Vec::new() };
    // (Its file named from its import root, if it has one.)
    doc.bodies.iter().filter(|b| at.ends_with(&*b.file)).map(|b| b.name.clone()).collect()
}

fn main() -> Result<(), String> {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    let verify = a.iter().position(|x| x == "--verify").map(|k| a.remove(k)).is_some();
    let (pack, given) = a.split_first().ok_or("prebake_fits PACK FILE.ink|DIR... [--verify]")?;
    let pack = PathBuf::from(pack);
    let mut files = Vec::new();
    given.iter().for_each(|g| inks(Path::new(g), &mut files));
    if files.is_empty() {
        return Err("no .ink files given".into());
    }
    let o = Options { fit_in_background: false, fit_seconds: 0.0, ..Options::default() };
    let assembly = ink_open::assembly_fit_mm(o.fit_grid);
    let empty = std::env::temp_dir().join(format!("prebake-fits-{}", std::process::id()));
    if verify {
        // (Before any thread: the open reads it.)
        unsafe { std::env::set_var("INK_CATALOG_FIT_CACHE", &pack) };
    } else {
        std::fs::create_dir_all(&pack).map_err(|e| format!("{}: {e}", pack.display()))?;
    }
    let (mut found, mut fitted, mut failed) = (0, 0, 0);
    let began = Instant::now();
    for f in &files {
        let t = Instant::now();
        let r = if verify {
            let _ = std::fs::remove_dir_all(&empty);
            ink_open::open_cached(f, &o, Some(&BodyCache::with_disk(empty.clone())))
        } else {
            let bake = |target: Option<String>| {
                let o = Options { target, ..o.clone() };
                let x = ink_open::open_cached(f, &Options { fit: false, ..o.clone() }, None)?;
                ink_open::open_cached(f, &Options { fit_mm: Some(x.fit.mm.max(assembly)), ..o }, Some(&BodyCache::with_disk(pack.clone())))
            };
            bake(None).inspect(|_| {
                for b in own_bodies(f) {
                    if let Err(e) = bake(Some(b.clone())) {
                        eprintln!("{} {b}: {e}", f.display());
                    }
                }
            })
        };
        match r {
            Ok(x) => {
                let reused = if verify { x.fit.cache.reused } else { 0 };
                (found, fitted) = (found + reused, fitted + x.fit.bodies);
                println!(
                    "{{\"file\":{:?},\"fitted\":{},\"in_pack\":{},\"fit_mm\":{},\"fit_s\":{:.3},\"open_s\":{:.3}}}",
                    f.display().to_string(),
                    x.fit.bodies,
                    reused,
                    x.fit.mm,
                    x.fit.seconds,
                    t.elapsed().as_secs_f64()
                );
            }
            Err(e) => {
                failed += 1;
                eprintln!("{}: {e}", f.display());
            }
        }
        if !verify {
            drop_motion(&pack);
        }
    }
    let _ = std::fs::remove_dir_all(&empty);
    if verify {
        println!("{{\"files\":{},\"failed\":{failed},\"fitted\":{fitted},\"in_pack\":{found},\"seconds\":{:.1}}}", files.len(), began.elapsed().as_secs_f64());
    } else {
        println!(
            "{{\"files\":{},\"failed\":{failed},\"fitted\":{fitted},\"seconds\":{:.1},\"pack\":{:?}}}",
            files.len(),
            began.elapsed().as_secs_f64(),
            pack.display().to_string()
        );
    }
    Ok(())
}
