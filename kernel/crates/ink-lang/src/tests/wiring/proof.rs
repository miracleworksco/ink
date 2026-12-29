//! What proves that a wire is too short, or has no curve within its bend: what the model fixes, and nothing that Ink found, chose or
//! rounded (`wiring::Fixed`).
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Said {
    No,
    Open,
    Lies,
}
use Said::*;

/// Each a way to prove too much, or too little: the model, and what its claims say.
const CASES: &[(&str, &str, &[(&str, Said)])] = &[
    (
        "a run too short for the solver, 0.3 mm at 10 mm radius",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -91.71887338539247) (move 8.298155137020906 0 0.12448166332010721)))
        (wiring loom (wire w a/p b/p (fep-wire 24) (length 8.3))))"#,
        &[("laid/w", Open)],
    ),
    (
        "a loop round a post that a slider moves",
        r#"(import "std")
        (param u 100 (limits 98 102))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body post (shape (box-bounds -4 4 -14 14 -20 20)))
        (assembly root (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -90) (move u 0 0)))
        (instance post post (at (move 50 0 0))) (wiring loom (wire w a/p b/p (fep-wire 24) (length 102))))"#,
        &[("laid/w", Open), ("w/motion/reach", Open)],
    ),
    (
        "what a chain and the 90.02 that Ink drew before it leave of 541.81: with 90 there it lies",
        r#"(import "std") (t-span 0 1s)
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -98 -90 -15 15 -12 12)) (frame chain (at (rot-x 90))) (port p (axes (origin -90 0 0) (x 0 1 0) (z 1 0 0)) (pins a b c) (pitch 6) (lead 3)))
        (def travel (- (* 240 (/ t 1s)) 120))(assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60)))
        (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
        (wiring loom (wire one low/p/b high/p/b (wire-make 1 8 10 100 200)  chain (length 541.81)) (within chain (seat one 0 0))))"#,
        &[("laid/one", Open)],
    ),
    (
        "90 said and a seat said in the chain: 89 are left for 90",
        r#"(import "std") (t-span 0 1s)
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -98 -90 -15 15 -12 12)) (frame chain (at (rot-x 90))) (port p (axes (origin -90 0 0) (x 0 1 0) (z 1 0 0)) (pins a b c) (pitch 6) (lead 3)))
        (def travel (- (* 240 (/ t 1s)) 120))(assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60)))
        (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
        (wiring loom (wire test low/p/b high/p/b (wire-make 1 8 10 100 200) (stretch 90) chain (length 540.8036522574271)) (within chain (seat test 0 0))))"#,
        &[("laid/test", No)],
    ),
    (
        "through a chain, its place there not said: 90 to each side and the inside of the bend are more than 500",
        r#"(import "std") (t-span 0 1s)
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -98 -90 -15 15 -12 12)) (frame chain (at (rot-x 90))) (port p (axes (origin -90 0 0) (x 0 1 0) (z 1 0 0)) (pins a b c) (pitch 6) (lead 3)))
        (def travel (- (* 240 (/ t 1s)) 120))(assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60)))
        (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
        (wiring loom (wire one low/p/b high/p/b (wire-make 1 8 10 100 200) chain (length 500))))"#,
        &[("laid/one", No)],
    ),
    (
        "535 is too short where Ink puts it, and would do nearer the inside of the bend",
        r#"(import "std") (t-span 0 1s)
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -98 -90 -15 15 -12 12)) (frame chain (at (rot-x 90))) (port p (axes (origin -90 0 0) (x 0 1 0) (z 1 0 0)) (pins a b c) (pitch 6) (lead 3)))
        (def travel (- (* 240 (/ t 1s)) 120))(assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60)))
        (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
        (wiring loom (wire one low/p/b high/p/b (wire-make 1 8 10 100 200) chain (length 535))))"#,
        &[("laid/one", Open)],
    ),
    (
        "where it does",
        r#"(import "std") (t-span 0 1s)
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -98 -90 -15 15 -12 12)) (frame chain (at (rot-x 90))) (port p (axes (origin -90 0 0) (x 0 1 0) (z 1 0 0)) (pins a b c) (pitch 6) (lead 3)))
        (def travel (- (* 240 (/ t 1s)) 120))(assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 60)))
        (drive chain (cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))))
        (wiring loom (wire one low/p/b high/p/b (wire-make 1 8 10 100 200) chain (length 535)) (within chain (seat one 0 4))))"#,
        &[("laid/one", Lies)],
    ),
    (
        "100 mm to the farther clamp, 150 off, and as good to the nearer",
        r#"(import "std")
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -95 -90 -8 8 28 32)) (frame low (at (rot-x 90))) (frame high (at (rot-x 90) (move 60 0 60)))
        (port a (axes (origin -90 -6 30) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)) (port b (axes (origin -90 6 30) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)))
        (assembly root (instance p post) (drive chain (cable-chain link 18) (clamp p high) (clamp p low))
        (wiring loom (wire one p/a p/b (wire-make 1 8 10 100 200) (stretch 100) chain)))"#,
        &[("laid/one", Open)],
    ),
    (
        "the same cut, the wire named from its other end",
        r#"(import "std")
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -95 -90 -8 8 28 32)) (frame low (at (rot-x 90))) (frame high (at (rot-x 90) (move 60 0 60)))
        (port a (axes (origin -90 -6 30) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)) (port b (axes (origin -90 6 30) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)))
        (assembly root (instance p post) (drive chain (cable-chain link 18) (clamp p high) (clamp p low))
        (wiring loom (wire one p/b p/a (wire-make 1 8 10 100 200) chain (stretch 100))))"#,
        &[("laid/one", Lies)],
    ),
    (
        "too short for either clamp",
        r#"(import "std")
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -95 -90 -8 8 28 32)) (frame low (at (rot-x 90))) (frame high (at (rot-x 90) (move 60 0 60)))
        (port a (axes (origin -90 -6 30) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)) (port b (axes (origin -90 6 30) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)))
        (assembly root (instance p post) (drive chain (cable-chain link 18) (clamp p high) (clamp p low))
        (wiring loom (wire one p/a p/b (wire-make 1 8 10 100 200) (stretch 60) chain)))"#,
        &[("laid/one", No)],
    ),
    (
        "90 mm to a chain a hair off level, whose inside is taken for level: 2 mm lower they do",
        r#"(import "std")
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -72 -63.64 -72 -63.64 -6 4)) (frame low (at (rot-x 90) (rot-y -0.00006) (rot-z 45)))
        (port a (at (rot-y 90) (move -90 0 0) (rot-y -0.00006) (rot-z 45) (move 0 0 -2)) (pins p) (lead 3)))
        (assembly root (instance p post) (instance q post (at (move 0 0 60)))
        (drive chain (cable-chain link 18) (clamp p low) (clamp q low))
        (wiring loom (wire one p/a q/a (wire-make 1 8 10 100 200) (stretch 90) chain)))"#,
        &[("laid/one", Open)],
    ),
    (
        "there they do",
        r#"(import "std")
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -72 -63.64 -72 -63.64 -6 4)) (frame low (at (rot-x 90) (rot-y -0.00006) (rot-z 45)))
        (port a (at (rot-y 90) (move -90 0 0) (rot-y -0.00006) (rot-z 45) (move 0 0 -2)) (pins p) (lead 3)))
        (assembly root (instance p post) (instance q post (at (move 0 0 60)))
        (drive chain (cable-chain link 18) (clamp p low) (clamp q low))
        (wiring loom (wire one p/a q/a (wire-make 1 8 10 100 200) (stretch 90) chain) (within chain (seat one 0 -2))))"#,
        &[("laid/one", Lies)],
    ),
    (
        "70 mm between two grips 60 apart, too little for the way it goes through the second, and not for the other",
        r#"(import "std")
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -155 -150 -2 12 48 52)) (frame low (at (rot-x 90))) (frame high (at (rot-x 90) (move 0 0 100)))
        (port a (axes (origin -150 0 50) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)) (port b (axes (origin -150 10 50) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)))
        (assembly root (instance p post)
        (hold c (axes (origin -90 0 50) (x 0 1 0) (z 1 0 0)) (grip 20)) (hold d (axes (origin -30 0 50) (x 0 1 0) (z 1 0 2)) (grip 20))
        (drive chain (cable-chain link 18) (clamp p low) (clamp p high))
        (wiring loom (wire one p/a p/b (wire-make 1 5 10 100 200) c (stretch 70) d chain)))"#,
        &[("laid/one", Open)],
    ),
    (
        "which it does go, named from its other end",
        r#"(import "std")
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -155 -150 -2 12 48 52)) (frame low (at (rot-x 90))) (frame high (at (rot-x 90) (move 0 0 100)))
        (port a (axes (origin -150 0 50) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)) (port b (axes (origin -150 10 50) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)))
        (assembly root (instance p post)
        (hold c (axes (origin -90 0 50) (x 0 1 0) (z 1 0 0)) (grip 20)) (hold d (axes (origin -30 0 50) (x 0 1 0) (z 1 0 2)) (grip 20))
        (drive chain (cable-chain link 18) (clamp p low) (clamp p high))
        (wiring loom (wire one p/b p/a (wire-make 1 5 10 100 200) chain d (stretch 70) c)))"#,
        &[("laid/one", Lies)],
    ),
    (
        "50 for those 60, whichever way it goes",
        r#"(import "std")
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -155 -150 -2 12 48 52)) (frame low (at (rot-x 90))) (frame high (at (rot-x 90) (move 0 0 100)))
        (port a (axes (origin -150 0 50) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)) (port b (axes (origin -150 10 50) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)))
        (assembly root (instance p post)
        (hold c (axes (origin -90 0 50) (x 0 1 0) (z 1 0 0)) (grip 20)) (hold d (axes (origin -30 0 50) (x 0 1 0) (z 1 0 2)) (grip 20))
        (drive chain (cable-chain link 18) (clamp p low) (clamp p high))
        (wiring loom (wire one p/a p/b (wire-make 1 5 10 100 200) c (stretch 50) d chain)))"#,
        &[("laid/one", No)],
    ),
    (
        "40 from a port to a grip 60 away, before a chain",
        r#"(import "std")
        (def side (vec 11 12))
        (body link (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) (box-bounds 7 13 -12 12 6 7) (box-bounds 7 13 -12 12 -7 -6)))
        (attr bend-radius 28) (attr cable-chain (data width 22 inside 6 outside 6 cable 8)) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
        (body post (shape (box-bounds -155 -150 -2 12 48 52)) (frame low (at (rot-x 90))) (frame high (at (rot-x 90) (move 0 0 100)))
        (port a (axes (origin -150 0 50) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)) (port b (axes (origin -150 10 50) (x 0 1 0) (z 1 0 0)) (pins p) (lead 3)))
        (assembly root (instance p post)
        (hold c (axes (origin -90 0 50) (x 0 1 0) (z 1 0 0)) (grip 20)) (hold d (axes (origin -30 0 50) (x 0 1 0) (z 1 0 2)) (grip 20))
        (drive chain (cable-chain link 18) (clamp p low) (clamp p high))
        (wiring loom (wire one p/a p/b (wire-make 1 5 10 100 200) (stretch 40) c chain)))"#,
        &[("laid/one", No)],
    ),
    (
        "a length nobody gave, only the rest at load",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (assembly unit
        (instance a plug (at (rot-y 90)))
        (instance b plug (at (rot-y -90) (move 40 0 0)))
        (wiring loom (wire test a/p b/p (concat (fep-wire 24) (vec (vec "moving-bend" 30))))))
        (param ang 0 (limits -5 5)) (assembly root (instance u unit (at (rot-x ang))))"#,
        &[("laid/test", Open), ("test/motion/reach", Open), ("test/motion/bend", Open)],
    ),
    (
        "the same with its 40 said, straight at every angle",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (assembly unit
        (instance a plug (at (rot-y 90)))
        (instance b plug (at (rot-y -90) (move 40 0 0)))
        (wiring loom (wire test a/p b/p (concat (fep-wire 24) (vec (vec "moving-bend" 30))) (length 40))))
        (param ang 0 (limits -5 5)) (assembly root (instance u unit (at (rot-x ang))))"#,
        &[("laid/test", Lies)],
    ),
    (
        "leads of 0.1, not of the 0.63 they are laid with: an arc of radius 6 reaches",
        r#"(import "std")
        (param u 0 (limits -5 5))
        (body end (shape (box-bounds -0.4 0.4 -0.4 0.4 -1 0)) (attr material "brass") (port p (at) (pins pin) (lead 0.1)))
        (assembly root (instance a end (at (rot-y 90))) (instance b end (at (rot-y -112.91831180523293) (move 2.5286161532521914 0 0.5125758702135544) (rot-x u)))
        (wiring loom (wire w a/p b/p (concat (fep-wire 24) (vec (vec "moving-bend" 4))) (length 2.6000000000000005))))"#,
        &[("w/motion/reach", Open)],
    ),
    (
        "and one of 4.1 keeps the bend of 4",
        r#"(import "std")
        (param u 0 (limits -5 5))
        (body end (shape (box-bounds -0.4 0.4 -0.4 0.4 -1 0)) (attr material "brass") (port p (at) (pins pin) (lead 0.1)))
        (assembly root (instance a end (at (rot-y 90))) (instance b end (at (rot-y -144.43099053742822) (move 3.4931718785828205 0 1.7964408836770145) (rot-x u)))
        (wiring loom (wire w a/p b/p (concat (fep-wire 24) (vec (vec "moving-bend" 4))) (length 4.095))))"#,
        &[("w/motion/bend", Open)],
    ),
    (
        "45 of 85 are left, were the first run the 40 it needs",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body mount (shape (box-bounds 3 4 -2 2 -2 2)) (hold h (at) (grip 8)))
        (param u 45 (limits 44 45)) (assembly root (instance a plug (at (move 0 0 -40))) (instance b plug (at (rot-y 180) (move 0 0 u)))
        (instance c mount)
        (wiring loom (wire test a/p b/p (fep-wire 24) c/h (length 85))))"#,
        &[("laid/test", Open), ("test-2/motion/reach", Open)],
    ),
    (
        "5 mm less, and they are not",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body mount (shape (box-bounds 3 4 -2 2 -2 2)) (hold h (at) (grip 8)))
        (param u 45 (limits 44 45)) (assembly root (instance a plug (at (move 0 0 -40))) (instance b plug (at (rot-y 180) (move 0 0 u)))
        (instance c mount)
        (wiring loom (wire test a/p b/p (fep-wire 24) (stretch 40) c/h (length 84))))"#,
        &[("laid/test", No), ("test-2/motion/reach", No)],
    ),
    (
        "on a mount's face, without the 0.025 mm of air that Ink leaves there",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body mount (shape (box-bounds -3 3 -2 0 -4 4)) (hold h (at) (grip 8) (face 0) (wide 6)))
        (assembly root (instance a plug (at (move 0 0.63 -40))) (instance b plug (at (rot-y 180) (move 0 0.63 45)))
        (instance c mount)
        (wiring loom (wire test a/p b/p (fep-wire 24) c/h (length 85))))"#,
        &[("laid/test", Open)],
    ),
    (
        "60 mm for pins 100 apart, with no lead said",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin)))
        (assembly root
        (instance a plug (at (rot-y 90)))
        (instance b plug (at (rot-y -90) (move 100 0 0)))
        (wiring loom (wire test a/p b/p (fep-wire 24) (length 60))))"#,
        &[("laid/test", No)],
    ),
    (
        "just as long as its ends are apart, and they point elsewhere",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (assembly root
        (instance a plug (at (rot-y 90)))
        (instance b plug (at (rot-y -90) (move 11 0 4)))
        (wiring loom (wire test a/p b/p (fep-wire 24) (length 13))))"#,
        &[("laid/test", No)],
    ),
    (
        "110 through two grips, as long as that is",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body mount (shape (box-bounds 3 4 -2 2 -2 2)) (hold h (at) (grip 8)))
        (assembly root (instance a plug (at (move 0 0 -55))) (instance b plug (at (rot-y 180) (move 0 0 55)))
        (instance c mount (at (move 0 0 -20))) (instance d mount (at (move 0 0 20)))
        (wiring loom (wire test a/p b/p (fep-wire 24) (stretch 35) c/h d/h (stretch 35) (length 110))))"#,
        &[("laid/test", Lies)],
    ),
    (
        "and a tenth less",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body mount (shape (box-bounds 3 4 -2 2 -2 2)) (hold h (at) (grip 8)))
        (assembly root (instance a plug (at (move 0 0 -55))) (instance b plug (at (rot-y 180) (move 0 0 55)))
        (instance c mount (at (move 0 0 -20))) (instance d mount (at (move 0 0 20)))
        (wiring loom (wire test a/p b/p (fep-wire 24) (stretch 35) c/h d/h (stretch 35) (length 109.9))))"#,
        &[("laid/test", No)],
    ),
    (
        "a quarter turn within its bend needs 36.28 for these 36",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body mount (shape (box-bounds 3 4 -2 2 -2 2)) (hold h (at) (grip 8)))
        (assembly root (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y 180) (move 24 0 64)))
        (instance c mount (at (move 24 0 24)))
        (wiring loom (wire test a/p b/p (fep-wire 24) (stretch 36) c/h (stretch 40))))"#,
        &[("laid/test", No)],
    ),
    (
        "an arc of 0.021 rad between leads of a metre is a hair longer than its chord, and no kink",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 1000)))
        (assembly root
        (instance a plug (at (rot-y 90)))
        (instance b plug (at (rot-y -91.20321136977473) (move 1999.874001157659 0 20.99944874756917)))
        (wiring loom (wire w a/p b/p (fep-wire 24) (length 2000.0945))))"#,
        &[("laid/w", Open)],
    ),
    (
        "two leads of 4 that overlap, 6 mm from pin to pin",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (assembly root
        (instance a plug (at (rot-y 90)))
        (instance b plug (at (rot-y -90) (move 6 0 0)))
        (wiring loom (wire w a/p b/p (fep-wire 24) (length 6))))"#,
        &[("laid/w", Lies)],
    ),
    (
        "80 mm for pins 85 apart, wherever it lies in a grip 12 wide",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body mount (shape (box-bounds 3 4 -2 2 -2 2)) (hold h (at) (grip 8) (wide 12)))
        (assembly root (instance a plug (at (move 0 0 -40))) (instance b plug (at (rot-y 180) (move 0 0 45)))
        (instance c mount)
        (wiring loom (wire test a/p b/p (fep-wire 24) c/h (length 80))))"#,
        &[("laid/test", No)],
    ),
    (
        "nor with 39 of it said",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body mount (shape (box-bounds 3 4 -2 2 -2 2)) (hold h (at) (grip 8) (wide 12)))
        (assembly root (instance a plug (at (move 0 0 -40))) (instance b plug (at (rot-y 180) (move 0 0 45)))
        (instance c mount)
        (wiring loom (wire test a/p b/p (fep-wire 24) (stretch 39) c/h (length 80))))"#,
        &[("laid/test", No)],
    ),
    (
        "159 for 160, past the grips it shares",
        r#"(import "std")
        (body plug (shape (box-bounds -0.5 0.5 -0.5 0.5 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body clip (shape (box-bounds 3 4 -2 2 -2 2)) (hold h (at) (grip 8)))
        (assembly root
        (instance a plug (at (move -0.655 0 -80))) (instance b plug (at (rot-y 180) (move -0.655 0 80)))
        (instance x plug (at (move 0.655 0 -80))) (instance y plug (at (rot-y 180) (move 0.655 0 80)))
        (instance c clip (at (move 0 0 -40))) (instance d clip) (instance e clip (at (move 0 0 40)))
        (wiring loom
        (wire one a/p b/p (fep-wire 24) (stretch 40) c/h (stretch 40) d/h e/h (stretch 40) (length 159))
        (wire two x/p y/p (fep-wire 24) c/h e/h (length 160))))"#,
        &[("laid/one", No)],
    ),
    (
        "half of it lies, and not the whole",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body mount (shape (box-bounds 3 4 -2 2 -2 2)) (hold h (at) (grip 8)))
        (assembly root (instance a plug (at (move 0 0 -40))) (instance b plug (at (rot-y 180) (move 0 0 45)))
        (instance c mount)
        (wiring loom (wire test a/p b/p (fep-wire 24) c/h (length 80))))"#,
        &[("laid/test", No)],
    ),
    (
        "5 mm more",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body mount (shape (box-bounds 3 4 -2 2 -2 2)) (hold h (at) (grip 8)))
        (assembly root (instance a plug (at (move 0 0 -40))) (instance b plug (at (rot-y 180) (move 0 0 45)))
        (instance c mount)
        (wiring loom (wire test a/p b/p (fep-wire 24) c/h (length 85))))"#,
        &[("laid/test", Open)],
    ),
    (
        "a billionth under two leads end to end, round a post",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 4)))
        (body post (shape (box-bounds -0.2 0.2 -4 4 -4 4)))
        (assembly root
        (instance a plug (at (rot-y 90)))
        (instance b plug (at (rot-y -90) (move 8 0 0)))
        (instance post post (at (move 4.0 0 0))) (wiring loom (wire test a/p b/p (fep-wire 24) (length 7.999999999))))"#,
        &[("laid/test", Open)],
    ),
    (
        "leads of 2 and 2.1 end to end, 4.1 mm: less than 0 is left between, by rounding",
        r#"(import "std")
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 2.0)))
        (body other (shape (box-bounds -2 2 -2 2 -4 0)) (attr material "brass") (port p (at) (pins pin) (lead 2.1)))
        (assembly root
        (instance a plug (at (rot-y 90)))
        (instance b other (at (rot-y -90) (move 4.1 0 0)))
        (wiring loom (wire test a/p b/p (fep-wire 24) (length 4.1))))"#,
        &[("laid/test", Lies)],
    ),
];

