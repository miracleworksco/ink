//! `(drive NAME (cable-chain LINK COUNT) ...)`: a cable chain between two clamps that move apart along it. Its links are
//! parts, each hinged on the next at every pose; it has enough of them for the travel, bends no tighter than they let it
//! and climbs over what stands in its run's way.
use super::*;

/// A link 20 mm from hinge to hinge that bends to 28 mm, a rail and a carriage 62 mm over it.
const PARTS: &str = "(import \"std\") (t-span 0 2s)\n\
    (fn plate (y0 y1) (warp (extrude-z (min (circle-2d 7) (move (circle-2d 7) 20 0 0) (move (rect-2d 20 14) 10 0 0)) y0 y1) x z (abs y)))\n\
    (fn link-shape (r) (min (max (plate 9 10.5) (- x 14)) (max (plate 10.5 12) (- 6 x)) (move (box 6 18 2) 10 0 6) (move (box 6 18 2) 10 0 -6)))\n\
    (body link (shape (link-shape 7)) (attr density 1.4g/cm3) (attr bend-radius 28) (attr cable-chain (data width 18 inside 5 outside 5 cable 9))\n\
      (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))\n\
    (body rail (shape (box-bounds -300 0 -20 20 -40 -10)) (frame end (at (rot-x 90))) (frame back (at (rot-z 180) (rot-x 90))) (frame crossed (at)))\n\
    (body car (shape (box-bounds -60 0 -20 20 -10 10)) (frame arm (at (rot-x 90))))\n\
    (def s (* 150 (- 1 (cos (* pi (/ t 1s))))))\n";

/// The carriage from 210 mm behind the rail's end to 90 mm past it, a chain between them.
fn slide(member: &str, stations: &str, height: f64) -> String {
    format!("{PARTS}(assembly root (instance rail rail) (instance car car (at (move -210 0 {height})) (slide x s) (limits 0 300))\n  (drive chain {member} {stations}))\n")
}

const CLAMPS: &str = "(clamp rail end) (clamp car arm)";

fn refusal(s: &Scratch, text: &str) -> String {
    let f = s.model("refused.ink", text);
    let e = refused(s, &["check", &f]);
    format!("{} | {}", e["error"]["message"].as_str().unwrap_or_default(), e["error"]["hint"].as_str().unwrap_or_default())
}

#[test]
fn a_cable_chain_is_its_links_hinged_clear_and_long_enough_over_the_whole_travel() {
    let s = sc("cable_chain");
    // Each hinge meets the next, a wire's path is one length at every pose, and what is not asked is said.
    let more = "(for j (vec 0 3 7 11 15 22) (for k (vec (+ j 1)) (require hinge-$j (value (norm (- (get (frame-of root/chain/link-$j hinge-b) \"origin\") \
                (get (frame-of root/chain/link-$k hinge-a) \"origin\"))) <= 0.1))))\n\
                (require first (value (norm (- (get (frame-of root/chain/link-0 hinge-a) \"origin\") (get (frame-of root/rail end) \"origin\"))) <= 0.05))\n\
                (require last (value (norm (- (get (frame-of root/chain/link-23 hinge-b) \"origin\") (get (frame-of root/car arm) \"origin\"))) <= 0.05))\n";
    let f = s.model("chain.ink", &(slide("(cable-chain link 24)", CLAMPS, 62.0) + more));
    let st = statuses(&run(&s, &["require", &f]));
    for claim in ["drive:root/chain/closure", "drive:root/chain/bend", "hinge-0", "hinge-3", "hinge-7", "hinge-11", "hinge-15", "hinge-22", "first", "last"] {
        assert_eq!(st.get(claim).map(String::as_str), Some("holds"), "{claim}: {st:?}");
    }
    let d = run(&s, &["check", &f]);
    let chain = d["assemblies"].as_array().unwrap().iter().find(|a| a["name"] == "root/chain").unwrap_or_else(|| panic!("{}", pretty(&d)));
    assert_eq!(chain["instances"].as_array().unwrap().len(), 24);
    let link = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/chain/link").unwrap();
    let solved = &link["attrs"]["drive"]["data"];
    assert!(solved["links"] == 24.0 && solved["length"] == 480.0 && solved["radius"] == 31.0 && solved["room"]["cable"] == 9.0, "{}", pretty(solved));
    let i = run(&s, &["interfere", &f]);
    assert!(i["all_pairs_proven_clear"] == true && i["loose"].as_array().unwrap().is_empty(), "{}", pretty(&i));
    assert!(i["not_asked"][0]["why"].as_str().unwrap().contains("clearance of links and wires"), "{}", pretty(&i));
    let left = i["not_asked"][0]["pairs"].as_u64().unwrap();
    assert!(i["not_asked"][0]["within"] == "root/chain" && left > 20 && i["pairs_not_asked"] == left, "{}", pretty(&i));
    // And a proof says so where it sums up.
    let p = run(&s, &["check", &f, "--stage", "proof"]);
    let open = p["not_checked"].as_array().unwrap().iter().find(|q| q["ask"].as_str().unwrap().contains("root/chain")).unwrap_or_else(|| panic!("{}", pretty(&p)));
    assert!(p["pairs_not_asked"] == left && open["why_not"].as_str().unwrap().contains("left out of what is proven clear"), "{}", pretty(&p));
    assert!(open["why_not"].as_str().unwrap().contains("half-circle"), "{}", pretty(open));
}

