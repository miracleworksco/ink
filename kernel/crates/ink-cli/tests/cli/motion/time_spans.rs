use super::*;

const ARM: &str = r#"(import "std")
(param lift 0)
(body arm (shape (move (box 35 4 4) 17.5 0 (+ 10 lift))))
(body post (shape (move (cylinder-z 3 20) 30 0 0)))
(assembly root (instance arm arm (at (rot-z (* 360 (/ t 1s))))) (instance post post))
(require clear (disjoint (shape-of root/arm) (shape-of root/post)))
"#;

#[test]
fn an_arm_turned_into_a_post_fails_at_a_moment_and_lifted_clear_holds_for_all_t() {
    let s = Scratch::new("motion-arm");
    let mo = s.model("motion.ink", ARM);
    let a = row(s.ink(["require", &mo, "--t-span", "0:1"]));
    assert!(verdict(&a) == "fails" && has(&a, "t"), "{}", pretty(&a));
    let a = row(s.ink(["require", &mo, "--t-span", "0:1", "--param", "lift=15"]));
    assert!(verdict(&a) == "holds" && nums(&a["motion"]["span"]) == [0.0, 1.0] && a["motion"]["how"] != "measured", "{}", pretty(&a));
    let d = s.ink(["interfere", &mo, "--t-span", "0:1", "--param", "lift=15"]).ok();
    let n = rows(&d).len();
    assert!(rows(&d).iter().all(|p| has(p, "ms")), "{}", pretty(&d));
    assert!(d["overlapping_pairs"] == 0 && verdicts(&d).iter().all(|v| v == "holds") && n as u64 + d["pairs_apart_by_bounding_boxes"].as_u64().unwrap() == 1, "{}", pretty(&d));
}

#[test]
fn ratings_warn_only_for_motion_reaching_the_assembly() {
    let s = Scratch::new("rating-clock");
    for (name, angle, warns) in [("parked", "0", false), ("delayed", "(max 0 (- (/ t 1s) 10))", true)] {
        let file = s.model(
            &format!("{name}.ink"),
            &format!(
                r#"(import "std")
(def unused (* 2 t))
(body rotor (shape (sphere 1)) (frame shaft (at)))
(assembly drive (instance r rotor (at) (turn z {angle}) (fact radial-load shaft 1N)))
(assembly root (instance motor drive))
(require parked-or-running (within-ratings root/motor))"#
            ),
        );
        for args in [vec!["check", &file], vec!["check", &file, "--load"]] {
            let d = s.ink(args).ok();
            let w = d["warnings"].to_string();
            assert_eq!(w.contains("states no t-span"), warns, "{name}: {w}");
            assert_eq!(w.contains("requirement parked-or-running"), warns, "{name}: {w}");
        }
    }
}

/// A claim is asked at one moment for what it reads: a moving body elsewhere in
/// the file, or a solve on t it does not read, leaves a still claim alone.
#[test]
fn a_claim_is_asked_at_one_moment_for_what_it_reads_not_for_the_file() {
    let s = Scratch::new("motion-one-moment-reads");
    let m = s.model(
        "m.ink",
        "(import \"std\")\n(param lift 0)\n(body ball (shape (sphere 1)))\n(body flier (shape (move (sphere 1) (* 10 (/ t 1s)) 0 0)))\n\
         (def late (* 2 t))\n(require still (value lift >= 0))\n(require ball-small (subset (shape-of ball) (box 4 4 4)))\n\
         (require clock (value late >= 0s))\n(require flier-small (subset (shape-of flier) (box 4 4 4)))\n",
    );
    let d = s.ink(["require", &m]).ok();
    let row = |n: &str| rows(&d).iter().find(|r| r["name"] == n).cloned().unwrap_or_else(|| panic!("no {n}:\n{}", pretty(&d)));
    let note = d["note"].as_str().unwrap_or("");
    for name in ["still", "ball-small"] {
        assert!(!has(&row(name), "one_moment") && !note.contains(&format!("claim {name}")), "{name} reads no t: {}", pretty(&d));
    }
    for name in ["clock", "flier-small"] {
        assert!(row(name)["one_moment"] == 0.0 && note.contains(&format!("claim {name}")), "{name} reads t: {}", pretty(&d));
    }
    let c = s.ink(["check", &m]).ok();
    let w = c["warnings"].to_string();
    assert!(w.contains("claim clock") && w.contains("claim flier-small") && !w.contains("claim still") && !w.contains("claim ball-small"), "{w}");
}

