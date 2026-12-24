use crate::{Lcg, ROOT, default_view, doc, field};
use ink::centred::{centred_at_least, centred_lower_max};
use ink::eval::*;
use ink::interval::I;
use ink::lang::Doc;
use ink::mesh;
use ink::query::{self, Verdict};
use ink::tape::Tape;
use ink::view::ModelView;
use std::f64::consts::PI;
use std::path::Path;
use std::sync::Arc;

mod bounds;
mod bridge;
mod derivatives;
mod jumps;
mod language;
mod mass_and_voids;
mod meshing;
mod print_overhangs;
mod ranged;
mod touching;

fn check_doc(src: &str) -> ink::claims::AssertReport {
    let mut v = default_view(doc(src));
    ink::claims::run_asserts(&mut v, None, false, ink::claims::ClaimOptions::default()).unwrap()
}

fn count_voids(src: &str, accuracy: f64) -> ink::voids::Voids {
    let (mut v, f) = view_of(src);
    v.voids(f, None, accuracy).unwrap().unwrap()
}

fn view_of(src: &str) -> (ModelView, u32) {
    let d = doc(src);
    let f = match d.def("f").unwrap() {
        ink::lang::Value::Field(f, _) => *f,
        _ => panic!("f is a field"),
    };
    (default_view(d), f)
}

const ZOO: &[&str] = &[
    "(sphere 10)",
    "(rotate-z (rotate-x (box 20 30 10) 30) 20)",
    "(shell (gyroid 7) 1)",
    "(smooth-union (sphere 6) (move (box 8 8 8) 5 0 0) 2)",
    "(twist-z (box 10 4 30) 6)",
    "(repeat-x (cylinder-z 2 10) 7)",
    "(torus-z 10 3)",
    "(select (- z 1) (sphere 8) (box 12 12 12))",
    "(+ (atan2 y x) (pow (abs x) 1.5) (exp (* -0.1 (square z))) (ln (+ 1 (abs y))) (tan (* 0.1 x)) (floor (* 0.3 y)))",
    "(/ (- (sqrt (+ (square x) (square y))) 5) (+ 2 (cos z)))",
    "(pow y 3)",
    "(atan (* x y))",
    "(grid-bake (subtract (box 20 30 10) (cylinder-z 5 20)) (res 0.7))",
    "(move (rotate-z (grid-bake (torus-z 8 2) (res 0.5)) 30) 3 -2 1)",
];

fn tape_of(src: &str) -> (Doc, Tape) {
    field(&format!("(def f {src})"), "f")
}

fn clipped(d: &mut Doc, target: &str) -> (Arc<Tape>, Ctx) {
    let ctx = d.ctx(&[], 0.0).unwrap();
    let it = d.items(target).unwrap().remove(0);
    let f = d.placed_field(&it);
    let f = d.clip_reach(f, &ctx).0;
    (Arc::new(Tape::new(&d.g, f)), ctx)
}