#[test]
fn too_few_links_says_how_many_and_that_many_do() {
    let s = sc("cable_chain_short");
    let closure = |n: u32| {
        let f = s.model("short.ink", &slide(&format!("(cable-chain link {n})"), CLAMPS, 62.0));
        run(&s, &["require", &f, "--name", "drive:root/chain/closure"])["requirements"][0].clone()
    };
    let r = closure(15);
    assert!(r["status"] == "fails" && r.to_string().contains("This motion takes 18 links, not 15."), "{}", pretty(&r));
    let advice = r["claim"].as_str().unwrap();
    assert!(advice.contains("half-circle") && advice.contains("Recheck clearance"), "{advice}");
    assert_eq!(closure(18)["status"], "holds");
    // Drawn, 17 are short. But at that end of the travel links at 0, a, 3a, 5a and 7a, eleven at b and one at 180 degrees reach (-210, 62),
    // a = 20.0148 and b = 178.6178: no joint turns past 40.03 of the 41.85 its links let it.
    let r = closure(17);
    assert_eq!(r["status"], "unknown", "{}", pretty(&r));
    assert!(r["claim"].as_str().unwrap().contains("On the drawn half-circle: This motion takes 18 links, not 17."), "{}", pretty(&r));
    let notes = r["notes"].to_string();
    assert!(notes.contains("a tighter turn could leave a whole link straight at each clamp") && notes.contains("check reach and clearance there through travel"), "{notes}");
}

