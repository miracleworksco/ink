macro_rules! each {
    ($x:expr) => {{
        #[cfg(feature = "par")]
        let it = $x.par_iter();
        #[cfg(not(feature = "par"))]
        let it = $x.iter();
        it
    }};
}

mod intent;
mod pack;
mod part;
mod query;
mod record;
mod score;
mod text;
mod trust;
mod units;

#[cfg(target_arch = "wasm32")]
mod wasm;

pub use part::{FORMAT, Part};
pub use query::{Catalog, Query, Show, answer, lists, paths, searched};
pub use score::Refused;
pub use trust::{Unfit, discontinued, grade, substitution_warning, weaker_offer};
pub use units::{UNITS, Unit, round, unit_of};

#[cfg(test)]
use score::{Fit, Kind, missing, score, scores, terms, word_hit};

#[cfg(test)]
mod tests;

/// `load` of each item, in order, on `threads` loader threads with ink's stack (256 MiB), never as rayon
/// work. A rayon worker waiting inside one load runs whatever rayon work is queued, so loads queued in the
/// pool ran beneath it on its stack, and one that asked for a lock or a OnceLock a load beneath it held
/// would wait for itself, blocking every thread in the pool. A loader waiting in rayon only waits.
#[cfg(feature = "par")]
pub fn each_on_loaders<'a, T: Sync, R: Send>(items: &'a [T], threads: usize, load: impl Fn(&'a T) -> R + Sync) -> Vec<R> {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    assert!(rayon::current_thread_index().is_none(), "each_on_loaders must not be called from a rayon worker");
    let next = AtomicUsize::new(0);
    let loader = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Relaxed);
            let Some(item) = items.get(i) else { return done };
            done.push((i, load(item)));
        }
    };
    let mut done: Vec<(usize, R)> = std::thread::scope(|s| {
        let loaders: Vec<_> =
            (0..threads.clamp(1, items.len().max(1))).map(|_| std::thread::Builder::new().stack_size(256 << 20).spawn_scoped(s, loader).expect("a loader thread")).collect();
        loaders.into_iter().flat_map(|l| l.join().unwrap_or_else(|p| std::panic::resume_unwind(p))).collect()
    });
    done.sort_unstable_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

fn load_parts<'a, T: Sync, R: Send>(items: &'a [T], load: impl Fn(&'a T) -> R + Sync) -> Vec<R> {
    // The platform workspace can enable par for the WebAssembly build too.
    #[cfg(all(feature = "par", not(target_arch = "wasm32")))]
    return each_on_loaders(items, rayon::current_num_threads(), load);
    #[cfg(any(not(feature = "par"), target_arch = "wasm32"))]
    items.iter().map(load).collect()
}
