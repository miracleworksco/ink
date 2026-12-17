use super::*;
use serde_json::json;

/// Cubes 10 mm on a side, 0.5 mm apart in an 8 x 10 grid, so each touches none but is within 1 mm of its neighbours.
fn grid(more: &str) -> String {
    let mut text = String::from("(import \"std\")\n(body cube (shape (box 10 10 10)))\n(body floor (shape (+ z 5.5)))\n(assembly root\n");
    for i in 0..8 {
        for j in 0..10 {
            text += &format!("  (instance c{i}-{j} cube (at (move {} {} 0)))\n", 10.5 * i as f64, 10.5 * j as f64);
        }
    }
    text + more + ")\n"
}

const FLOATING: &str = "  (instance f cube (at (move -20 0 0)))\n";

#[test]
fn interfere_names_the_one_part_floating_among_eighty() {
    let s = Scratch::new("interfere-loose");
    let t0 = std::time::Instant::now();
    let d = s.ink(["interfere", &s.model("floating.ink", &grid(FLOATING))]).ok();
    let took = t0.elapsed().as_secs_f64();
    assert!(d["loose"] == json!([["root/f"]]) && d["overlapping_pairs"] == 0 && d["undecided_pairs"] == 0, "{}", pretty(&d));
    assert_eq!(d["all_pairs_proven_clear"], true);
    assert!(
        d["loose_note"].as_str().is_some_and(|n| n.starts_with("LOOSE: 1 part touches no other part, none within 1 mm and no relation or joint joining it: root/f.")),
        "{}",
        pretty(&d)
    );
    assert!(took < 60.0, "81 parts took {took:.1} s");

    let d = s.ink(["interfere", &s.model("held.ink", &grid(""))]).ok();
    assert!(d["loose"] == json!([]) && d.get("loose_note").is_none() && d["overlapping_pairs"] == 0, "{}", pretty(&d));
    let group = format!("{FLOATING}  (instance g cube (at (move -20 10.5 0)))\n");
    let d = s.ink(["interfere", &s.model("group.ink", &grid(&group))]).ok();
    assert_eq!(
        d["loose_note"],
        "LOOSE: 2 parts touch no other part, none within 1 mm and no relation or joint joining them: root/f, root/g (touching only each other). Nothing holds them, or what does is no part in the file (a pin, a standoff, a belt)."
    );
    let related = s.model("related.ink", &grid(&format!("{FLOATING}  (contact f c0-0 (box 1 1 1))\n")));
    assert_eq!(s.ink(["interfere", &related]).ok()["loose"], json!([]));
}

#[test]
fn a_part_with_no_box_is_named_only_where_proven_apart() {
    let s = Scratch::new("interfere-loose-unbounded");
    let d = s.ink(["interfere", &s.model("floor.ink", &grid(&format!("{FLOATING}  (instance floor floor)\n")))]).ok();
    let named: Vec<&str> = d["loose"].as_array().unwrap().iter().flat_map(|g| g.as_array().unwrap()).filter_map(|p| p.as_str()).collect();
    assert!(named.iter().all(|&p| p == "root/f"), "{}", pretty(&d));
}

#[test]
fn interfere_says_loose_at_the_start_of_the_motion_and_not_for_a_target() {
    let s = Scratch::new("interfere-loose-moving");
    let moving = grid("  (instance f cube (at (move (- -10.5 (* 9.5 (/ t 1s))) 0 0)))\n").replace("(body cube", "(t-span 0 1s)\n(body cube");
    assert_eq!(s.ink(["interfere", &s.model("leaving.ink", &moving)]).ok()["loose"], json!([]));
    let left = moving.replace("(t-span 0 1s)", "(t-span 1s 2s)");
    let d = s.ink(["interfere", &s.model("left.ink", &left)]).ok();
    assert!(d["loose"] == json!([["root/f"]]) && d["loose_note"].as_str().is_some_and(|n| n.ends_with("Checked at the start of the motion.")), "{}", pretty(&d));
    let d = s.ink(["interfere", &s.model("floating.ink", &grid(FLOATING)), "--target", "root"]).ok();
    assert_eq!(d["loose"], json!([["root/f"]]));
    let bridged = s.model(
        "bridged.ink",
        "(import \"std\")\n(body cube (shape (box 10 10 10)))\n(body bar (shape (box 19 10 10)))\n\
         (assembly two (instance a cube) (instance b cube (at (move 30 0 0))))\n(assembly root (instance t two) (instance c bar (at (move 15 0 0))))\n",
    );
    assert_eq!(s.ink(["interfere", &bridged]).ok()["loose"], json!([]));
    let d = s.ink(["interfere", &bridged, "--target", "two"]).ok();
    assert!(d.get("loose").is_none() && d["overlapping_pairs"] == 0, "{}", pretty(&d));
}

