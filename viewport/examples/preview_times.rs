//! Time to the first drawable preview of a progressive open, and to its exact geometry.
//!
//! `cargo run --release --example preview_times -- FILE...` (with `RAYON_NUM_THREADS` set to
//! match the app; `INK_OPEN_TIMING=1` adds stage timings). Each file opens cold (an empty
//! in-memory cache, no disk layer), then again warm on the same cache. Run with an empty
//! `INK_CACHE_DIR` for a truly cold open (the kernel stores its answers there). `bundle_hash`
//! names the exact bundle, so two builds can be compared byte for byte.
use ink_viewport::bundle;
use ink_viewport::ink_open::{self, BodyCache, Options, PreviewFrame};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// What the app's loader asks for (`ink-engine` loader.rs `PREVIEW_SECONDS`).
const PREVIEW_SECONDS: f64 = 0.15;

fn main() {
    let files: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    assert!(!files.is_empty(), "usage: preview_times FILE...");
    let o = Options { fit_seconds: 0.0, ..Default::default() };
    for f in &files {
        let cache = BodyCache::new();
        for pass in ["cold", "warm"] {
            let cancel = Arc::new(AtomicBool::new(false));
            let t = Instant::now();
            let mut first: Option<(f64, usize)> = None;
            let mut batches = 0usize;
            let opened = ink_open::open_progressive(f, &o, &cache, PREVIEW_SECONDS, &cancel, &|_| {}, |frame| {
                match frame {
                    PreviewFrame::First(p) => {
                        let pending = p.fit.pending;
                        p.scene()?;
                        first = Some((t.elapsed().as_secs_f64(), pending))
                    }
                    PreviewFrame::Fitted(_) => batches += 1,
                }
                Ok(())
            })
            .expect("opens");
            let exact = t.elapsed().as_secs_f64();
            let scene = Instant::now();
            let labels = opened.labels.clone();
            let (s, tables, motion) = opened.scene().expect("a scene");
            let (bytes, _) = bundle::encode("model", &labels, &s, &tables, motion.as_ref(), bundle::Frame::Plain).expect("a bundle");
            let mut h = std::hash::DefaultHasher::new();
            bytes.hash(&mut h);
            let (first_s, pending) = first.unwrap_or((exact, 0));
            println!(
                "{{\"file\":{:?},\"pass\":\"{pass}\",\"first_s\":{first_s:.3},\"pending\":{pending},\"batches\":{batches},\"exact_s\":{exact:.3},\"scene_s\":{:.3},\"boxes\":{},\"bundle_bytes\":{},\"bundle_hash\":\"{:016x}\"}}",
                f.file_stem().unwrap_or_default(),
                scene.elapsed().as_secs_f64(),
                s.boxes,
                bytes.len(),
                h.finish()
            );
        }
    }
}