/// A wide mount's drawn half-circle takes more chain than a turn at the links' own radius. Short, it proves nothing where a
/// tighter turn could still leave a whole link straight at each clamp; where none could, the chain is too short.
#[test]
fn a_wide_mount_is_too_short_only_where_no_turn_could_reach() {
    let s = sc("cable_chain_reach");
    let ask = |links: u32, height: f64, along: &str| {
        let f = s.model("reach.ink", &slide(&format!("(cable-chain link {links})"), CLAMPS, height).replace("-210", along));
        run(&s, &["require", &f, "--name", "drive:root/chain/closure"])["requirements"][0].clone()
    };
    // Runs 74 apart, 18 links fit round turns of 28 mm and not round one of 37. So do 16, turned 39 degrees at the first clamp's
    // hinge, 41.5 at each of the next three and then straight at 174.5: a joint goes to 41.8. 15 are short however they turn.
    let open = ask(18, 74.0, "-210");
    assert!(open["status"] == "unknown" && open["claim"].as_str().unwrap().contains("On the drawn half-circle: This motion takes 19 links, not 18."), "{}", pretty(&open));
    assert_eq!(ask(16, 74.0, "-210")["status"], "unknown");
    assert_eq!(ask(15, 74.0, "-210")["status"], "fails");
    assert_eq!(ask(19, 74.0, "-210")["status"], "holds");
    // The moving end's other way along, past the fixed one, is the same question.
    assert_eq!(ask(18, 74.0, "-90")["status"], "unknown");
    // No wider than the links bend, there is no other turn.
    assert_eq!(ask(17, 56.0, "-210")["status"], "holds");
    assert_eq!(ask(16, 56.0, "-210")["status"], "fails");
    // Out of any course's reach between the moments looked at first, and open at those.
    let moved = |name: &str, span: &str, by: &str| {
        let text = slide("(cable-chain link 17)", CLAMPS, 62.0).replace("(* 150 (- 1 (cos (* pi (/ t 1s)))))", by).replace(" (limits 0 300)", "").replace("(t-span 0 2s)", span);
        statuses(&run(&s, &["require", &s.model(name, &text)]))
    };
    let quick = moved("quick.ink", "(t-span 0 2s)", "(* -100 (square (sin (* 8 pi (/ t 1s)))))");
    assert_eq!(quick["drive:root/chain/span"], "fails", "{quick:?}");
    // What it does outside the span asked of proves nothing in it.
    let later = moved("later.ink", "(t-span 1s 2s)", "(* -100 (max 0 (- 1 (/ t 1s))))");
    assert!(later["drive:root/chain/closure"] == "unknown" && later["drive:root/chain/span"] == "holds", "{later:?}");
    // A run too short for its knee as drawn is not one told to start climbing too near its clamp.
    let knee = format!(
        "{PARTS}(assembly root (instance low rail) (instance high car (at (move -176 0 80)))\n(drive chain (cable-chain link 17) (clamp low end) (clamp high arm) (climb low (vec 160 0 7) 30)))\n"
    );
    let r = run(&s, &["require", &s.model("knee.ink", &knee), "--name", "drive:root/chain/closure"])["requirements"][0].clone();
    assert_eq!(r["status"], "unknown", "{}", pretty(&r));
}

#[test]
fn a_chain_bent_tighter_than_its_links_fails() {
    let s = sc("cable_chain_bend");
    for (height, holds) in [(56.0, "holds"), (55.0, "fails"), (120.0, "holds")] {
        let f = s.model("bend.ink", &slide("(cable-chain link 30)", CLAMPS, height));
        let d = run(&s, &["require", &f]);
        assert_eq!(statuses(&d).get("drive:root/chain/bend").map(String::as_str), Some(holds), "{height} mm apart");
        let reach = d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "drive:root/chain/closure").unwrap();
        assert_eq!(reach["claim"].as_str().unwrap().contains("half-circle"), height > 56.0);
    }
}

