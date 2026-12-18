use crate::{Dynamics, model};
use ink_lang::Doc;
use ink_lang::view::ModelView;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

thread_local! {
    pub(super) static BUILDING: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
    pub(crate) static FULL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The registry every test here loads its models with.
pub(crate) static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&Dynamics]);

/// `src` loaded as `file` (which its errors name), or a panic saying where it failed.
pub(crate) fn doc_in(src: &str, file: &str) -> Doc {
    Doc::load_str_in(&REGISTRY, src, file, Path::new("."), &[]).unwrap_or_else(|e| panic!("{} at {}", e.message, e.line))
}

/// The root assembly of `src`, loaded as `file`, built with its states (`build_states`).
pub(crate) fn states_in(src: &str, file: &str) -> crate::Model {
    let doc = doc_in(src, file);
    crate::build_states(&doc.reloader().unwrap(), "root", crate::gravity(&doc).expect("a gravity")).unwrap_or_else(|e| panic!("{} ({:?})", e.message, e.hint))
}

const PENDULUM: &str = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
        (body bar (shape (move (box 20 300 10) 0 150 0)) (attr density 2.7g/cm3))
        (def swing (simulate 60))
        (assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle)))
        (assembly root (instance p (pendulum swing)))"#;

fn load(name: &str) -> Result<(), String> {
    Doc::load_str_in(&REGISTRY, PENDULUM, name, Path::new("."), &[]).map(drop).map_err(|e| e.message)
}

/// Building a model under the simulations' lock deadlocked: a rayon worker waiting there ran another load.
#[test]
fn a_load_run_while_a_simulation_is_built_loads() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let inner = Arc::new(std::sync::Mutex::new(None));
        let got = inner.clone();
        let outer = pool.install(move || {
            BUILDING.set(Some(Box::new(move || {
                let begun = AtomicBool::new(false);
                rayon::join(
                    || {
                        rayon::spawn(move || *got.lock().unwrap() = Some(load("inner.ink")));
                        while !begun.load(SeqCst) {
                            std::thread::yield_now();
                        }
                    },
                    || {
                        begun.store(true, SeqCst);
                        std::thread::sleep(Duration::from_millis(200));
                    },
                );
            })));
            load("outer.ink")
        });
        let inner = loop {
            if let Some(r) = inner.lock().unwrap().take() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        _ = tx.send((outer, inner));
    });
    let (outer, inner) = rx.recv_timeout(Duration::from_secs(60)).expect("the loads deadlocked: a simulation's load run while another's model is built waits for itself");
    assert_eq!((outer, inner), (Ok(()), Ok(())));
}

#[test]
fn check_does_not_step_an_effort_or_uncoupled_reaction_motion() {
    for src in [ARM, &format!("{ARM}\n(require up (value (nth (reaction root) 2) > 0))")] {
        let doc = Doc::load_str_in(&REGISTRY, src, "arm.ink", Path::new("."), &[]).unwrap();
        let (ctx, _) = doc.ctx_at(&[], 0.0).unwrap();
        let mut v = ModelView::new(doc, ctx);
        let before = model::CHOSEN.get();
        assert!(v.mass_checks().is_empty());
        assert_eq!(model::CHOSEN.get(), before, "ink check stepped the motion");
    }
}

pub(crate) const ARM: &str = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
    (body arm (shape (move (box 200 20 10) 100 0 0)) (attr density 2.7g/cm3))
    (assembly (joint (angle 0)) (instance arm arm (at) (turn y angle) (effort-limits -150N*mm 150N*mm)))
    (assembly root (instance j (joint (* 45 (sin (* 180deg/s t))))))"#;

#[test]
fn structural_effort_check_agrees_with_full_model_without_building_it() {
    use ink_lang::ParamProvider;
    for (src, refused) in [
        (ARM.to_owned(), false),
        (ARM.replace("(attr density 2.7g/cm3)", ""), true),
        (ARM.replace("(box 200 20 10)", "x"), true),
        (ARM.replace("(box 200 20 10)", "1"), true),
        (ARM.replace("(attr density 2.7g/cm3)", "(attr mass 15g)"), false),
    ] {
        let d = Doc::load_str_in(&REGISTRY, &src, "arm.ink", Path::new("."), &[]).unwrap();
        let (ctx, _) = d.ctx_at(&[], 0.0).unwrap();
        let e = d.forms::<crate::effort::Effort>().next().unwrap();
        let check = e.feasibility(&ctx.params, 0.0, None).err();
        assert!(e.shared.model.get().is_none());
        assert_eq!(check.is_some(), refused, "{src}: {check:?}");
        assert_eq!(check, e.refusal(&ctx.params, 0.0), "{src}");
        assert!(e.shared.model.get().is_some());
    }
}