#[test]
fn t_span_is_refused_outside_assert_and_interfere_with_a_hint() {
    let s = Scratch::new("motion-tspan-hint");
    let mo = s.model("motion.ink", ARM);
    let d = s.ink(["bounds", &mo, "--t-span", "0:1", "--target", "root/arm"]).err();
    assert!(d["error"]["hint"].as_str().unwrap_or("").contains("--t-span is an option of"), "{}", pretty(&d));
}

#[test]
fn a_box_found_at_load_holds_over_the_wider_span_of_an_import() {
    let s = Scratch::new("motion-import-wider");
    s.model("slider.ink", "(import \"std\")\n(t-span -1s 1s)\n(body block (shape (box 2 2 2)))\n(assembly slider (instance b block (at) (slide x (* 2mm/s t))))\n");
    let m = s.model(
        "design.ink",
        "(import \"std\")\n(import \"slider.ink\" as m)\n(t-span 0 2s)\n\
        (def reach (bounds (move (box 2 2 2) (* -2 (/ t 1s)) 0 0)))\n(body post (shape (box 2 2 2)))\n\
        (assembly root (instance slider m.slider) (instance post post (at (move (nth (nth reach 1) 0) 4 0))))\n",
    );
    // The pair is asked from the import's -1 s to the design's 2 s, and what the design bounded holds from -1 s too.
    let clear = s.ink(["interfere", &m]).ok();
    assert_eq!(clear["verdict"], "passed", "{}", pretty(&clear));
    assert_eq!(nums(&clear["verification_scope"]["t_span"]), [-1.0, 2.0], "{}", pretty(&clear));
}

