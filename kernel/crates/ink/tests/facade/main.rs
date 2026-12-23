//! Every integration test of the facade, built as one binary: each file is a module, so a test is named
//! `file::test` (`cargo test -p ink --test facade cache::`). A test that sets what the whole process shares
//! (`ink::stop`'s deadline, the cache's directory) runs in a process of its own (`common::ran_alone`).

mod common;

mod banded;
mod between_moments;
mod cache;
mod conformance;
mod construction;
mod fine_moments;
mod geometry;
mod hooks;
mod kernel;
mod moves_stopped;
mod reruns;
mod sheet_metal;
mod sign;
mod std_mechanical;
mod stop;
mod stopped_reading;
mod threads;
mod time_limit;

use ink::lang::{Doc, Value};
use ink::tape::Tape;
use ink::view::ModelView;
use std::path::Path;

/// The kernel workspace: `std`, the examples and the test fixtures resolve from here.
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// `src` loaded after `(import "std")`.
fn doc(src: &str) -> Doc {
    ink::load_str(&format!("(import \"std\")\n{src}"), "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"))
}

fn default_view(d: Doc) -> ModelView {
    let ctx = d.ctx(&[], 0.0).unwrap();
    ModelView::new(d, ctx)
}

/// The field `name` of `src` (loaded as by `doc`), as a tape.
fn field(src: &str, name: &str) -> (Doc, Tape) {
    let d = doc(src);
    let Value::Field(f, _) = d.def(name).unwrap_or_else(|| panic!("no def {name}")).clone() else { panic!("{name} is not a field") };
    let t = Tape::new(&d.g, f);
    (d, t)
}

/// A seeded generator, so a randomized test draws the same cases every run.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next()
    }
}
