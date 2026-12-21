//! The CPU side of a warm reload, phase by phase: open, scene, bundle; then the same file again,
//! then with one edit (FIND -> REPLACE in FILE, put back after), then with the edit undone. Each
//! reload after the first patches the scene before where it can (`Opened::scene_after`), and is
//! sent as the delta from it (`bundle::encode_delta`). Each bundle and delta gzipped and plain;
//! each delta with its motion's tables sent, and kept where the client holds the same. Each
//! bundle's formula shader texts (`wgsl_*`): how many, their size, and how many the bundle before
//! had byte for byte (a browser's pipelines are keyed by their text: kept, none made again).
//!
//! INK_RELOAD_WHOLE=1 builds each scene whole (no patch), as the engine does after an edit no
//! patch takes (a painted body, one with refused boxes, ...); INK_RELOAD_FIT_SECONDS (0) is each
//! open's fitting budget, so an edited body is fitted before its scene is built, not drawn from
//! its formula meanwhile.
//!
//! Usage:
//!   INK_OPEN_TIMING=1 cargo run --release --example reload_times -- MODEL.ink [FILE FIND REPLACE]

use ink_viewport::bundle::Frame;
use ink_viewport::ink_open::cache::BodyKeys;
use ink_viewport::ink_open::{self, BodyCache, Options};
use ink_viewport::motion::Table;
use ink_viewport::scene::Scene;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

type Before = Option<(Scene, BodyKeys, Option<Table>, Vec<String>)>;

/// The formula shader texts a bundle carries (bundle.rs `fixed_manifest`).
fn formula_texts(bundle: &[u8]) -> Result<Vec<String>, String> {
    let manifest = ink_viewport::bundle::decode(bundle)?.2;
    let texts = ["compiled_groups", "compiled_paint", "compiled_empty"].map(|k| &manifest[k]).into_iter().chain([&manifest["hybrid"]["moving"]]);
    Ok(texts.flat_map(|v| v.as_array().cloned().unwrap_or_else(|| vec![v.clone()])).filter_map(|t| t.as_str().map(str::to_owned)).collect())
}

fn reload(what: &str, path: &Path, cache: &BodyCache, prev: &mut Before) -> Result<(), String> {
    let seconds = |v: &str| std::env::var(v).ok().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let o = Options { fit_in_background: false, fit_seconds: seconds("INK_RELOAD_FIT_SECONDS"), ..Default::default() };
    let t = Instant::now();
    let opened = ink_open::open_cached(path, &o, Some(cache))?;
    let open_ms = ms(t);
    let (labels, keys) = (opened.labels.clone(), opened.keys.clone());
    let before = prev.take();
    let whole = std::env::var_os("INK_RELOAD_WHOLE").is_some();
    let t = Instant::now();
    // (Copied, as the engine does: the scene before is served until this one is.)
    let (scene, tables, motion, patch) = opened.scene_after(before.as_ref().filter(|_| !whole).map(|(s, k, _, _)| (s.clone(), k)))?;
    let scene_ms = ms(t);
    let mut timed = Vec::new();
    let mut geo = 0;
    let mut texts = Vec::new();
    for (name, frame) in [("gz", Frame::Gzipped), ("plain", Frame::Plain)] {
        let t = Instant::now();
        let (bytes, g) = ink_viewport::bundle::encode("model", &labels, &scene, &tables, motion.as_ref(), frame)?;
        geo = g;
        timed.push(format!("\"bundle_{name}_ms\":{:.1},\"bundle_{name}_mb\":{:.2}", ms(t), bytes.len() as f64 / 1e6));
        if frame == Frame::Plain {
            texts = formula_texts(&bytes)?;
        }
    }
    let kept = before.as_ref().map_or(0, |b| texts.iter().filter(|t| b.3.contains(t)).count());
    let text_mb = texts.iter().map(String::len).sum::<usize>() as f64 / 1e6;
    timed.push(format!("\"wgsl_texts\":{},\"wgsl_mb\":{text_mb:.2},\"wgsl_kept\":{kept}", texts.len()));
    if let Some(p) = &patch {
        let held = before.as_ref().map(|(_, _, m, _)| m.as_ref());
        for (name, frame, held) in [("gz", Frame::Gzipped, None), ("plain", Frame::Plain, None), ("plain_kept", Frame::Plain, held)] {
            let t = Instant::now();
            let delta = ink_viewport::bundle::encode_delta(1, 2, p, "model", &labels, &scene, &tables, motion.as_ref(), held, frame)?;
            let kept = ink_viewport::bundle::decode(&delta)?.2.get("motion_kept").is_some();
            timed.push(format!("\"delta_{name}_ms\":{:.1},\"delta_{name}_kb\":{:.1},\"delta_{name}_kept\":{kept}", ms(t), delta.len() as f64 / 1e3));
        }
    }
    println!(
        "{{\"what\":{what:?},\"open_ms\":{open_ms:.1},\"scene_ms\":{scene_ms:.1},\"patched\":{},\"patch_words\":{},{},\"bodies\":{},\"instances\":{},\"boxes\":{},\"geo_mb\":{:.2}}}",
        patch.is_some(),
        patch.as_ref().map_or(0, |p| p.words.len()),
        timed.join(","),
        scene.shown.len(),
        scene.inst_body.len(),
        scene.boxes,
        geo as f64 / 1e6
    );
    *prev = Some((scene, keys, motion, texts));
    Ok(())
}

fn main() -> Result<(), String> {
    let a: Vec<String> = std::env::args().collect();
    let model = PathBuf::from(a.get(1).ok_or("reload_times MODEL.ink [FILE FIND REPLACE]")?);
    let cache = BodyCache::persistent();
    let mut prev = None;
    reload("first open", &model, &cache, &mut prev)?;
    reload("opened again", &model, &cache, &mut prev)?;
    let (Some(file), Some(find), Some(replace)) = (a.get(2), a.get(3), a.get(4)) else { return Ok(()) };
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    if !text.contains(find.as_str()) {
        return Err(format!("{find:?} is not in {file}"));
    }
    std::fs::write(file, text.replacen(find.as_str(), replace, 1)).map_err(|e| e.to_string())?;
    let edited = reload("edited", &model, &cache, &mut prev);
    std::fs::write(file, &text).map_err(|e| e.to_string())?;
    edited?;
    reload("edit undone", &model, &cache, &mut prev)
}
