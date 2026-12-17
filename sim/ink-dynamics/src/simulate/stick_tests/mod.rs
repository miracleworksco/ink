//! Sticking against closed forms: a 1 kg load on a 1 mm lead screw, held, let go and stopped (DYNAMICS.md, Sticking).

mod bands;
mod sticking;

use super::{Trajectory, simulate};
use crate::answers::near;
use crate::{Dynamics, Model, build_states, gravity};
use ink_lang::Doc;
use std::path::Path;

static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&Dynamics]);

const R: f64 = 1.0 / (2.0 * std::f64::consts::PI);
const WR: f64 = 9.81 * R;
const ROTOR: f64 = 4000.0;
const LOAD: f64 = 1000.0 * R * R;
const PI: f64 = std::f64::consts::PI;
const PD: &str = "(command root/l/rotor (+ 1.5613 (* 0.05 (- 360 a)) (* -0.0025 (diff a t))))";

fn states(src: &str) -> Model {
    let doc = Doc::load_str_in(&REGISTRY, src, "sticking.ink", Path::new("."), &[]).unwrap_or_else(|e| panic!("{} at {}", e.message, e.line));
    let g = gravity(&doc).expect("a gravity");
    build_states(&doc.reloader().unwrap(), "root", g).unwrap_or_else(|e| panic!("{} ({:?})", e.message, e.hint))
}

/// 1 kg on a 1 mm lead screw of efficiency `e`, its rotor's inertia 4000 g mm^2: W r = 1.5613 N mm.
fn lift(e: f64, start: &str, command: &str, span: f64) -> Model {
    states(&lift_src(e, start, command, span))
}

fn lift_src(e: f64, start: &str, command: &str, span: f64) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 {span}s)
        (body rotor (shape (cylinder-z 10 30)) (attr density 7.85g/cm3) (attr spin-inertia 4000g*mm2))
        (body block (shape (box 50 50 50)) (attr mass 1kg))
        (def a (simulate {start}))
        (assembly (lift (a 0))
          (instance rotor rotor (at (move 0 0 -40)) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance c block (at (move 0 0 100)) (slide z (/ a 360)))
          (relate rotor c (lead-screw 1 {e})))
        (assembly root (instance l (lift a)))
        {command}"#
    )
}

/// Each span coordinate `i` sat held over: its knots at rest with no acceleration, the first to the last of each run.
fn held(traj: &Trajectory, i: usize) -> Vec<(f64, f64)> {
    let still: Vec<bool> = traj.x.iter().map(|x| x[i][1] == 0.0 && x[i][2] == 0.0).collect();
    let runs = still.chunk_by(|a, b| a == b).scan(0, |k, run| {
        *k += run.len();
        Some((run[0], *k - run.len(), *k - 1))
    });
    runs.filter(|r| r.0).map(|(_, a, b)| (traj.t[a], traj.t[b])).collect()
}

fn run(m: Model, span: f64, start: &[(f64, f64)]) -> Trajectory {
    let traj = simulate(m, (0.0, span), start).unwrap();
    assert!(traj.stopped.is_none(), "{:?}", traj.stopped);
    traj
}

fn moved_run(src: &str, span: f64, start: &[(f64, f64)], by: Option<(usize, f64)>) -> Trajectory {
    let mut m = states(src);
    if let Some((j, by)) = by {
        m.move_source(j, by);
    }
    run(m, span, start)
}

fn bisect(f: impl Fn(f64) -> f64, (mut lo, mut hi): (f64, f64)) -> f64 {
    let rising = f(lo) < 0.0;
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if (f(mid) < 0.0) == rising {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// Held over the whole of each span, to the bit (its knots and moments between them), at its place to within `tol`.
fn pinned(traj: &Trajectory, i: usize, spans: &[(f64, f64)], places: &[f64], tol: f64) {
    assert_eq!(spans.len(), places.len(), "{spans:?}");
    for (&(t0, t1), &place) in spans.iter().zip(places) {
        let x = traj.at(i, t0).unwrap()[0];
        near(x, place, tol, &format!("where it is held from {t0}"));
        for k in 0..=64 {
            let t = t0 + (t1 - t0) * f64::from(k) / 64.0;
            let (at, band) = (traj.at(i, t).unwrap(), traj.switch_band(i, t));
            assert_eq!((at[0], at[1], at[2]), (x, 0.0, 0.0), "held at {t} of {t0}..{t1}");
            assert_eq!(band[..3], [0.0; 3], "at {t}");
        }
    }
}

/// The masses' band of coordinate `i` over `at` against reruns with each measured moment moved a hundredth of its
/// bounds either way (`build`), wherever the band is a quarter of its most: each rerun's share of what they move it.
fn band_against_reruns(build: &dyn Fn(Option<(usize, f64)>) -> Trajectory, sources: usize, i: usize, at: &[f64], orders: usize) -> Vec<f64> {
    let traj = build(None);
    let moved: Vec<[Trajectory; 2]> = (0..sources).map(|j| [build(Some((j, 0.01))), build(Some((j, -0.01)))]).collect();
    let mut shares = vec![0.0; sources];
    for d in 0..orders {
        let band: Vec<f64> = at.iter().map(|&t| traj.mass_band(i, t)[d]).collect();
        let most = band.iter().fold(0.0f64, |a, b| a.max(*b));
        for (&t, &b) in at.iter().zip(&band) {
            let each: Vec<f64> = moved.iter().map(|[p, m]| 50.0 * (p.at(i, t).unwrap()[d] - m.at(i, t).unwrap()[d]).abs()).collect();
            let rerun: f64 = each.iter().sum();
            assert!(b.is_finite(), "at {t}");
            if b >= 0.25 * most {
                assert!((b / rerun - 1.0).abs() < 0.02, "derivative {d} at {t}: reruns move it {rerun}, its band {b}");
                each.iter().zip(&mut shares).for_each(|(x, s)| *s = f64::max(*s, x / rerun));
            }
        }
    }
    shares
}