#[test]
fn only_what_the_model_fixes_proves_a_wire_too_short() {
    for (why, src, said) in CASES {
        let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{why}: {} {:?}", e.message, e.hint));
        let ctx = d.load_ctx();
        let claim = |name: &str| d.asserts.iter().find(|a| a.name.ends_with(&format!("/loom/{name}"))).map(|a| (a.claim.clone(), a.text.clone()));
        let claims: Vec<_> = said.iter().map(|(name, _)| claim(name)).collect();
        let mut view = view::ModelView::new(d, ctx);
        for ((name, said), claim) in said.iter().zip(claims) {
            let (is, text) = claim.map_or((Lies, String::new()), |(claim, text)| {
                let answer = claims::check(&mut view, claim, None, Default::default()).map_or(claims::Status::Unknown, |c| c.status);
                (if answer == claims::Status::Fails { No } else { Open }, text)
            });
            assert_eq!(is, *said, "{why}: {name}: {text}");
        }
    }
}

/// Through a tie it shares, a wire is held to the way past that.
#[test]
fn a_shared_hold_is_no_fixed_point() {
    for (long, said) in [(70., true), (120., false)] {
        let d = Doc::load_str_in(
            &CORE,
            &format!(
                "{PARTS} (assembly root (instance deck deck) {TWO} (instance t mount (axes (origin 0 -15 0) (x 0 1 0) (z 1 0 0)))
                   (wiring loom (wire one a/p/+ b/p/+ (fep-wire 24) t (length {long})) (wire two a/p/- b/p/- (fep-wire 24) t)))"
            ),
            "t",
            Path::new("."),
            &[],
        )
        .unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
        let (claim, ctx) = (d.asserts.iter().find(|a| a.name == "wiring:root/loom/laid/one").map(|a| a.claim.clone()), d.load_ctx());
        let no = claim.is_some_and(|claim| claims::check(&mut view::ModelView::new(d, ctx), claim, None, Default::default()).is_ok_and(|c| c.status == claims::Status::Fails));
        assert_eq!(no, said, "{long}");
    }
}
