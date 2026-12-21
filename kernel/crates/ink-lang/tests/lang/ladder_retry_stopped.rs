//! `claims::ladder`'s finer-grid retry must refuse to start a solve after the deadline has
//! passed, so a `ModelView::measure` call that otherwise returns a cached or quick reading
//! cannot supply the verdict past the timeout. In a process of its own (`ran_alone`): `ink::stop` sets process-wide.

use ink_core::eval::Ctx;
use ink_lang::claims::{self, ClaimOptions, Status};
use ink_lang::sexp::Sexp;
use ink_lang::view::ModelView;
use ink_lang::{Doc, Form, Measured, Outcome, Package, Reader, Registry, RunOpts};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A metric that splits its coarse grids to the feature's half-thickness (`FEATURE / 2`), so
/// cells of 1, 2 and 4 mm land as finest 1, 2 and 2 mm: not a three (4 mm split to 2 mm), and
/// `convergence::ladder` retries one grid finer at cells of 0.5 mm.
struct Dial;
struct DialForm(String, u32);
struct DialReading(f64, f64, Option<f64>);

const FEATURE: f64 = 4.0;
static READS: AtomicUsize = AtomicUsize::new(0);
/// After this many reads the next run sets a past deadline, so the ladder sees stop on return.
static STOP_AFTER: AtomicUsize = AtomicUsize::new(usize::MAX);

impl Package for Dial {
    fn name(&self) -> &'static str {
        "dial"
    }
    fn forms(&self) -> &'static [&'static str] {
        &["dial"]
    }
    fn metrics(&self) -> &'static [(&'static str, &'static str)] {
        &[("level", "the value a dial reads")]
    }
    fn read(&self, r: &mut Reader, form: &Sexp, _head: &str, args: &[Sexp]) -> Result<Arc<dyn Form>, ink_lang::InkError> {
        let [name, e] = args else { return Err(r.err(form, "usage: (dial name expr)")) };
        Ok(Arc::new(DialForm(r.name(name)?, r.field(e)?)))
    }
}

impl Form for DialForm {
    fn name(&self) -> &str {
        &self.0
    }
    fn metrics(&self) -> Vec<&'static str> {
        vec!["level"]
    }
    fn run(&self, doc: &mut Doc, ctx: &Ctx, opts: &RunOpts) -> Result<Box<dyn Outcome>, ink_lang::InkError> {
        let h = opts.res.unwrap_or(1.0);
        let n = READS.fetch_add(1, Ordering::SeqCst);
        if n + 1 == STOP_AFTER.load(Ordering::SeqCst) {
            // A past deadline — subsequent `stop::reached()` reads return true.
            ink_kernel::stop::at(1.0);
        }
        // Power-law h^2 / 10, so the retry's 0.5, 1, 2 mm give differences 0.075 and 0.3 (Richardson
        // 2:2) and the grid error stays well inside the claim's margin to 2.
        let value = doc.scalar(self.1, ctx) + h.powi(2) / 10.0;
        Ok(Box::new(DialReading(value, h, Some(FEATURE / 2.0).filter(|&f| f < h))))
    }
}

impl Outcome for DialReading {
    fn metric(&self, m: &str) -> Option<Measured> {
        (m == "level").then(|| Measured { value: Ok(self.0), res: Some(self.1), finest: self.2, unbounded: None, ..Measured::none(String::new()) })
    }
}

static PACKAGES: Registry = Registry::new(&[&Dial]);

fn load() -> ModelView {
    // base=3+0.1, 2h=3+0.4, 4h=3+1.6 (4h splits to 2 mm, no three), retry f=3+0.025: Holds < 5.
    let doc = Doc::load_str_in(&PACKAGES, "(param p 3)\n(dial d p)\n(require under (level d < 5))", "ladder-retry-stopped", std::path::Path::new("."), &[])
        .unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    ModelView::new(doc, ctx)
}

#[test]
fn stopped_retry_returns_unknown_without_the_added_solve() {
    if crate::ran_alone("ladder_retry_stopped::stopped_retry_returns_unknown_without_the_added_solve") {
        return;
    }
    unsafe { std::env::set_var("INK_NO_CACHE", "1") };

    // Baseline: the ladder reads cells of 1, 2 and 4 mm, finds that 4 mm splits into 2 mm (no three),
    // and retries at 0.5 mm. Four reads in all, and the claim holds.
    STOP_AFTER.store(usize::MAX, Ordering::SeqCst);
    READS.store(0, Ordering::SeqCst);
    let mut v = load();
    let normal = claims::run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    assert_eq!(normal.asserts[0].check.status, Status::Holds, "baseline: {:?}", normal.asserts[0].check);
    assert_eq!(READS.load(Ordering::SeqCst), 4, "the ladder reads base, 2h, 4h, then retries at 0.5h");

    // Stop after the ladder's third read (`read(4h)`), before the retry's `read(0.5h)`. The retry
    // must not start — the fallback refuses the extra solve and the claim is Unknown with the
    // deadline reason.
    STOP_AFTER.store(3, Ordering::SeqCst);
    READS.store(0, Ordering::SeqCst);
    let mut v = load();
    let stopped = claims::run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    assert_eq!(READS.load(Ordering::SeqCst), 3, "a timed-out fallback must not start the finer solve");
    let check = &stopped.asserts[0].check;
    assert_eq!(check.status, Status::Unknown, "a stopped retry leaves the claim unknown: {check:?}");
    let text = format!("{check:?}");
    assert!(text.contains("the call's time limit passed"), "the unknown names the stop: {text}");
}