/// Written from either end, hung, on its side or of two links in turn, a chain is the same chain: link k of one is link
/// N - 1 - k of the other, wherever the whole is turned to, its run lifted over the same edge.
#[test]
fn a_chain_is_the_same_from_either_end_and_however_it_is_mounted() {
    let s = sc("cable_chain_ends");
    let ledge = "(body ledge (shape (box-bounds 160 300 -20 20 -40 -4)))\n(assembly (axis (s 0)) (instance rail rail) (instance ledge ledge) (instance car car (at (move -210 0 64)) (slide x s))\n";
    let mut text = format!(
        "{PARTS}{ledge}  (drive a (cable-chain link 24) {CLAMPS} (climb ledge (vec 160 0 -4) 60))\n  (drive b (cable-chain link link 24) (clamp car arm) (clamp rail end) (climb ledge (vec 160 0 -4) 60)))\n"
    );
    text += "(assembly root (instance flat (axis s)) (instance hung (axis s) (at (rot-y 90) (move 0 500 0))) (instance side (axis s) (at (rot-x 90) (move 0 900 0))))\n";
    for mount in ["flat", "hung", "side"] {
        for k in [0, 4, 9, 12, 23] {
            text += &format!(
                "(require {mount}-{k} (value (norm (- (get (frame-of root/{mount}/a/link-{k} hinge-a) \"origin\") (get (frame-of root/{mount}/b/link-{} hinge-b) \"origin\"))) <= 1e-6))\n",
                23 - k
            );
        }
    }
    let f = s.model("ends.ink", &text);
    let st = statuses(&run(&s, &["require", &f]));
    let ours: Vec<_> = st.iter().filter(|(k, _)| ["flat", "hung", "side"].iter().any(|m| k.starts_with(m)) || k.contains("/closure") || k.contains("/bend")).collect();
    assert!(ours.len() == 23 && ours.iter().all(|(_, v)| *v == "holds"), "{st:?}");
    // Lifted over the edge, no link touches what stands there: flat, as its bend comes to the edge, and past it.
    let one = text.replace("  (drive b (cable-chain link link 24) (clamp car arm) (clamp rail end) (climb ledge (vec 160 0 -4) 60))", "");
    let alone = one.split("(assembly root").next().unwrap().to_string() + "(assembly root (instance flat (axis s)))\n";
    let climbs = s.model("climbs.ink", &alone);
    for span in ["0,0.4", "0.42,0.46", "0.6,1"] {
        let d = run(&s, &["interfere", &climbs, "--t-span", span]);
        assert!(d["all_pairs_proven_clear"] == true, "over {span} s: {}", pretty(&d));
    }
    let flat = run(&s, &["interfere", &s.model("flat.ink", &alone.replace(" (climb ledge (vec 160 0 -4) 60)", "")), "--t-span", "0.6,1"]);
    assert!(flat["overlapping_pairs"].as_u64().unwrap() > 0, "with no climb it runs into the ledge: {}", pretty(&flat));
}

#[test]
fn a_chain_that_cannot_be_is_refused_and_says_why() {
    let s = sc("cable_chain_refused");
    let chain = |stations: &str| slide("(cable-chain link 24)", stations, 62.0);
    let climb = |climb: &str| chain(&format!("{CLAMPS} {climb}"));
    let of = |link: &str| slide("(cable-chain link 24)", CLAMPS, 62.0).replace("(attr bend-radius 28)", link);
    for (text, says) in [
        (chain("(clamp rail back) (clamp car arm)"), "its two ends leave the same way"),
        (chain("(clamp rail crossed) (clamp car arm)"), "its pins parallel"),
        (chain("(clamp rail end)"), "held at its two ends"),
        (chain(&format!("{CLAMPS} (tension 5N)")), "pulls nothing"),
        (chain(&format!("{CLAMPS} (attr color \"red\")")), "its attributes are that body's"),
        (slide("(cable-chain link 24)", CLAMPS, 15.0), "too near for links 20 mm long"),
        (slide("(cable-chain link 24.5)", CLAMPS, 62.0), "a whole number"),
        (slide("(cable-chain rail 24)", CLAMPS, 62.0), "has no frame 'hinge-a'"),
        (of(""), "does not say the least radius"),
        (of("(attr bend-radius 9)"), "part at their hinges"),
        (of("(attr bend-radius 15)"), "part at their hinges"),
        (slide("(cable-chain link 24)", CLAMPS, 62.0).replace("(move 20 0 0))))", "(move (+ 20 (* 5 (/ t 1s))) 0 0))))"), "reads no t and no param"),
        (climb("(climb rail (vec 160 0 -9))"), "climbs over nothing there"),
        (climb("(climb rail (vec 160 0 12))"), "over a fifth of its height"),
        (climb("(climb rail (vec 60 0 -4) 40)"), "a link or more before"),
        (climb("(climb rail (vec 160 0 -4) 5)"), "a link (20 mm) or more"),
    ] {
        let said = refusal(&s, &text);
        assert!(said.contains(says), "wanted '{says}', got: {said}");
    }
}