#[test]
fn a_shared_frame_rounding_a_gap_under_1_mm_joins_nothing() {
    // 45° turns each part's offset in the sub-assembly's frame, rounded there: 11 + 2^-29 apart becomes 11, a gap of
    // 1 - 2^-30 mm, though as placed it is 1 + 2^-30.
    let s = Scratch::new("interfere-loose-framed");
    let (w, c) = (10.0 + 2f64.powi(-30), 11.0 + 2f64.powi(-29));
    let text = format!(
        "(import \"std\")\n(body cube (shape (box {w} {w} {w})))\n(assembly two (instance a cube) (instance b cube (at (move {c} 0 0))))\n\
         (assembly root (instance p two (at (rot-z 45))))\n"
    );
    let d = s.ink(["interfere", &s.model("framed.ink", &text)]).ok();
    assert!(d["loose"] == json!([["root/p/b"]]) && d["overlapping_pairs"] == 0, "{}", pretty(&d));
    let near = text.replace(&format!("{c}"), &format!("{}", c - 2f64.powi(-20)));
    assert_eq!(s.ink(["interfere", &s.model("near.ink", &near)]).ok()["loose"], json!([]));
}

#[test]
fn a_part_on_a_joint_anchored_to_another_is_held_by_it() {
    let s = Scratch::new("interfere-loose-joint");
    let text = "(import \"std\")\n(body cube (shape (box 10 10 10)) (frame top (at (move 0 0 20))) (frame low (at (move 0 0 -20))) (frame side (at (move 20 0 0))))\n\
        (assembly unit (instance hub cube) (instance arm cube (frame-of hub low) (turn z 30deg)))\n\
        (assembly root (instance base cube) (instance arm cube (frame-of base top) (turn z 30deg)) (instance car cube (frame-of base side) (slide x 2))\n\
          (instance u unit (at (move 0 10.5 0))) (instance f cube (at (move -40 0 0))))\n";
    let d = s.ink(["interfere", &s.model("joint.ink", text)]).ok();
    assert!(d["loose"] == json!([["root/f"]]) && d["overlapping_pairs"] == 0, "{}", pretty(&d));

    // A joint rests on the frame its WHERE gives, not on every frame read on the way: `f`, read and left unused, holds
    // nothing, and the joint holds `arm` (10 mm above `base`) on `base` alone.
    let unused = "(import \"std\")\n(body cube (shape (box 10 10 10)))\n\
        (assembly root (instance base cube) (instance f cube (at (move 100 0 0)))\n\
          (instance arm cube (let ((unused (frame-of f))) (at (move 0 0 20) (frame-of base))) (turn z 30deg)))\n";
    let d = s.ink(["interfere", &s.model("unused.ink", unused)]).ok();
    assert!(d["loose"] == json!([["root/f"]]) && d["overlapping_pairs"] == 0, "{}", pretty(&d));

    // A constant `select` on frames rests only on the chosen branch, not the discarded one.
    let const_sel = "(import \"std\")\n(body cube (shape (box 10 10 10)))\n\
        (assembly root (instance base cube) (instance spare cube (at (move 100 0 0)))\n\
          (instance arm cube (select -1 (at (move 0 0 20) (frame-of base)) (frame-of spare)) (turn z 30deg)))\n";
    let d = s.ink(["interfere", &s.model("const-sel.ink", const_sel)]).ok();
    assert!(d["loose"] == json!([["root/spare"]]) && d["overlapping_pairs"] == 0, "{}", pretty(&d));

    // A frame passed from caller `root` into child assembly `carrier` — directly OR captured in a lambda —
    // resolves against `root` (`root/base`), never against `carrier`'s own detached `base` (`root/c/base`).
    let caller_frame = "(import \"std\")\n(body cube (shape (box 10 10 10)))\n\
        (assembly (carrier (anchor (at)))\n\
          (instance base cube (at (move 100 0 0)))\n\
          (instance arm cube (at (move 0 0 20) anchor) (turn z 30deg)))\n\
        (assembly root\n\
          (instance base cube)\n\
          (instance c (carrier (frame-of base))))\n";
    let d = s.ink(["interfere", &s.model("caller-frame.ink", caller_frame)]).ok();
    assert!(d["loose"] == json!([["root/c/base"]]) && d["overlapping_pairs"] == 0, "{}", pretty(&d));

    let callback_frame = "(import \"std\")\n(body cube (shape (box 10 10 10)))\n\
        (assembly (carrier (anchor (lambda () (at))))\n\
          (instance base cube (at (move 100 0 0)))\n\
          (instance arm cube (at (move 0 0 20) (anchor)) (turn z 30deg)))\n\
        (assembly root\n\
          (instance base cube)\n\
          (instance c (carrier (let ((f (frame-of base))) (lambda () f)))))\n";
    let d = s.ink(["interfere", &s.model("callback-frame.ink", callback_frame)]).ok();
    assert!(d["loose"] == json!([["root/c/base"]]) && d["overlapping_pairs"] == 0, "{}", pretty(&d));

    // Passing the same caller frame to `carrier` directly AND through `wrapper` must not share a cached
    // assembly whose `up` depth only matches the shallower call site.
    let cached_depths = "(import \"std\")\n(body cube (shape (box 10 10 10)))\n\
        (assembly (carrier (anchor (at)))\n\
          (instance arm cube (at (move 0 0 20) anchor) (turn z 30deg)))\n\
        (assembly (wrapper (anchor (at)))\n\
          (instance c (carrier anchor) (at (move 40 0 0))))\n\
        (assembly root\n\
          (instance base cube)\n\
          (instance direct (carrier (frame-of base)))\n\
          (instance nested (wrapper (frame-of base))))\n";
    let d = s.ink(["interfere", &s.model("cached-depths.ink", cached_depths)]).ok();
    assert!(d["loose"] == json!([]) && d["overlapping_pairs"] == 0, "{}", pretty(&d));

    // A legal instance literally named `..` keeps its joint connection without being treated as a parent-pop.
    let dotdot = "(import \"std\")\n(body cube (shape (box 10 10 10)))\n\
        (assembly root (instance .. cube)\n\
          (instance arm cube (at (move 0 0 20) (frame-of ..)) (turn z 30deg)))\n";
    let d = s.ink(["interfere", &s.model("dotdot.ink", dotdot)]).ok();
    assert!(d["loose"] == json!([]) && d["overlapping_pairs"] == 0, "{}", pretty(&d));
}

