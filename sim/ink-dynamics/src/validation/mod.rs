mod inverse;
mod simulate;

use crate::{Dynamics, Model, build, build_states, gravity};
use ink_lang::Doc;
use std::path::Path;

static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&Dynamics]);

const O: [f64; 3] = [0.0; 3];
const WORLD: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

fn doc(src: &str) -> Doc {
    Doc::load_str_in(&REGISTRY, src, "validation.ink", Path::new("."), &[]).unwrap_or_else(|e| panic!("{} at {}", e.message, e.line))
}

fn model(src: &str) -> Model {
    reacting(src, &[])
}

fn reacting(src: &str, paths: &[&str]) -> Model {
    let doc = doc(src);
    let g = gravity(&doc).expect("a gravity");
    let paths: Vec<String> = paths.iter().map(ToString::to_string).collect();
    build(&doc.reloader().unwrap(), "root", g, 0.0, &paths, false).unwrap_or_else(|e| panic!("{} ({:?})", e.message, e.hint))
}

fn states(src: &str) -> Model {
    let doc = doc(src);
    let g = gravity(&doc).expect("a gravity");
    build_states(&doc.reloader().unwrap(), "root", g).unwrap_or_else(|e| panic!("{} ({:?})", e.message, e.hint))
}

fn simulated(m: Model, span: (f64, f64), start: &[(f64, f64)]) -> crate::simulate::Trajectory {
    let traj = crate::simulate::simulate(m, span, start).unwrap();
    assert!(traj.stopped.is_none(), "{:?}", traj.stopped);
    traj
}

fn diag(a: f64, b: f64, c: f64) -> [[f64; 3]; 3] {
    [[a, 0.0, 0.0], [0.0, b, 0.0], [0.0, 0.0, c]]
}