/// Only a chain's own links are left out: a contact written of a thing with itself excuses its zone, and nothing else.
#[test]
fn a_contact_of_a_part_with_itself_hides_no_clash() {
    let s = sc("self_contact");
    let two = "(body cube (shape (box 10 10 10)))\n(assembly pair (instance a cube) (instance b cube))\n";
    let f = s.model("pair.ink", &format!("(import \"std\")\n{two}(assembly root (instance pair pair) (contact pair pair (move (box 1 1 1) 100 0 0)))\n"));
    let i = run(&s, &["interfere", &f]);
    assert!(i["overlapping_pairs"] == 1 && i["all_pairs_proven_clear"] == false && i["not_asked"].is_null(), "{}", pretty(&i));
}

#[test]
fn links_in_turn_are_held_to_what_each_says() {
    let s = sc("cable_chain_turn");
    let wide = "(body wide (shape (link-shape 7)) (attr bend-radius 32) (attr cable-chain (data width 16 inside 5 outside 4 cable 8))\n\
                (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))\n";
    for member in ["(cable-chain link wide 24)", "(cable-chain wide link 24)"] {
        let f = s.model("turn.ink", &slide(member, CLAMPS, 62.0).replace("(assembly root", &format!("{wide}(assembly root")));
        assert_eq!(statuses(&run(&s, &["require", &f])).get("drive:root/chain/bend").map(String::as_str), Some("fails"), "{member}");
        let d = run(&s, &["check", &f]);
        let link = d["bodies"].as_array().unwrap().iter().find(|b| b["name"] == "root/chain/link").unwrap();
        let solved = &link["attrs"]["drive"]["data"];
        assert!(
            solved["least_radius"] == 32.0 && solved["room"] == serde_json::json!({"width": 16.0, "inside": 5.0, "outside": 4.0, "cable": 8.0}),
            "{member}: {}",
            pretty(solved)
        );
    }
}

/// Where a run climbs, the link at its clamp lies straight before it does. Worked out, it leaves room for one or is refused;
/// said too near, the claim fails as the link itself does.
#[test]
fn a_climb_leaves_a_whole_link_straight_at_its_clamp() {
    let s = sc("cable_chain_knee");
    let text = |edge: u32, from: &str| {
        format!(
            "{PARTS}(assembly root (instance low rail) (instance high car (at (move -80 0 80)))\n(drive chain (cable-chain link 18) (clamp low end) (clamp high arm) (climb low (vec {edge} 0 7) {from})))\n\
             (require straight (value (norm (- (get (frame-of root/chain/link-0 hinge-b) \"origin\") (vec 20 0 0))) <= 1e-3))\n"
        )
    };
    let whole = |edge: u32, from: &str| {
        let st = statuses(&run(&s, &["require", &s.model("knee.ink", &text(edge, from))]));
        (st["drive:root/chain/closure"].clone(), st["straight"].clone())
    };
    let both = |v: &str| (v.to_string(), v.to_string());
    assert_eq!(whole(95, ""), both("holds"));
    assert_eq!(whole(75, "20"), both("fails"));
    let e = refusal(&s, &text(75, ""));
    assert!(e.contains("it has to leave what it lies on a link or more before"), "{e}");
}

#[test]
fn a_chain_set_wider_than_it_bends_says_that_a_real_one_sags() {
    let s = sc("cable_chain_wide");
    let bend = |height: f64| {
        let f = s.model("wide.ink", &slide("(cable-chain link 30)", CLAMPS, height));
        run(&s, &["require", &f, "--name", "drive:root/chain/bend"])["requirements"][0].to_string()
    };
    assert!(bend(120.0).contains("a real one sags flatter") && !bend(60.0).contains("sags"), "{}", bend(120.0));
}
