//! std's `(pin F)` and `(pin-link P Q)`: examples/lid-link.ink reads std's `pin-link` with no helper of its own, a closed
//! four-bar loop using std's `(pin ...)` directly from `(import "std")` settles its forces and efforts, and a file's own
//! `(fn pin ...)` and `(fn pin-link ...)` still shadow std's cleanly.
use super::*;

const LID: &str = "examples/lid-link.ink";

/// The lid-link example as it reads on disk: no `(fn pin-link ...)` of its own, just std's.
#[test]
fn examples_lid_link_reads_stds_pin_link_without_a_helper() {
    let src = std::fs::read_to_string(root(LID)).unwrap();
    assert!(!src.contains("(fn pin-link"), "{LID} defines its own pin-link; it should read std's: {src}");
    assert!(src.contains("(pin-link "), "{LID} does not call (pin-link ...): {src}");
    let w = Scratch::new("loop-kinds-lid");
    let d = w.ink(["require", &root(LID)]).ok();
    assert!(d["all_yes"] == true && d["counts"]["yes"] == 3, "{}", pretty(&d));
    let rs: Vec<&str> = d["requirements"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    for name in ["hinge-load", "link-load", "effort-limits:root/e/horn"] {
        assert!(rs.contains(&name), "missing {name} in {rs:?}");
    }
}

/// A closed four-bar: crank 15, coupler 60, rocker 50, ground 55 (benchmark's dimensions), closed with std's `(pin ...)` straight
/// from `(import "std")`. Over the turn its claims hold and the pin's forces come back finite (the closure is settled, not
/// refused as a dead point or redundant).
fn fourbar_src(close: &str, extra: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 0.6s)
{extra}
(def a 15) (def b 60) (def c 50) (def o4 55)
(body crank (shape (move (box 15 4 4) 7.5 0 0)) (attr density 1g/cm3) (frame pin (at (move 15 0 0))))
(body coupler (shape (move (box 60 4 4) 30 0 0)) (attr density 1g/cm3) (frame pin (at (move 60 0 0))))
(body rocker (shape (move (box 50 4 4) 25 0 0)) (attr density 1g/cm3) (frame pin (at (move 50 0 0))))
(fn ax (p) (* a (cos (deg->rad p))))
(fn ay (p) (* a (sin (deg->rad p))))
(fn ee (p) (sqrt (+ (square (- o4 (ax p))) (square (ay p)))))
(fn th3 (p) (+ (atan2 (neg (ay p)) (- o4 (ax p))) (acos (/ (- (+ (* b b) (square (ee p))) (* c c)) (* 2 b (ee p))))))
(fn th4 (p) (atan2 (+ (ay p) (* b (sin (th3 p)))) (- (+ (ax p) (* b (cos (th3 p)))) o4)))
(assembly (fourbar (p 0))
  (instance crank crank (at) (turn z p) (effort-limits -1e6N*mm 1e6N*mm))
  (instance coupler coupler (frame-of crank pin) (turn z (- (rad->deg (th3 p)) p)))
  (instance rocker rocker (at (move o4 0 0)) (turn z (rad->deg (th4 p))))
  {close})
(assembly root (instance f (fourbar (* (rad->deg 10) (/ t 1s)))))
(def closing (tension root/f/coupler root/f/rocker))
(require pin-x-finite (value (abs (nth closing 0)) < 1e9N))
(require pin-y-finite (value (abs (nth closing 1)) < 1e9N))
(require effort-finite (value (abs (nth (reaction root/f/crank (at)) 2)) < 1e9N))"#
    )
}

#[test]
fn a_four_bar_loop_closed_with_stds_pin_settles_cleanly() {
    let w = Scratch::new("loop-kinds-fourbar");
    let f = w.model("fourbar.ink", &fourbar_src("(relate coupler rocker (pin (frame-of rocker pin)))", ""));
    let d = w.ink(["require", &f]).ok();
    assert!(d["all_yes"] == true, "{}", pretty(&d));
    for name in ["pin-x-finite", "pin-y-finite", "effort-finite"] {
        let r = claim(&d, name);
        let v = r["value"].as_f64().unwrap_or_else(|| panic!("{name}: {}", pretty(r)));
        assert!(v.is_finite() && v.abs() < 1e6, "{name}'s force is {v}: {}", pretty(r));
    }
    let e = w.ink(["effort", &f, "--t", "0.3"]).ok();
    let c = &e["couplings"][0];
    assert!(s(&c["relation"]).ends_with("(pin)"), "the coupling's relation is std's pin: {}", pretty(c));
}

/// A file defining its own `(fn pin ...)` and `(fn pin-link ...)` (here tagging the relations under different names) reads its
/// own, without conflict. The loop still closes, and the answers agree with std's by hand.
#[test]
fn a_files_own_pin_and_pin_link_shadow_stds() {
    let w = Scratch::new("loop-kinds-shadow");
    let own = r#"(fn pin (f)
  (lambda (fa fb sa sb)
    (relation own-pin (couple (vec (vec "link" (get f "origin") (get f "x")) (vec "link" (get f "origin") (get f "y"))) 0))))
(fn pin-link (p q)
  (lambda (fa fb sa sb)
    (relation own-pin-link (couple (vec (vec "link" q (unit (- p q)))) 0))))"#;
    let own_f = w.model("own.ink", &fourbar_src("(relate coupler rocker (pin (frame-of rocker pin)))", own));
    let std_f = w.model("std.ink", &fourbar_src("(relate coupler rocker (pin (frame-of rocker pin)))", ""));
    let check = w.ink(["check", &own_f]).ok();
    assert!(check["warnings"].as_array().is_none_or(|ws| ws.is_empty()), "no conflict: {}", pretty(&check));
    let a = w.ink(["require", &own_f]).ok();
    let b = w.ink(["require", &std_f]).ok();
    for name in ["pin-x-finite", "pin-y-finite", "effort-finite"] {
        let (va, vb) = (n(&claim(&a, name)["value"]), n(&claim(&b, name)["value"]));
        assert!(close(va, vb, 1e-9), "{name}: own {va} against std {vb}");
    }
    let e = w.ink(["effort", &own_f, "--t", "0.3"]).ok();
    let c = &e["couplings"][0];
    assert!(s(&c["relation"]).ends_with("(own-pin)"), "the file's own relation: {}", pretty(c));

    // and (fn pin-link ...) on the lid example: the own-pin-link relation shows up in effort.
    let lid_src = std::fs::read_to_string(root(LID)).unwrap();
    let shadowed = lid_src
        .replace("(import \"std\")", "(import \"std\")\n(fn pin-link (p q) (lambda (fa fb sa sb) (relation own-pin-link (couple (vec (vec \"link\" q (unit (- p q)))) 0))))");
    let lid_f = w.model("lid-shadow.ink", &shadowed);
    let lid_check = w.ink(["check", &lid_f]).ok();
    assert!(lid_check["warnings"].as_array().is_none_or(|ws| ws.is_empty()), "no conflict: {}", pretty(&lid_check));
    let lid_e = w.ink(["effort", &lid_f, "--t", "0"]).ok();
    let lc = &lid_e["couplings"][0];
    assert!(s(&lc["relation"]).ends_with("(own-pin-link)"), "the file's own pin-link relation: {}", pretty(lc));
}