#[test]
fn a_whole_design_by_another_name_is_checked_and_a_part_of_it_is_not() {
    let s = Scratch::new("interfere-loose-named");
    let m = s.model(
        "machine.ink",
        "(import \"std\")\n(body cube (shape (box 10 10 10)))\n(body bar (shape (box 19 10 10)))\n\
         (assembly two (instance a cube) (instance b cube (at (move 30 0 0))))\n\
         (assembly machine (instance t two) (instance c bar (at (move 15 0 0))) (instance f cube (at (move -40 0 0))))\n",
    );
    let d = s.ink(["interfere", &m, "--target", "machine"]).ok();
    assert!(d["loose"] == json!([["machine/f"]]) && d["loose_note"].as_str().is_some_and(|n| n.contains("machine/f")), "{}", pretty(&d));
    for part in ["machine/t", "two"] {
        let d = s.ink(["interfere", &m, "--target", part]).ok();
        assert!(d["all_pairs_proven_clear"] == true && d["verification_scope"]["target"] == part, "{d}");
        assert!(d.get("loose").is_none() && d.get("loose_note").is_none() && d["overlapping_pairs"] == 0, "{part}: {}", pretty(&d));
    }
}

#[test]
fn a_definition_placed_with_arguments_is_a_part_and_not_a_whole_design() {
    // `root` places `unit` as `(unit 40)`, a copy built from it; `unit` alone, its two cubes 20 mm apart, is no design.
    let s = Scratch::new("interfere-loose-argued");
    let m = s.model(
        "argued.ink",
        "(import \"std\")\n(body cube (shape (box 10 10 10)))\n\
         (assembly (unit (d 30)) (instance a cube) (instance b cube (at (move d 0 0))))\n(assembly root (instance u (unit 40)))\n",
    );
    let d = s.ink(["interfere", &m, "--target", "unit"]).ok();
    assert!(d.get("loose").is_none() && d.get("loose_note").is_none() && d["overlapping_pairs"] == 0, "{}", pretty(&d));
    let d = s.ink(["interfere", &m]).ok();
    assert!(d["loose"].as_array().is_some_and(|g| g.len() == 1), "{}", pretty(&d));

    // A sub-assembly placed only inside a generated copy (`(carrier 1)`) is still placed: `--target machine` runs loose
    // detection, `--target addon` omits it, and default `ink render` picks sole top-level assembly `machine` (not `addon`).
    let gen_src = "(import \"std\")\n(body cube (shape (box 10 10 10)))\n\
        (assembly addon (instance a cube) (instance b cube (at (move 30 0 0))))\n\
        (assembly (carrier (n 0)) (instance c cube) (for i (range n) (instance a addon (at (move 20 0 0)))))\n\
        (assembly machine (instance m (carrier 1)))\n";
    let gm = s.model("gen.ink", gen_src);
    let d = s.ink(["interfere", &gm, "--target", "machine"]).ok();
    assert!(d["loose"].as_array().is_some_and(|g| !g.is_empty()), "{}", pretty(&d));
    let d = s.ink(["interfere", &gm, "--target", "addon"]).ok();
    assert!(d.get("loose").is_none(), "{}", pretty(&d));
    let info = s.ink(["render", &gm, "--out", &s.path("gen.png"), "--size", "32"]).ok();
    assert_eq!(info["target"], "machine", "default render must pick sole top-level assembly `machine` (not `addon`): {}", pretty(&info));
}
