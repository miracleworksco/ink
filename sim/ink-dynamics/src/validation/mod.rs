mod inverse;
mod simulate;

use crate::{Model, build, gravity};
use ink_lang::Doc;

const O: [f64; 3] = [0.0; 3];
const WORLD: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

fn doc(src: &str) -> Doc {
    crate::tests::doc_in(src, "validation.ink")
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
    crate::tests::states_in(src, "validation.ink")
}

fn simulated(m: Model, span: (f64, f64), start: &[(f64, f64)]) -> crate::simulate::Trajectory {
    let traj = crate::simulate::simulate(m, span, start).unwrap();
    assert!(traj.stopped.is_none(), "{:?}", traj.stopped);
    traj
}

fn diag(a: f64, b: f64, c: f64) -> [[f64; 3]; 3] {
    [[a, 0.0, 0.0], [0.0, b, 0.0], [0.0, 0.0, c]]
}
