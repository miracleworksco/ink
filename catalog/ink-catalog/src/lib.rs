use ink::lang;
pub use ink_parts::{discontinued, each_on_loaders, info_trust, substitution_warning, weaker_offer};

pub fn registry() -> &'static lang::Registry {
    static REGISTRY: std::sync::OnceLock<lang::Registry> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| ink_ext::registry_with(&[&ink_parts::Parts]))
}

/// Forces and gravity declared on this shape, in its local coordinates, one
/// entry per structural study. None means no fixed set of vectors describes it.
pub fn declared_loads(doc: &lang::Doc, shape: ink::graph::NodeId) -> impl Iterator<Item = Option<Vec<ink::V3>>> {
    use ink_ext::sim::Study;
    doc.forms::<Study>().filter(move |s| s.shape == shape && !s.is_heat()).map(|study| {
        if study.transient.is_some() || study.moved || study.loads.iter().any(|l| l.pressure.is_some() || l.torque.is_some() || l.vector_t.is_some() || l.from_model.is_some()) {
            None
        } else {
            Some(study.loads.iter().map(|l| l.vector).chain(study.gravity).collect())
        }
    })
}

pub fn spec() -> &'static str {
    static SPEC: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SPEC.get_or_init(|| format!("{}\n\n{}\n", ink_ext::SPEC.trim_end(), include_str!("../../docs/PARTS.md").trim_end()))
}

/// The files `file`'s load read or looked for, whether or not it loaded. Never as rayon work,
/// where a load can run beneath another (`each_on_loaders`): it panics there.
pub fn reads(file: &str) -> std::collections::BTreeSet<String> {
    assert!(rayon::current_thread_index().is_none(), "{file}: a model's load ran as rayon work: load it on each_on_loaders");
    let read = match lang::Doc::load_file_reads(registry(), std::path::Path::new(file), &[]) {
        Ok(d) => d.files_read().to_vec(),
        Err((_, read)) => read,
    };
    read.iter().map(|(p, _)| p.display().to_string()).collect()
}

#[cfg(test)]
mod tests {
    use rayon::prelude::*;
    use std::cell::Cell;

    /// Else `ink parts --export` keys on the whole program (ink-parts' search.rs).
    #[test]
    fn every_package_says_its_code() {
        let unsaid: Vec<&str> = super::registry().packages.iter().filter(|p| p.code().is_none()).map(|p| p.name()).collect();
        assert!(unsaid.is_empty(), "{unsaid:?}");
        assert!(super::registry().code().is_some());
    }

    #[test]
    fn a_load_waiting_in_rayon_runs_no_other_load() {
        thread_local! {
            static LOADING: Cell<bool> = const { Cell::new(false) };
        }
        let items: Vec<u64> = (0..64).collect();
        let got = super::each_on_loaders(&items, 4, |&i| {
            assert!(rayon::current_thread_index().is_none(), "a load ran as rayon work");
            assert!(!LOADING.replace(true), "a load ran beneath another on its thread");
            let (sum, i) = rayon::join(|| (0..1000u64).into_par_iter().sum::<u64>(), || i);
            LOADING.set(false);
            sum + i
        });
        assert_eq!(got, items.iter().map(|i| 499_500 + i).collect::<Vec<_>>());
    }
}
