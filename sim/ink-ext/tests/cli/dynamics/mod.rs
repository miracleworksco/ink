use crate::common::*;
use crate::same;
use serde_json::Value;
use std::f64::consts::PI;

mod effort;
mod limits;
mod loop_kinds;
mod mechanisms;
mod reactions;
mod shaft_coupling;
mod simulation;
mod study_loads;

fn n(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

fn close(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * a.abs().max(b.abs())
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn strs(v: &Value) -> Vec<&str> {
    v.as_array().map_or(vec![], |a| a.iter().map(s).collect())
}

fn by<'a>(rows: &'a Value, key: &str, name: &str) -> &'a Value {
    rows.as_array().and_then(|a| a.iter().find(|r| r[key] == name)).unwrap_or_else(|| panic!("no {key} {name} in {}", pretty(rows)))
}

fn claim<'a>(d: &'a Value, name: &str) -> &'a Value {
    by(&d["requirements"], "name", name)
}

const EFFORT: &str = concat!(
    "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 2s)\n",
    "(body bar (shape (move (box 20 300 10) 0 150 0)) (attr density 2.7g/cm3))\n",
    "(assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle) (effort-limits -150N*mm 150N*mm)))\n",
    "(body leaf (shape (move (box 60 4 80) 30 0 -40)) (attr density 2.7g/cm3) (attr spin-inertia 5000g*mm2))\n",
    "(assembly (flap (angle 0)) (instance leaf leaf (at) (turn y angle)))\n",
    "(body planet (shape (cylinder-z 10 5)) (attr density 7.85g/cm3))\n",
    "(body (spring (len 30)) (shape (move (box 5 5 len) 0 0 (/ len 2))) (attr density 7.85g/cm3))\n",
    "(assembly root\n  (instance p (pendulum (* 60 (sin (* 180deg/s t)))))\n  (instance gate (flap (* 20 (sin (* 180deg/s t)))) (at (move 0 200 0)))\n",
    "  (instance planet planet (at (move 50 0 0) (rot-z (* 72 (/ t 1s)))))\n  (instance s (spring (+ 30 (* 5 (sin (* 180deg/s t))))) (at (move -100 0 0))))\n",
);