#[test]
fn an_imported_claim_is_checked_over_the_span_of_the_file_it_is_written_in() {
    let s = Scratch::new("motion-import-span");
    let ball = "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere 1)))\n(assembly root (instance b ball (at) (slide x (* 10mm/s t))))\n\
        (require inside (subset (shape-of root/b) (box 4 4 4)))\n(require still (subset (sphere 1) (box 4 4 4)))\n\
        (require in-run (subset (shape-of root/b) (move (box 30 4 4) 5 0 0)))\n";
    s.model("ball.ink", ball);
    s.model(
        "cube.ink",
        "(import \"std\")\n(t-span 0 0.1s)\n(body cube (shape (box 1 1 1)))\n(assembly cubes (instance c cube (at) (slide y (* 10mm/s t))))\n\
        (require cube-in (subset (shape-of cubes/c) (box 4 4 4)))\n",
    );
    s.model(
        "loose.ink",
        "(import \"std\")\n(body pin (shape (sphere 1)))\n(assembly pins (instance p pin (at) (slide z (* 10mm/s t))))\n\
        (require pin-in (subset (shape-of pins/p) (box 4 4 4)))\n",
    );
    let row_of = |d: &Value, n: &str| rows(d).iter().find(|r| r["name"] == n).cloned().unwrap_or_else(|| panic!("no {n}:\n{}", pretty(d)));
    let fails_past_0 = |r: &Value, span: [f64; 2]| verdict(r) == "fails" && num(&r["t"]) > 0.1 && nums(&r["motion"]["span"]) == span;
    for (name, text) in [("plain.ink", "(import \"ball.ink\")"), ("ns.ink", "(import \"ball.ink\" as m)")] {
        let w = s.model(name, &format!("(import \"std\")\n{text}\n"));
        let d = s.ink(["require", &w, "--imports"]).ok();
        let p = if name == "ns.ink" { "m." } else { "" };
        let (inside, still) = (row_of(&d, &format!("{p}inside")), row_of(&d, &format!("{p}still")));
        assert!(fails_past_0(&inside, [0.0, 1.0]) && d["all_yes"] == false, "{name}: {}", pretty(&d));
        assert!(verdict(&still) == "holds" && !has(&still, "motion") && !note(&still).contains("t = 0 only"), "{name}: {}", pretty(&still));
        let run = row_of(&d, &format!("{p}in-run"));
        assert!(verdict(&run) == "holds" && nums(&run["motion"]["span"]) == [0.0, 1.0] && run["motion"]["how"] == "t ranged", "{name}: {}", pretty(&run));
        let c = s.ink(["check", &w]).ok();
        let spans: Vec<(&String, Vec<f64>)> = c["import_t_spans"].as_object().into_iter().flatten().map(|(f, s)| (f, nums(s))).collect();
        assert!(c["t_span"].is_null() && spans.len() == 1 && spans[0].0.ends_with("ball.ink") && spans[0].1 == [0.0, 1.0], "{}", pretty(&c));
    }
    let w = s.model(
        "both.ink",
        "(import \"std\")\n(import \"ball.ink\")\n(import \"cube.ink\")\n(import \"loose.ink\")\n(t-span 0 0.05s)\n\
        (require mine (subset (shape-of root/b) (box 4 4 4)))\n",
    );
    let d = s.ink(["require", &w, "--imports"]).ok();
    assert!(fails_past_0(&row_of(&d, "inside"), [0.0, 1.0]), "{}", pretty(&d));
    let cube = row_of(&d, "cube-in");
    assert!(verdict(&cube) == "holds" && nums(&cube["motion"]["span"]) == [0.0, 0.1], "{}", pretty(&cube));
    for n in ["pin-in", "mine"] {
        let r = row_of(&d, n);
        assert!(verdict(&r) == "holds" && nums(&r["motion"]["span"]) == [0.0, 0.05], "{n}: {}", pretty(&r));
    }
    let d = s.ink(["require", &w, "--imports", "--t-span", "0:0.05"]).ok();
    assert!(rows(&d).iter().all(|r| verdict(r) == "holds"), "{}", pretty(&d));
    let w = s.model("still.ink", "(import \"std\")\n(import \"loose.ink\")\n");
    let d = s.ink(["require", &w, "--imports"]).ok();
    let pin = row_of(&d, "pin-in");
    let top = d["note"].as_str().unwrap_or("");
    assert!(verdict(&pin) == "holds" && !has(&pin, "motion") && pin["one_moment"] == 0.0 && top.contains("claim pin-in at t = 0"), "{}", pretty(&d));
    let warned_by = |file: &str, what: &str, load: bool| {
        let c = s.ink(["check", file].into_iter().chain(load.then_some("--load"))).ok();
        c["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().is_some_and(|w| w.starts_with("the file reads t but states no t-span") && w.contains(what))))
    };
    let warned = |file: &str, what: &str| warned_by(file, what, false);
    assert!(warned(&w, "claim pin-in") && warned(&s.path("loose.ink"), "claim pin-in"), "an importer asks its import's claim at one moment too");
    let pinned = s.model(
        "pinned.ink",
        "(import \"std\")\n(body pin (shape (sphere 1)))\n(body post (shape (move (sphere 1) 10 0 0)))\n\
        (assembly pins (instance p pin (at) (slide z (* 10mm/s t))) (instance q post))\n",
    );
    let i = s.ink(["interfere", &pinned, "--target", "pins"]).ok();
    assert!(i["note"].as_str().is_some_and(|n| n.contains("instance pins/p at t = 0")), "{}", pretty(&i));
    assert!(warned(&pinned, "instance pins/p"), "an assembly interfere would ask at one moment, as it names it");
    s.model("spanned.ink", "(t-span 2s 3s)\n(require covered (value t >= 0s))\n");
    let mixed = s.model("mixed.ink", "(require first (value t < 1s))\n(import \"spanned.ink\")\n");
    let d = s.ink(["require", &mixed, "--imports"]).ok();
    let top = d["note"].as_str().unwrap_or("");
    assert!(
        row_of(&d, "first")["one_moment"] == 0.0 && !has(&row_of(&d, "covered"), "one_moment") && top.contains("claim first at t = 0") && !top.contains("covered"),
        "{}",
        pretty(&d)
    );
    let bound = s.model("bound.ink", "(def q t)\n(require bound-only (value q >= 0))\n");
    let d = s.ink(["require", &bound, "--imports"]).ok();
    assert!(row_of(&d, "bound-only")["one_moment"] == 0.0 && d["note"].as_str().is_some_and(|n| n.contains("claim bound-only")), "{}", pretty(&d));
    assert!(warned(&bound, "claim bound-only"), "a claim reading t");
    let zone = s.model(
        "zone.ink",
        "(import \"std\")\n(body ball (shape (sphere 1)))\n(assembly root (instance a ball) (instance b ball (at (move 1 0 0)))\n\
        (contact a b (move (sphere 10) (* 100 (/ t 1s)) 0 0)))\n",
    );
    let i = s.ink(["interfere", &zone]).ok();
    assert!(rows(&i)[0]["one_moment"] == 0.0 && i["note"].as_str().is_some_and(|n| n.contains("pair root/a & root/b at t = 0")), "{}", pretty(&i));
    assert!(warned(&zone, "pair root/a & root/b"), "a zone reading t");
    let apart = s.model(
        "unused-zone.ink",
        "(import \"std\")\n(body ball (shape (sphere 1)))\n(assembly root (instance a ball) (instance b ball (at (move 10 0 0)))\n\
        (contact a b (move (sphere 10) (* 100 (/ t 1s)) 0 0)))\n",
    );
    let i = s.ink(["interfere", &apart]).ok();
    assert!(i["pairs_apart_by_bounding_boxes"] == 1 && i.get("note").is_none() && !warned(&apart, ""), "{}", pretty(&i));
    for (name, x, what) in [("bodies.ink", 10, "instance a"), ("bodies-near.ink", 1, "pair a & b")] {
        let f = s.model(name, &format!("(import \"std\")\n(body a (shape (move (sphere 1) (* 10 (/ t 1s)) 0 0)))\n(body b (shape (move (sphere 1) {x} 0 0)))\n"));
        let i = s.ink(["interfere", &f]).ok();
        assert!(i["note"].as_str().is_some_and(|n| n.contains(&format!("{what} at t = 0"))) && warned(&f, what), "{name}: {}", pretty(&i));
    }
    let wrap = s.model("bodies-wrap.ink", "(import \"bodies-near.ink\" as m)\n");
    assert!(warned(&wrap, "pair m.a & m.b"), "an importer's default target");
    let near = s.path("bodies-near.ink");
    assert!(!warned_by(&near, "", true) && warned_by(&bound, "claim bound-only", true), "--load runs no planner");
    let many = s.model("many.ink", &(0..12).map(|k| format!("(require c{k} (value t >= {k}s))\n")).collect::<String>());
    let c = s.ink(["check", &many, "--load"]).ok();
    let w = c["warnings"].to_string();
    assert!(w.contains("claim c0, claim c1, claim c2 and 9 more") && !w.contains("claim c3"), "{w}");
    let sole = s.model("sole.ink", "(import \"std\")\n(body ball (shape (sphere 1)))\n(assembly root (instance b ball (at) (slide x (* 10mm/s t))))\n");
    assert!(!warned(&sole, ""), "one instance: interfere refuses, assert has no claim");
    let d = s.ink(["require", &bound, "--t", "0.5"]).ok();
    assert!(d.get("note").is_none() && !has(&row_of(&d, "bound-only"), "one_moment"), "a moment asked is the question: {}", pretty(&d));
    s.model(
        "wall.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere 1)))\n(body wall (shape (move (box 1 10 10) 5 0 0)))\n\
        (assembly root (instance w wall) (instance b ball (at) (slide x (* 10mm/s t))))\n",
    );
    let d = s.ink(["interfere", &s.model("walled.ink", "(import \"std\")\n(import \"wall.ink\")\n")]).ok();
    assert!(d["overlapping_pairs"] == 1 && num(&rows(&d)[0]["t"]) > 0.0, "{}", pretty(&d));
    assert_eq!(d["verification_scope"]["t_span"], serde_json::json!([0.0, 1.0]));
    assert_eq!(d["all_pairs_proven_clear"], false);
    let pose = s.ink(["interfere", &s.path("wall.ink"), "--t", "0", "--target", "root"]).ok();
    assert_eq!(pose["overlapping_pairs"], 0);
    assert_eq!(pose["all_pairs_proven_clear"], true);
    assert_eq!(pose["verification_scope"], serde_json::json!({"at_time":0.0, "target":"root", "instances":2, "outside_contact_zones":true}));
}

pub const SPANNED_PART: &str = "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere 5)))\n\
    (assembly moving (instance a ball) (instance b ball (at (move (* 8 (- 1 (/ t 1s))) (* 8 (- 1 (/ t 1s))) 0))))\n";
pub const SPANNED_PATH: &str = "(import \"spanned-part.ink\" as m)\n\
    (assembly outer (instance inner m.moving (at (rot-z 30) (move 50 0 0))))\n\
    (assembly root (instance carried m.moving) (instance outer outer (at (rot-x 40) (move 0 100 0))))\n";
const DRIVE: &str = "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere 1)) (frame seat (at)))\n(def offset (* 10 (/ t 1s)))\n\
    (def where (at (move offset 0 0)))\n(assembly driver (instance b ball where))\n";
const DRIVE_ARG: &str = "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere 1)))\n(assembly (driver (d 0)) (instance b ball (at (move d 0 0))))\n";
const STATIC_PAIR: &str = "(import \"std\")\n(body block (shape (box 10 10 10)))\n(assembly pair (instance a block) (instance b block (at (move 7 0 0))))\n";
const CONTACT_PARENT: &str = "(import \"static-pair.ink\" as child)\n(import \"std\")\n(t-span 0 1s)\n\
    (assembly parent (instance carried child.pair (at (rot-z 23) (move 100 200 0)))\n\
    \x20 (contact carried/a carried/b (move (box 40 40 40) (* 100 (/ t 1s)) 0 0)))\n";
const SHORT_DRIVE: &str = "(import \"std\")\n(t-span 0 0.1s)\n(body ball (shape (sphere 1)))\n(assembly moving (instance b ball (at (move (* 10 (/ t 1s)) 0 0))))\n";
const LOOSE_PAIR: &str = "(import \"short-drive.ink\" as d)\n(import \"std\")\n(body wall (shape (move (box 2 4 4) 5 0 0)))\n\
    (assembly pair (instance c d.moving) (instance w wall))\n";

macro_rules! counter_zone {
    () => {
        "(import \"std\")\n(t-span 0 1s)\n(body block (shape (box 10 10 10)))\n(assembly pair (instance a block) (instance b block (at (move 7 0 0))))\n"
    };
}
macro_rules! counter_root {
    () => {
        "(assembly root (instance c pair (at (move (* 100 (/ t 1s)) 0 0))) (contact c/a c/b (move (box 40 40 40) (* -100 (/ t 1s)) 0 0)))\n"
    };
}
const COUNTER_ZONE: &str = counter_zone!();
const COUNTER_ROOT: &str = counter_root!();
const COUNTER: &[(&str, &str)] = &[("counter-zone.ink", concat!(counter_zone!(), counter_root!()))];
const COUNTER_IN_PARENT: &[(&str, &str)] = &[(
    "counter-turned.ink",
    concat!(
        counter_zone!(),
        "(assembly mover (instance c pair (at (move (* 100 (/ t 1s)) 0 0))) (contact c/a c/b (move (box 40 40 40) (* -100 (/ t 1s)) 0 0)))\n",
        "(assembly root (instance outer mover (at (rot-z 90) (rot-x 90) (move 100 200 300))))\n"
    ),
)];

pub struct Repro {
    pub name: &'static str,
    pub files: &'static [(&'static str, &'static str)],
    pub target: Option<&'static str>,
    pub fails: u64,
    pub guaranteed: bool,
}

const fn repro(name: &'static str, files: &'static [(&'static str, &'static str)], target: Option<&'static str>, fails: u64, guaranteed: bool) -> Repro {
    Repro { name, files, target, fails, guaranteed }
}

const HUNT: &[(&str, &str)] = &[("spanned-part.ink", SPANNED_PART), ("spanned-path.ink", "(import \"spanned-part.ink\" as m)\n(assembly root (instance carried m.moving))\n")];
const NESTED: &[(&str, &str)] = &[
    ("spanned-part.ink", SPANNED_PART),
    (
        "spanned-nested.ink",
        "(import \"std\")\n(import \"spanned-part.ink\" as m)\n(assembly holder (instance inner m.moving))\n(assembly root (instance outer holder (at (rot-z 37) (move 100 200 0))))\n",
    ),
];
const BOTH: &[(&str, &str)] = &[("spanned-part.ink", SPANNED_PART), ("both.ink", SPANNED_PATH)];
const WALL: &[(&str, &str)] = &[
    ("spanned-part.ink", SPANNED_PART),
    (
        "wall.ink",
        "(import \"std\")\n(import \"spanned-part.ink\" as m)\n(body wall (shape (move (box 1 1 1) 6 2 0)))\n(assembly root (instance carried m.moving) (instance w wall))\n",
    ),
];
const CONTACT: &[(&str, &str)] = &[
    ("static-pair.ink", STATIC_PAIR),
    ("contact-parent.ink", CONTACT_PARENT),
    ("contact-run.ink", "(import \"contact-parent.ink\" as m)\n(assembly root (instance c m.parent (at (rot-x 15) (move 0 0 50))))\n"),
];
const FALLBACK: &[(&str, &str)] = &[
    ("short-drive.ink", SHORT_DRIVE),
    ("loose-pair.ink", LOOSE_PAIR),
    ("fallback-span.ink", "(import \"loose-pair.ink\" as l)\n(t-span 0.9s 1s)\n(assembly root (instance c l.pair))\n"),
];
const BY_DEF: &[(&str, &str)] = &[
    ("drive.ink", DRIVE),
    (
        "by-def.ink",
        concat!("(import \"drive.ink\" as m)\n(import \"std\")\n(body wall (shape (move (box 2 4 4) 5 0 0)))\n", "(assembly root (instance b m.ball m.where) (instance w wall))\n"),
    ),
];
const BY_FRAME: &[(&str, &str)] = &[
    ("drive.ink", DRIVE),
    (
        "by-frame.ink",
        concat!(
            "(import \"drive.ink\" as m)\n(import \"std\")\n(body wall (shape (move (box 2 4 4) 5 0 0)))\n",
            "(assembly root (instance b m.ball (frame-of m.driver/b)) (instance w wall))\n"
        ),
    ),
];
const BY_BODY: &[(&str, &str)] = &[
    ("drive.ink", DRIVE),
    (
        "by-body.ink",
        concat!(
            "(import \"drive.ink\" as m)\n(import \"std\")\n(body wall (shape (move (box 2 4 4) 5 0 0)))\n",
            "(body copy (shape (shape-of m.driver/b)))\n(assembly root (instance b copy) (instance w wall))\n"
        ),
    ),
];
const BY_ASSEMBLY: &[(&str, &str)] = &[
    ("drive.ink", DRIVE),
    (
        "by-assembly.ink",
        concat!(
            "(import \"drive.ink\" as m)\n(import \"std\")\n(body wall (shape (move (box 2 4 4) 5 0 0)))\n",
            "(body copy (shape (shape-of m.driver)))\n(assembly root (instance b copy) (instance w wall))\n"
        ),
    ),
];
const FOLLOWER: &[(&str, &str)] = &[
    ("drive.ink", DRIVE),
    (
        "follower.ink",
        concat!(
            "(import \"drive.ink\" as m)\n(import \"std\")\n(body wall (shape (move (box 2 4 4) 5 0 0)))\n",
            "(assembly root (instance carried m.driver) (instance follower m.ball (frame-of carried/b)) (instance w wall)\n  (contact carried/b follower (box 10 10 10)))\n"
        ),
    ),
];
const BY_ARG: &[(&str, &str)] = &[
    ("drive-arg.ink", DRIVE_ARG),
    (
        "by-arg.ink",
        "(import \"drive-arg.ink\" as m)\n(import \"std\")\n(body wall (shape (move (box 2 4 4) 5 0 0)))\n(assembly root (instance c (m.driver (* 10 (/ t 1s)))) (instance w wall))\n",
    ),
];

pub const REPROS: &[Repro] = &[
    repro("placed import", HUNT, None, 1, true),
    repro("placed import by path", HUNT, Some("root/carried"), 1, true),
    repro("placed import by name", HUNT, Some("m.moving"), 1, true),
    repro("nested", NESTED, None, 1, true),
    repro("nested by path", NESTED, Some("root/outer/inner"), 1, true),
    repro("placed twice", BOTH, None, 2, true),
    repro("placed in a parent by path", BOTH, Some("root/outer/inner"), 1, true),
    repro("a wall apart at t = 0", WALL, None, 2, true),
    repro("a moving contact zone", CONTACT, None, 1, true),
    repro("a moving contact zone by name", CONTACT, Some("m.parent"), 1, true),
    repro("a moving contact zone by path", CONTACT, Some("root/c"), 1, true),
    repro("a moving contact zone below its parent", CONTACT, Some("root/c/carried"), 1, true),
    repro("a mover's span, in a file of another", FALLBACK, None, 1, true),
    repro("a moving def", BY_DEF, None, 1, true),
    repro("a moving frame", BY_FRAME, None, 1, true),
    repro("a moving body copied", BY_BODY, None, 1, true),
    repro("a moving assembly copied", BY_ASSEMBLY, None, 1, true),
    repro("a follower", FOLLOWER, None, 2, true),
    repro("a template's argument", BY_ARG, None, 1, true),
    repro("a zone still in the world, its pair riding a carriage", COUNTER, None, 1, true),
    repro("the same, by path", COUNTER, Some("root/c"), 1, true),
    repro("the same, in a turned parent", COUNTER_IN_PARENT, None, 1, true),
    repro("the same, the parent by path", COUNTER_IN_PARENT, Some("root/outer"), 1, true),
    repro("the same, the carriage by path", COUNTER_IN_PARENT, Some("root/outer/c"), 1, true),
];

impl Repro {
    pub fn write(&self, s: &Scratch) -> String {
        let mut run = String::new();
        for (n, t) in self.files {
            run = s.model(n, t);
        }
        run
    }
    pub fn args(&self, file: &str) -> Vec<String> {
        let mut a = vec!["interfere".to_string(), file.to_string()];
        if let Some(t) = self.target {
            a.extend(["--target".to_string(), t.to_string()]);
        }
        a
    }
    pub fn check(&self, d: &Value) -> Result<(), String> {
        let failing: Vec<&Value> = d["pairs"].as_array().into_iter().flatten().filter(|p| p["status"] == "fails").collect();
        let ok = d["overlapping_pairs"] == self.fails
            && failing.len() as u64 == self.fails
            && failing.iter().all(|p| num(&p["t"]) > 0.0 && nums(&p["motion"]["span"]) == [0.0, 1.0] && (p["accuracy"] == 0.001) == self.guaranteed);
        if ok { Ok(()) } else { Err(format!("{}: {}", self.name, pretty(d))) }
    }
}

#[test]
fn interfere_asks_a_pair_reading_t_over_every_span_the_model_states() {
    for (k, r) in REPROS.iter().enumerate() {
        let s = Scratch::new(&format!("motion-repro-{k}"));
        let d = s.ink(r.args(&r.write(&s))).ok();
        r.check(&d).unwrap_or_else(|e| panic!("{e}"));
    }
    let s = Scratch::new("motion-repro-asked");
    let wall = REPROS[7].write(&s);
    let d = s.ink(["interfere", &wall, "--t", "0"]).ok();
    assert!(d["overlapping_pairs"] == 0 && d["pairs_apart_by_bounding_boxes"] == 2, "{}", pretty(&d));
    let fallback = REPROS[12].write(&s);
    let d = s.ink(["interfere", &fallback, "--t-span", "0:0.1"]).ok();
    assert!(d["overlapping_pairs"] == 0, "{}", pretty(&d));
    s.model("far.ink", "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere 1)))\n(assembly far (instance b ball (at (move (* 2e9mm/s t) 0 0))))\n");
    let far = s
        .model("far-root.ink", "(import \"far.ink\" as m)\n(import \"std\")\n(body wall (shape (move (box 2 4 4) 5 0 0)))\n(assembly root (instance c m.far) (instance w wall))\n");
    let e = s.ink(["interfere", &far]).err();
    assert!(e["error"]["message"].as_str().unwrap_or("").contains("outside ink's range"), "{}", pretty(&e));
    for (k, target) in [(19, None), (20, Some("root/c")), (23, Some("root/outer/c"))] {
        let file = REPROS[k].write(&s);
        let mut args = vec!["interfere", file.as_str(), "--t-span", "0:1"];
        args.extend(target.map(|t| ["--target", t]).into_iter().flatten());
        REPROS[k].check(&s.ink(&args).ok()).unwrap_or_else(|e| panic!("--t-span 0:1: {e}"));
    }
    let claim =
        s.model("counter-claim.ink", &format!("{COUNTER_ZONE}{COUNTER_ROOT}(require uncovered (empty (max (shape-of root/c/a) (shape-of root/c/b) (neg (box 40 40 40)))))\n"));
    let c = row(s.ink(["require", &claim]));
    assert!(verdict(&c) == "fails" && num(&c["t"]) > 0.0, "{}", pretty(&c));
    REPROS[19].check(&s.ink(["interfere", &claim]).ok()).unwrap_or_else(|e| panic!("beside its claim: {e}"));
    let d = s.ink(["interfere", &s.model("ancestor-contact.ink", crate::assemblies::ANCESTOR_CONTACT)]).ok();
    assert!(d["overlapping_pairs"] == 0 && rows(&d).iter().all(|p| !has(p, "motion")), "{}", pretty(&d));
    s.model("loose-part.ink", &SPANNED_PART.replace("(t-span 0 1s)\n", ""));
    let d = s.ink(["interfere", &s.model("loose-path.ink", "(import \"loose-part.ink\" as m)\n(assembly root (instance carried m.moving))\n")]).ok();
    assert!(
        d["overlapping_pairs"] == 0
            && rows(&d).len() == 1
            && note(&rows(&d)[0]).is_empty()
            && rows(&d)[0]["one_moment"] == 0.0
            && note(&d).starts_with("answered at one moment only")
            && note(&d).contains("pair root/carried/")
            && note(&d).contains("at t = 0"),
        "{}",
        pretty(&d)
    );
    assert!(rows(&s.ink(["interfere", &REPROS[0].write(&s)]).ok()).len() == 1 && note(&s.ink(["interfere", &REPROS[0].write(&s)]).ok()).is_empty());
}
