//! `(wiring ...)`: what is wired to what, how each wire lies, and what is refused.
use super::*;

const PARTS: &str = r#"(import "std")
    (body deck (shape (box-bounds -80 80 -50 50 -3 0)))
    (body box2 (shape (box-bounds -8 8 -10 10 0 20)) (attr material "brass") (frame screw (at (rot-x 90) (move 0 -10 4)))
      (port p (at (rot-x 90) (move 0 -10 10)) (pins + -) (pitch 6) (lead 3) (seats 2))
      (port q (at (rot-x 90) (move 0 -10 16)) (pins a b) (pitch 6) (lead 3)))
    (body mount (shape tie-mount-shape) (hold clip (at) (grip 9.2) (face 4.6) (wide 9.2) (tie 1.2)))
    (body comb (shape (subtract (box-bounds -20 20 0 8 -4 4) (move (box 4 8 9) -10 7 0) (move (box 4 8 9) 10 7 0)))
      (hold left (at (move -10 3 0)) (grip 8) (face 0.5) (wide 4)) (hold right (at (move 10 3 0)) (grip 8) (face 0.5) (wide 4)))
    (body four (shape (box-bounds -12 12 -10 10 0 20)) (attr material "brass") (port p (at (rot-x 90) (move 0 -10 10)) (pins + - u v) (pitch 6) (lead 3)))
    (body taken (shape (box-bounds -12 12 -10 10 0 20)) (attr material "brass") (port p (at (rot-x 90) (move -9 -10 10)) (pins +) (lead 3) (seats 2)) (port q (at (rot-x 90) (move -3 -10 16)) (pins a) (lead 3) (seats 2)))
    (body steps (shape (box-bounds -12 12 1 8 0 32)) (attr material "brass") (port t (at (rot-x 90) (move 0 0 10)) (pins (pin 11 (at (rot-x 90) (move -5 0 10))) (pin 14 (at (rot-x 90) (move 5 -18 27.5)))) (lead 3)))
    (body post (shape (box-bounds -4 4 -14 14 0 40)))
    (body plug (shape (box-bounds -5 5 0 4 -3 3)) (attr material "brass") (frame mate (at (rot-x 90))) (port wires (at (rot-x -90) (move 0 4 0)) (pins + -) (pitch 6) (lead 2)))
    (body crimp (shape (subtract (box-bounds -0.9 0.9 -0.9 0.9 -2.5 0.5) (extrude-z (circle-2d 0.3) 0 1))) (attr material "brass") (port wire (at)))
    (body socket (shape (box-bounds -8 8 -4 0 0 12)) (attr material "brass") (port s (at (rot-x -90) (move 0 0 6)) (pins + -) (pitch 6) (mates plug (crimp crimp (ways 2)))))
    (body plug1 (shape (box-bounds -5 5 0 4 -3 3)) (attr material "brass") (frame mate (at (rot-x 90))) (port wires (at (rot-x -90) (move 0 4 0)) (pins + -) (pitch 6) (lead 2) (seats 2)))
    (body socket1 (shape (box-bounds -8 8 -4 0 0 12)) (attr material "brass") (port s (at (rot-x -90) (move 0 0 6)) (pins + -) (pitch 6) (mates plug1 (crimp crimp (ways 1)))))
    (body motor (shape (box-bounds -8 8 -8 8 0 20)) (port coil (at (rot-x 90) (move 0 -8 10)) (pins + -) (pitch 6) (lead 2) (leads (pvc-wire 24 "red") 120mm)))"#;

fn load(clauses: &str) -> R<Doc> {
    lies(&format!("{PARTS} (assembly root (instance deck deck) {clauses})"))
}

fn wired(clauses: &str) -> (Doc, Arc<crate::wiring::Wiring>) {
    let d = load(clauses).unwrap_or_else(|e| panic!("{clauses}: {} {:?}", e.message, e.hint));
    let w = d.assembly("root").unwrap().wirings[0].clone();
    (d, w)
}

#[test]
fn only_a_switchable_pull_up_can_be_set() {
    let circuit = |signal: &str| {
        lies(&format!(
            "(import \"std\") (body board (shape (box 1 1 1)) (port io (at) (pins a b) (pitch 2)) (signal io/a {signal}))
            (assembly root (instance cpu board) (wiring harness (set cpu/io/a pulled-up)))"
        ))
    };
    let d = circuit("both 3.3V (can-pull-up)").unwrap_or_else(|e| panic!("{}", e.message));
    let pin = &d.assembly("root").unwrap().wirings[0].pull_ups[0];
    assert_eq!((pin.part.as_str(), pin.at.as_str()), ("cpu", "io/a"));
    for signal in ["in 3.3V", "in 3.3V (no-pull)", "out 3.3V", "in 3.3V (pulled-down)"] {
        assert!(refused(circuit(signal)).unwrap().contains("can-pull-up"));
    }
}

/// A model whose wires all lie: one that is refused is an error here, whatever the test is about.
pub(super) fn lies(src: &str) -> R<Doc> {
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[])?;
    let said: Vec<&str> = d.asserts.iter().filter(|a| a.name.contains("/laid/")).map(|a| a.text.as_str()).collect();
    if said.is_empty() { Ok(d) } else { Err(InkError::msg(said.join(" | "))) }
}

/// Why it does not load, or why its wires do not lie.
fn refused(d: R<Doc>) -> Option<String> {
    d.err().map(|e| format!("{} | {}", e.message, e.hint.unwrap_or_default()))
}

fn no(clauses: &str) -> String {
    refused(load(clauses)).unwrap_or_else(|| panic!("{clauses} is wired"))
}

/// How far what is on the wire's middle line keeps from `at`: under 0, the wire is there.
fn wire_at(d: &mut Doc, wire: &str, at: [f64; 3]) -> f64 {
    deepest(d, wire, std::iter::once(at)).1
}

/// Which of these points is deepest in a wire, and how far it is from its skin.
fn deepest(d: &mut Doc, wire: &str, at: impl Iterator<Item = [f64; 3]>) -> ([f64; 3], f64) {
    let shape = d.items(wire).unwrap()[0].shape;
    let (tape, ctx) = (Tape::new(&d.g, shape), d.load_ctx());
    at.map(|p| (p, eval_point(&tape, &ctx, p))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap()
}

const TWO: &str = "(instance a box2 (at (move -50 30 0))) (instance b box2 (at (move 50 30 0)))";

#[test]
fn wires_go_from_pin_to_pin_through_what_holds_them() {
    // Written above the parts it wires: it is laid once they are placed.
    let (mut d, w) = wired(
        "(wiring loom (way across t0 t1) (wire plus a/p/+ b/p/+ (pvc-wire 20 \"red\") across) (wire minus a/p/- b/p/- (pvc-wire 20) across (length 180)))
         (instance a box2 (at (move -50 30 0))) (instance b box2 (at (move 50 30 0)))
         (for k (range 2) (instance t$k mount (axes (origin (- (* 50 k) 25) -15 0) (x 0 1 0) (z 1 0 0))))",
    );
    let ends = |k: usize| w.wires[k].cores[0].ends.clone().map(|e| e.unwrap().to_string());
    assert_eq!((ends(0), ends(1)), (["a/p/+".into(), "b/p/+".into()], ["a/p/-".into(), "b/p/-".into()]));
    assert!((w.wires[1].length - 180.).abs() < 1e-6, "{}", w.wires[1].length);
    assert_eq!(w.holds.iter().map(|h| (h.name.as_str(), h.wires.len())).collect::<Vec<_>>(), [("t0", 2), ("t1", 2)]);
    let made: Vec<String> = d.assembly("root/loom").unwrap().instances.iter().map(|i| i.name.clone()).collect();
    assert_eq!(made, ["plus", "minus", "tie-1", "tie-2"]);
    // Its first end is on the pin.
    assert!(wire_at(&mut d, "root/loom/plus", [-53., 19.9, 10.]) < 0.);
    let claims: Vec<&str> = d.asserts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(claims, ["wiring:root/loom/clear", "wiring:root/loom/bend", "wiring:root/loom/ends", "wiring:root/seats"]);
}

/// A wire hangs as its assembly stands in the machine, and in the machine alone: an assembly has one shape.
#[test]
fn wires_hang_down_in_the_machine() {
    let machine = |places: &str| {
        let half = "(assembly half (instance a box2 (at (rot-z 90) (move -50 0 0))) (instance b box2 (at (rot-z -90) (move 50 0 0))) (wiring loom (wire w a/p/+ b/p/- (fep-wire 24) (length 110))))";
        lies(&format!("{PARTS} {half} (assembly mid (instance half half (at (rot-x 30)))) (assembly root {places})"))
    };
    // (Its ends are on the axis it is turned about.)
    for turn in [0, 90, 180, -60] {
        let mut d = machine(&format!("(instance m half (at (move 0 3 -10) (rot-x {turn})))")).unwrap_or_else(|e| panic!("{}", e.message));
        let item = d.items("root/m/loom/w").unwrap().remove(0);
        let wire = d.placed_field(&item);
        let (tape, ctx) = (Tape::new(&d.g, wire), d.load_ctx());
        let low = |way: f64| (5..40).any(|mm| eval_point(&tape, &ctx, [0., 0., way * f64::from(mm)]) < 0.);
        assert!(low(-1.) && !low(1.), "turned {turn}");
    }
    // Turned about the way it hangs it is the same shape. Else it would be two.
    machine("(instance m half) (instance n half (at (rot-z 90) (move 0 200 0)))").unwrap();
    let e = machine("(instance m half) (instance n mid (at (move 0 200 0)))").err().unwrap();
    assert!(e.message.contains("stands two ways up: as root/m and as root/n/half"), "{}", e.message);
}

/// Only the wires of the machine are laid: not those of a pattern that is placed with other arguments, nor of an assembly
/// that is placed nowhere, till one of them is asked for by name. None is ever shown without them.
#[test]
fn an_assembly_placed_nowhere_lays_its_wires_once_it_is_asked_for() {
    let half = "(assembly (half (far 50)) (instance a box2 (at (rot-z 90) (move (neg far) 0 0))) (instance b box2 (at (rot-z -90) (move far 0 0))) (wiring loom (wire w a/p/+ b/p/- (fep-wire 24) (spare 9))))";
    let load = |more: &str| lies(&format!("{PARTS} {half} {more}")).unwrap_or_else(|e| panic!("{more}: {}", e.message));
    let unlaid = |d: &Doc| d.assemblies.iter().filter(|a| a.unlaid).map(|a| a.name.clone()).collect::<Vec<_>>();
    let wires = |d: &mut Doc, target: &str| d.items(target).map(|all| all.iter().filter(|i| i.label.ends_with("/w")).count());

    let mut d = load("(assembly (mid (far 45)) (instance h (half far))) (assembly root (instance m (half 40)))");
    assert_eq!((unlaid(&d), wires(&mut d, "root")), (vec!["half".to_string(), "mid/h".into()], Ok(1)));
    for target in ["half", "mid", "mid/h", "half/loom/w"] {
        let e = d.items(target).err().unwrap_or_else(|| panic!("{target} is shown without its wires"));
        assert!(e.contains("not laid: this design places it nowhere") || e.contains("no instance 'loom'"), "{target}: {e}");
    }
    let claims = |d: &Doc| d.asserts.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
    assert_eq!(claims(&d), ["wiring:root/m/loom/bend", "wiring:root/m/loom/ends", "wiring:root/seats"]);
    let d = d.laid_for(Some("root/m")).unwrap();
    assert_eq!(unlaid(&d).len(), 2, "what is placed has its wires already");
    let d = d.laid_for(Some("*m*")).unwrap();
    assert_eq!(unlaid(&d).len(), 2, "what is placed is meant first");
    for target in ["half", "mid", "mid/h", "half/loom/w", "hal*"] {
        let mut d = load("(assembly (mid (far 45)) (instance h (half far))) (assembly root (instance m (half 40)))").laid_for(Some(target)).unwrap();
        assert_eq!((unlaid(&d), wires(&mut d, target)), (vec![], Ok(1)), "{target}");
    }

    // One the file has beside its machine is asked of too, with all that is in it.
    let mut d = load("(assembly beside (instance h (half 45))) (assembly root (instance m (half 40)))");
    assert_eq!((unlaid(&d), wires(&mut d, "beside")), (vec!["half".to_string()], Ok(1)));
    assert!(claims(&d).contains(&"wiring:beside/h/loom/bend".to_string()), "{:?}", claims(&d));

    // Placed as it is written, it is the machine's too; and by itself it is what the file is of.
    let mut d = load("(assembly root (instance m (half 40)) (instance n half (at (move 0 200 0))))");
    assert_eq!((unlaid(&d), wires(&mut d, "root")), (vec![], Ok(2)));
    let mut d = load("");
    assert_eq!((unlaid(&d), wires(&mut d, "half")), (vec![], Ok(1)));

    // What reads a wire of one that is placed nowhere is as good a reason to lay it.
    let d = load("(assembly root (instance m (half 40)) (instance post box2 (at (move 0 90 0)))) (def there (get (frame-of half/loom/w) \"origin\"))");
    assert_eq!(unlaid(&d), Vec::<String>::new());
}

/// What is read to be drawn at once, its wires settled before as the assembly alone has them, is the model or no picture.
#[test]
fn a_guess_with_every_wire_settled_hangs_them_as_the_model_does() {
    let dir = Scratch::new("guess-hung");
    let half = "(assembly half (instance a box2 (at (rot-z 90) (move -50 0 0))) (instance b box2 (at (rot-z -90) (move 50 0 0))) (wiring loom (wire w a/p/+ b/p/- (fep-wire 24) (length 111))))";
    let file = dir.join("main.ink");
    let placed = |places: &str| std::fs::write(&file, format!("{PARTS} {half} (assembly root {places})")).unwrap();
    let guess = || Doc::load_guess(&CORE, &file, &[], &[], None, None, None, false);
    let low = |d: &mut Doc, way: f64| {
        let item = d.items("root/m/loom/w").unwrap().remove(0);
        let wire = d.placed_field(&item);
        let (tape, ctx) = (Tape::new(&d.g, wire), d.load_ctx());
        (5..40).any(|mm| eval_point(&tape, &ctx, [0., 0., way * f64::from(mm)]) < 0.)
    };
    for turn in [0, 180] {
        placed(&format!("(instance m half (at (move 0 3 -10) (rot-x {turn})))"));
        let mut d = guess().unwrap();
        assert!(d.guessed() > 0 || low(&mut d, -1.) && !low(&mut d, 1.), "turned {turn}, a guess before the model");
        Doc::load_drawing(&CORE, &file, &[]).unwrap();
        let mut d = guess().unwrap();
        assert_eq!((d.guessed(), low(&mut d, -1.), low(&mut d, 1.)), (0, true, false), "turned {turn}, a guess after it");
    }
    placed("(instance m half) (instance n half (at (rot-x 180) (move 0 200 0)))");
    assert!(guess().is_none(), "it stands two ways up");
}

#[test]
fn a_preview_finds_the_models_rest_beside_a_slider() {
    let dir = Scratch::new("post-slider");
    let file = dir.join("main.ink");
    let src = UNIT.replace("(assembly unit", "(param u 8 (limits 0 10)) (assembly root (instance p post (at (rot-z (* 3 (- u 7)))))");
    std::fs::write(&file, &src).unwrap();
    lies(&src).unwrap();
    let preview = Doc::load_guess(&CORE, &file, &[], &[], None, None, None, false).unwrap();
    assert_eq!(preview.guessed(), 0);
}

#[test]
fn changing_only_an_obstacles_allowance_invalidates_the_timeline() {
    let dir = Scratch::new("wire-allowance");
    let file = dir.join("moving.ink");
    let text = r#"(import "std") (t-span 0s 1s)
        (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move (+ 100 (* 40 (/ t 1s))) 0 0)))
          (wiring w (wire lead a/p b/p (fep-wire 24) (length 170))))"#;
    std::fs::write(&file, text).unwrap();
    let mut d = Doc::load_live_drawing(&CORE, &file, &[], &[], None, None).unwrap();
    let part = d.placed_wires[0].parts[0];
    d.placed_wires[0].parts[0] = d.allowed(part, 1e-6, "polygon allowance");
    let ctx = d.load_ctx();
    let key = d.live_wires_at(Some(&ctx)).1.unwrap();
    d.allowances.last_mut().unwrap().1 *= 2.;
    assert_ne!(d.live_wires_at(Some(&ctx)).1, Some(key));
}

/// Loaded again it is not asked again which way they hang, and what is round them: a slider someone takes hold of waits for
/// that load. They lie as they did.
#[test]
fn a_model_loaded_again_knows_which_way_its_wires_hang() {
    let dir = Scratch::new("hung-again");
    let half = "(assembly half (instance a box2 (at (rot-z 90) (move -50 0 0))) (instance b box2 (at (rot-z -90) (move 50 0 0))) (wiring loom (wire w a/p/+ b/p/- (fep-wire 24) (length 112))))";
    let other = UNIT.split_once("(assembly unit").unwrap().1.replace("(fep-wire 24)", "(pvc-wire 16)");
    let models = [
        format!("{PARTS} {half} (assembly root (instance m half (at (rot-x 180))))"),
        format!("{UNIT} (assembly root (instance u unit) (instance p post))"),
        format!("{UNIT} (t-span 0 1s) (assembly root (instance u unit (at (rot-x (* 40deg/s t)))) (instance p post (at (rot-x (* 40deg/s t)))))"),
        format!("{UNIT} (assembly other{other} (assembly root (instance u unit) (instance v other (at (rot-z 90))))"),
        // Laid before the other's wire was, and clear of it: it stays.
        format!("{UNIT} (assembly other{other} (assembly root (instance u unit) (instance v other (at (move 0 25 0))))"),
    ];
    for (i, model) in models.iter().enumerate() {
        let file = dir.join(format!("main{i}.ink"));
        std::fs::write(&file, model).unwrap();
        let mine = |k: &Arc<crate::warm::Kept>| k.path() == file.as_path();
        let long = || {
            let d = Doc::load_drawing(&CORE, &file, &[]).unwrap_or_else(|e| panic!("{model}: {e:?}"));
            d.assemblies.iter().flat_map(|a| &a.wirings).flat_map(|w| &w.wires).map(|w| (w.length, w.tightest)).collect::<Vec<_>>()
        };
        let first = long();
        let last = crate::warm::kept().iter().rev().find(|k| mine(k)).cloned().unwrap();
        assert!(last.laid());
        crate::warm::kept().retain(|k| !mine(k) || Arc::ptr_eq(k, &last));
        assert_eq!(long(), first, "{model}");
        assert_eq!(crate::warm::kept().iter().filter(|k| mine(k)).count(), 1, "another load was made to find it: {model}");
    }
}

/// What is read to be drawn at once refuses the wires the model does, in its words, or says that it guessed.
#[test]
fn a_guess_with_a_refused_wire_ends_as_the_model_does_or_is_a_guess() {
    let dir = Scratch::new("guess-refused");
    let file = dir.join("main.ink");
    let held = "(instance t mount (axes (origin 25 -15 0) (x 0 1 0) (z 1 0 0))) (instance u mount (axes (origin -25 -15 0) (x 0 1 0) (z 1 0 0)))";
    let loose =
        |also: &str, more: &str| format!("{PARTS} (assembly root {TWO} {also} (wiring w (wire x a/p/+ b/p/+ (fep-wire 24) {more}) (wire y a/p/- b/p/- (fep-wire 24) (spare 5))))");
    let moving = r#"(import "std") (param u 140 (limits 80 150)) (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move u 0 0))) (wiring w (wire x a/p b/p (fep-wire 24) (length 130))))"#;
    for (what, src, still) in [
        ("too short", loose("", "(length 60)"), true),
        ("a hold with no room", loose(&format!("{held} (instance on post (at (move 25 -15 1)))"), "u t"), true),
        ("too short where it loads", moving.to_string(), false),
    ] {
        std::fs::write(&file, src).unwrap();
        let said = |d: &Doc| d.asserts.iter().filter(|a| a.name.contains("/laid/")).map(|a| (a.name.clone(), a.text.clone())).collect::<Vec<_>>();
        let guess = || Doc::load_guess(&CORE, &file, &[], &[], None, None, None, false).unwrap();
        let before = guess();
        let model = said(&Doc::load_drawing(&CORE, &file, &[]).unwrap());
        assert!(model.len() == 1 && model[0].0.ends_with("/laid/x"), "{what}: {model:?}");
        for (when, d) in [("before", before), ("after", guess())] {
            assert!(d.guessed() > 0 || said(&d) == model, "{what}, {when} the model: {:?}, not {model:?}", said(&d));
            assert!(d.guessed() == 0 || when == "before" || !still, "{what}: it was settled");
        }
    }
}

/// A picture made before the wires are laid has those that are kept, a refused one as it is, and says how many it leaves out:
/// after an edit, only what the edit changed. One that looks for none has none.
#[test]
fn a_guess_leaves_out_the_wires_nobody_has_laid() {
    let dir = Scratch::new("guess-unlaid");
    let file = dir.join("main.ink");
    let new = super::loose::new_mm();
    let model = |far: f64| {
        let ends = |n: &str, y: i32, x: f64| format!("(instance a{n} box2 (at (rot-z 90) (move 0 {y} 0))) (instance b{n} box2 (at (rot-z -90) (move {x} {y} 0)))");
        let wire = |n: &str, long: String| format!("(wire {n} a{n}/p/+ b{n}/p/- (fep-wire 24) {long})");
        let wires = [("x", "spare", 7.), ("y", "spare", 7.), ("z", "length", 60.)].map(|(n, how, mm)| wire(n, format!("({how} {})", mm + new))).concat();
        let text = format!("{PARTS} (assembly root {} {} {} (wiring w {wires}))", ends("x", 0, far), ends("y", 300, 91.), ends("z", 600, 100.));
        std::fs::write(&file, text).unwrap();
    };
    let picture = |unwired: bool| {
        let mut d = Doc::load_guess(&CORE, &file, &[], &[], None, None, None, unwired).unwrap();
        let mut items = d.items("root").unwrap();
        let refused = d.show_guesses(&mut items);
        let left_out = d.drop_unlaid(&mut items, &refused);
        let wires: Vec<_> = items.iter().filter_map(|i| i.label.strip_prefix("root/w/").map(str::to_string)).collect();
        assert_eq!(items.len(), wires.len() + 6, "and every part");
        (left_out, wires.join(" "), refused.len())
    };
    let lay = || drop(Doc::load_drawing(&CORE, &file, &[]).unwrap());
    model(92.);
    assert_eq!(picture(true), (3, String::new(), 0));
    assert_eq!(picture(false), (3, String::new(), 0));
    lay();
    assert_eq!(picture(true), (3, String::new(), 0));
    assert_eq!(picture(false), (0, "x y z".into(), 1));
    model(93.);
    assert_eq!(picture(false), (1, "y z".into(), 1));
    lay();
    assert_eq!(picture(false), (0, "x y z".into(), 1));
}

/// Between two ends that face each other a stiff wire too short to bow lies straight, and a longer one hangs neatly.
#[test]
fn a_short_stiff_wire_lies_straight() {
    let length = |apart: f64, spare: &str| {
        let x = 0.5 * apart + 10.;
        let ends = format!("(instance a box2 (at (rot-z 90) (move {} 0 0))) (instance b box2 (at (rot-z -90) (move {x} 0 0)))", -x);
        wired(&format!("{ends} (wiring w (wire x a/p/+ b/p/- (vec 2.8 26.8 60 900 2500 \"stiff\") {spare}))")).1.wires[0].length - apart
    };
    let [stub, short, long, drawn] = [length(16., ""), length(50., ""), length(140., ""), length(140., "(spare 0)")];
    assert!(stub.abs() < 1e-6 && short.abs() < 1e-6 && (3. ..6.).contains(&long) && (0. ..0.3).contains(&drawn), "{stub} {short} {long} {drawn}");
    // Whatever another wire far from it needs, that a little spare helps.
    for (x, spare) in [(80., "(spare 0)"), (18., "(spare 0)"), (18., "")] {
        let stiff = "(vec 2.8 26.8 60 900 2500 \"stiff\")";
        let far = "(instance c box2 (at (rot-z 90) (move -80 130 0))) (instance d box2 (at (rot-z -90) (move 80 134 0)))";
        let ends = format!("(instance a box2 (at (rot-z 90) (move {} 0 0))) (instance b box2 (at (rot-z -90) (move {x} 0 0)))", -x);
        let (_, w) = wired(&format!("{far} {ends} (wiring w (clearance 0.2) (wire x a/p/+ b/p/- {stiff} {spare}) (wire y c/p/+ d/p/- {stiff} (spare 0)))"));
        assert!((w.wires.iter().find(|w| w.name == "x").unwrap().length - (2. * x - 20.)).abs() < 1e-6, "{x} {spare}");
    }
}

/// A flat cable folds from port to port with its first core on its own pin at both ends, and round wires keep clear of it.
#[test]
fn a_flat_cable_folds_from_port_to_port() {
    let laid = |port: [&str; 2], pins: &str, b: &str, wire: &str| {
        let [row, lead] = port;
        let idc = |name: &str, pins: &str| {
            format!("(body {name} (shape (box-bounds -8 8 -4 4 0 11)) (attr material \"brass\") (port w (at (rot-x 90) (move 0 -4 9)) (pins {pins}) (seats 2) {row} {lead}))")
        };
        let unit = "(body stub (shape (box-bounds -2 2 -2 2 -4 0)) (attr material \"brass\") (port p (at) (pins pin) (lead 4)))
            (assembly unit (instance a stub (at (rot-x -90) (move 0 -20 0))) (instance b stub (at (rot-x 90) (move 0 20 0))) (wiring loom (wire one a/p b/p (fep-wire 24))))";
        let parts = format!("{PARTS} {unit} {} {}", idc("idc", "1 2 3 4 5 6"), idc("other", pins));
        let placed = format!(
            "(instance deck deck) (instance a idc (at (move -50 40 0))) (instance b other (at {b})) (instance c box2 (at (move -20 30 0))) (instance d box2 (at (rot-z 180) (move 20 -40 0)))"
        );
        Doc::load_str_in(&CORE, &format!("{parts} (assembly root {placed} (wiring w (clearance 0.4) {wire}))"), "t", Path::new("."), &[])
    };
    let row = "(pitch 1.27)";
    let model = |pins: &str, b: &str, wire: &str| laid([row, "(lead 3)"], pins, b, wire);
    let (own, turned) = ("1 2 3 4 5 6", "6 5 4 3 2 1");
    let flat = "(wire x a/w b/w (ribbon 6 3) (folded 1.5))";
    // Two holds, a fold and a wire beside it: clear of all, and as long as is said.
    for (b, more) in [("(rot-z 90) (move 50 -30 0)", ""), ("(rot-z 90) (move 50 -30 0)", " (length 240)"), ("(rot-z 180) (move -50 -30 0)", "")] {
        let wire = format!("{}{more}) (wire y c/p/+ d/p/+ (fep-wire 24))", &flat[..flat.len() - 1]);
        let d = model(if b.contains("180") { turned } else { own }, b, &wire).unwrap_or_else(|e| panic!("{b} {more}: {} {:?}", e.message, e.hint));
        let x = d.assembly("root").unwrap().wirings[0].wires[0].clone();
        assert!(x.unheld.as_ref().is_some_and(|u| (u.mm - x.length).abs() < 1e-6), "{:?}", x.unheld);
        assert!(x.cores.len() == 6 && x.tightest >= 3. - 1e-9 && (more.is_empty() || (x.length - 240.).abs() < 1e-6), "{b}: {} {}", x.length, x.tightest);
        let ctx = d.ctx(&[], 0.).unwrap();
        let clear: Vec<Claim> = d.asserts.iter().filter(|a| a.name.ends_with("/clear")).map(|a| a.claim.clone()).collect();
        let mut view = view::ModelView::new(d, ctx);
        let said: Vec<_> = clear.into_iter().map(|c| claims::check(&mut view, c, None, Default::default()).unwrap().status).collect();
        assert_eq!(said, [claims::Status::Holds; 2], "{b} {more}");
    }
    // It lies among parts that have wires of their own, which hang as they do: far off, and down into its way.
    let alone = model(own, "(rot-z 90) (move 50 -30 0)", flat).unwrap().assembly("root").unwrap().wirings[0].wires[0].length;
    for (at, moved) in [("(move 500 0 0)", false), ("(rot-z 90) (move -50 24 16)", true)] {
        let unit = format!("{flat}) (instance u unit (at {at})) (wiring none");
        let d = model(own, "(rot-z 90) (move 50 -30 0)", &unit).unwrap_or_else(|e| panic!("{at}: {} {:?}", e.message, e.hint));
        let x = d.assembly("root").unwrap().wirings.iter().find(|w| w.name == "w").unwrap().wires[0].length;
        assert_eq!((x - alone).abs() > 1e-6, moved, "{at}: {x} {alone}");
        let ctx = d.ctx(&[], 0.).unwrap();
        let clear = d.asserts.iter().find(|a| a.name == "wiring:root/w/x/clear").unwrap().claim.clone();
        assert_eq!(claims::check(&mut view::ModelView::new(d, ctx), clear, None, Default::default()).unwrap().status, claims::Status::Holds, "{at}");
    }
    // To a port that leans too: how far the place where it is in that reaches is known.
    let leans = model(own, "(rot-x 30) (rot-z 90) (move 50 -30 25)", flat);
    assert!(leans.is_ok(), "{:?}", leans.err());
    // Nor is it anything to it how the two are turned together, or that a port has no straight of its own.
    for (port, all) in [([row, "(lead 3)"], "(rot-y 45)"), ([row, "(lead 3)"], "(rot-z 45)"), ([row, ""], "")] {
        let mut idc = format!(
            "(import \"std\") (body idc (shape (box-bounds -8 8 -4 4 0 11)) (attr material \"brass\") (port w (at (rot-x 90) (move 0 -4 9)) (pins {own}) {} {}))",
            port[0], port[1]
        );
        idc += &idc.replace("(import \"std\") (body idc", "(body other").replace(own, turned);
        let src = format!("{idc} (assembly root (instance a idc (at {all})) (instance b other (at (rot-z 180) (move 0 -60 0) {all})) (wiring w (clearance 0.4) {flat}))");
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{all}: {} {:?}", e.message, e.hint));
        assert!((d.assembly("root").unwrap().wirings[0].wires[0].length - 52.).abs() < 1e-6, "{all}");
    }
    // It is in its plug where that holds it straight, and nowhere else: not beside it, nor where it wraps back over it.
    let mut d = model(own, "(rot-z 90) (move 50 -30 0)", flat).unwrap();
    let mut items = d.items("root").unwrap();
    assert_eq!(clashes(d.clone(), items.clone()), Vec::<String>::new());
    // Its first wire is red, on the first pin of either plug, with a fold between.
    let Value::Vec(rgb) = items.iter().find(|i| i.label == "root/w/x").unwrap().attrs.iter().find(|(k, _)| k == "color").unwrap().1.clone() else { panic!("three numbers") };
    let [red, blue] = [0, 2].map(|k| if let Value::Field(f, _) = rgb[k] { Tape::new(&d.g, f) } else { panic!("a number") });
    let ctx = d.load_ctx();
    for at in [|x: f64| [x - 50., 33., 9.], |x: f64| [57., x - 30., 9.]] {
        let seen: Vec<bool> = (0..6).map(|k| at(1.27 * (f64::from(k) - 2.5))).map(|p| eval_point(&red, &ctx, p) > 3. * eval_point(&blue, &ctx, p)).collect();
        assert_eq!(seen, [true, false, false, false, false, false]);
    }
    let k = items.iter().position(|i| i.label == "root/a").unwrap();
    let cable = items.iter().find(|i| i.label == "root/w/x").unwrap().shape;
    // (All of the cable past 6 mm from its end, as the plug has it: a plug that is round it there too.)
    let (y, edge) = (d.g.var(Var::Y), d.g.constant(30.));
    let past = d.g.sub(y, edge);
    let round = d.g.max(cable, past);
    // (As that plug's own part sees it.)
    let (x, [dx, dy]) = (d.g.var(Var::X), [-50., 40.].map(|mm| d.g.constant(mm)));
    let (x, there) = (d.g.add(x, dx), d.g.add(y, dy));
    let away = d.g.subst(round, &[(Var::X, x), (Var::Y, there)]);
    items[k].shape = d.g.min(items[k].shape, away);
    items[k].instance.as_mut().unwrap().0 = "idc-round-it".into();
    let clash = clashes(d, items);
    assert!(clash.contains(&"root/a root/w/x".to_string()), "{clash:?}");
    // Face to face the first pin is across from the last: no fold in one plane puts that right.
    let b = "(rot-z 180) (move -50 -30 0)";
    for (pins, b, wire, says) in [
        (own, b, flat, "first pin would land on the last"),
        ("6 5 4 3 1 2", b, flat, "its core '1' is 1.27 mm from its pin at b/w"),
        (own, b, "(wire x a/w b/w (ribbon 6 3) (at (move 0 0 30)))", "goes from port to port by itself"),
        (own, b, "(wire x a/w b/w (ribbon 6 3) (strip to 20))", "goes whole from one port to one port"),
        (own, b, "(wire x a/w/1 b/w/1 (fep-wire 24) (folded 2))", "only a flat cable is folded"),
        (turned, b, "(wire x a/w b/w (ribbon 6 3)) (tied 20 x)", "a tie round it is not drawn yet"),
        (turned, b, &format!("{flat} (wire y a/w/1 b/w/1 (fep-wire 24))"), "wire 'y' is on its contact a/w/1 too"),
    ] {
        let e = model(pins, b, wire).err().unwrap_or_else(|| panic!("{wire} loads"));
        assert!(e.message.contains(says), "{wire}: {}", e.message);
    }
    // Two rows of contacts are no place for one row of cores: it is pressed into a plug, whose port has them so.
    let two = laid(["(pitch 2.54) (rows 2 2.54 column-major)", "(lead 3)"], turned, b, flat).err().expect("it is refused");
    assert!(two.message.contains("from its pin") && two.hint.is_some_and(|h| h.contains("PLUG")), "{}", two.message);
}

/// The post stands where the wire lay without it: what goes round it is no wire that missed it anyway.
#[test]
fn a_part_put_in_the_way_is_gone_round() {
    let wire = "(wiring loom (wire one a/p/+ b/p/+ (fep-wire 24)))";
    let (mut d, before) = wired(&format!("{TWO} {wire}"));
    let in_post = (-24..=4).flat_map(|y| (0..=40).map(move |z| [0., f64::from(y), 0.5 * f64::from(z)]));
    assert!(in_post.clone().any(|p| wire_at(&mut d, "root/loom/one", p) < 0.), "with nothing there it goes where the post is put");
    let (mut d, after) = wired(&format!("{TWO} {wire} (instance post post (at (move 0 -10 0)))"));
    assert!((before.wires[0].length - after.wires[0].length).abs() > 1., "{} {}", before.wires[0].length, after.wires[0].length);
    let post = d.items("root/post").unwrap()[0].clone();
    let (post, one) = (d.placed_field(&post), d.items("root/loom/one").unwrap()[0].shape);
    let both = d.g.max(post, one);
    let clear = ink_kernel::query::prove_empty(&Arc::new(Tape::new(&d.g, both)), &d.load_ctx(), [-60., -60., -5.], [60., 60., 60.], None, 0.01, 0.003);
    assert!(matches!(clear.verdict, ink_kernel::query::Verdict::Proven), "it goes round the post");
}

/// How a machine is wired does not turn on what is written first: its parts, its wirings, its wires.
#[test]
fn the_order_of_clauses_changes_no_answer() {
    let parts = [
        "(instance a box2 (at (move -50 30 0)))",
        "(instance b box2 (at (move 50 30 0)))",
        "(instance t0 mount (axes (origin -25 -15 0) (x 0 1 0) (z 1 0 0)))",
        "(instance t1 mount (axes (origin 25 -15 0) (x 0 1 0) (z 1 0 0)))",
        "(instance post post (at (move 0 25 0)))",
    ];
    let wires = ["(wire plus a/p/+ b/p/+ (pvc-wire 20) t0 t1)", "(wire minus a/p/- b/p/- (pvc-wire 20) t0 t1)", "(wire thin a/q/a b/q/a (fep-wire 28) t0 t1)"];
    let other = "(wiring far (clearance 1) (wire x a/q/b b/q/b (fep-wire 24)))";
    let laid = |parts: Vec<&str>, wires: Vec<&str>, first: bool| {
        let loom = format!("(wiring loom {})", wires.join(" "));
        let both = if first { format!("{other} {loom}") } else { format!("{loom} {other}") };
        let d = load(&format!("{} {both}", parts.join(" "))).unwrap_or_else(|e| panic!("{e:?}"));
        let mut said: Vec<String> = d.assembly("root").unwrap().wirings.iter().flat_map(|w| &w.wires).map(|w| format!("{} {:?} {:?}", w.name, w.length, w.tightest)).collect();
        said.sort();
        said
    };
    let turned = |v: &[&'static str], by: usize| v.iter().cycle().skip(by).take(v.len()).copied().collect::<Vec<_>>();
    let written = laid(turned(&parts, 0), turned(&wires, 0), false);
    assert_eq!(laid(turned(&parts, 2), turned(&wires, 1), true), written);
    assert_eq!(laid(turned(&parts, 3), turned(&wires, 2), true), written);
}

/// A post sweeps past the wire. Its starting point comes from a slider.
#[test]
fn slider_model_and_drawing_share_route_with_moving_obstacle() {
    use crate::services::route::FOUND;
    let _alone = crate::HoldAhead::new();
    let dir = Scratch::new("slider-moving-obs");
    let file = dir.join("model.ink");
    let len = 90. + crate::tests::loose::new_mm();
    let src = format!(
        r#"(import "std")
        (t-span 0 1s)
        (param s 0 (limits -10 10))
        (body plug (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body arm (shape (box-bounds -3 3 -3 3 -3 3)))
        (assembly root
          (instance a plug (at (rot-y 90)))
          (instance b plug (at (rot-y -90) (move 80 0 0)))
          (instance mover arm (at (move 40 (+ s (* 20 (- (/ t 1s) 0.5))) -18)))
          (wiring loom (wire one a/p b/p (fep-wire 24) (length {len}))))"#
    );
    std::fs::write(&file, &src).unwrap();
    let before = FOUND.get();
    Doc::load_file_importing(&CORE, &file, &[], &[]).unwrap();
    assert!(FOUND.get() > before);
    let before = FOUND.get();
    Doc::load_drawing(&CORE, &file, &[]).unwrap();
    assert_eq!(FOUND.get(), before);
    std::fs::write(&file, src.replace("param s 0", "param s 2")).unwrap();
    Doc::load_drawing(&CORE, &file, &[]).unwrap();
    assert!(FOUND.get() > before);
}

/// What a wire keeps clear of is asked of the whole machine as any clearance is: over tolerances and motion, however a part's
/// field is written. Only what it goes into and what holds it are left out, and only there.
#[test]
fn a_clearance_is_asked_of_the_whole_machine() {
    let clear = |inside: &str, placed: &str, beside: &str| {
        let src = format!(
            "{PARTS} (param off 16mm (tol -0.8mm 0.8mm)) (body src (shape (box-bounds -8 0 -10 10 0 20)) (attr material \"brass\") (port p (at (rot-y 90) (move 0 0 10)) (pins high) (lead 2)))
             (body tgt (shape (box-bounds 0 8 -10 10 0 20)) (attr material \"brass\") (port p (at (rot-y -90) (move 0 0 10)) (pins high) (lead 2)))
             (body thin (shape (* 0.01 (box-bounds -4 4 -14 14 0 40)))) (body near (shape (box-bounds -49.9 -49 0.9 3 9 11)))
             (assembly unit (instance a src (at (move -50 0 0))) (instance b tgt (at (move 50 0 0))) (wiring loom (clearance 1) (wire one a/p b/p (fep-wire 24) (length 100)) {inside}))
             (assembly root (instance u unit {placed}) {beside})"
        );
        let d = lies(&src).unwrap_or_else(|e| panic!("{e:?}"));
        let claim = d.asserts.iter().find(|a| a.name == "wiring:root/u/loom/one/clear").expect("it is asked").claim.clone();
        let Claim::Clearance(a, b, _) = claim else { panic!("a clearance") };
        assert_eq!(d.inexact_inputs(&[a, b], &[]).estimated.len(), 1, "where it hangs is an estimate, whoever asks");
        let ctx = d.ctx(&[], 0.).unwrap();
        let mut v = view::ModelView::new(d, ctx);
        let over = v.declared_spans().unwrap();
        v.set_param_spans(&over).unwrap();
        v.motion = Some((0., 1.));
        claims::check(&mut v, claim, None, Default::default()).unwrap().status
    };
    use claims::Status::{Fails, Holds};
    for (inside, placed, beside, is, what) in [
        ("", "", "", Holds, "of its own terminals"),
        ("", "(at (move (* 20mm/s t) 0 0))", "", Holds, "of its own terminals, all of it moved"),
        ("(tied 50 one)", "", "", Holds, "of the tie round it"),
        ("", "", "(instance p post (at (move 0 15.8 0)))", Holds, "of a post beside it"),
        ("", "", "(instance p post (at (move 0 off 0)))", Fails, "of a post that may stand nearer than it is drawn"),
        ("", "", "(instance p thin (at (move 0 (- 45 (* 30mm/s t)) 0)))", Fails, "of a post whose field is no distance"),
        ("", "", "(instance p near (at (move 0 0 (- 30 (* 30mm/s t)))))", Fails, "of what comes beside its end and not what it goes into"),
        ("", "", "(instance p post (at (move 0 (- 30 (* 15mm/s t)) 0)))", Fails, "of a post that comes near"),
    ] {
        assert_eq!(clear(inside, placed, beside), is, "clear {what}");
    }
}

/// Numbers read off a wire that hangs, or off a tie on it, are estimates as it is.
#[test]
fn what_is_read_of_a_free_wire_stays_an_estimate() {
    let src = format!(
        "{PARTS} (assembly root {TWO} (wiring loom (wire x a/p/+ b/p/+ (fep-wire 24)) (tied 50 x)))
         (require low (value (nth (nth (bounds (shape-of root/loom/x)) 0) 2) > 0)) (require tie (clearance (shape-of root/loom/tie-1) (box-bounds -80 80 -50 50 -3 0) 0.1mm))"
    );
    let d = lies(&src).unwrap_or_else(|e| panic!("{e:?}"));
    for name in ["low", "tie"] {
        let claim = &d.asserts.iter().find(|a| a.name == name).unwrap().claim;
        assert_eq!(d.inexact_inputs(&d.claim_roots(claim), &[]).estimated.len(), 1, "{name}");
    }
}

/// Things made here are known by the part they are of, never by a name: not a plug by its own, nor a port by its plug's.
#[test]
fn plugs_of_the_same_name_are_not_mistaken() {
    let load = |src: String| lies(&format!("{PARTS} {src}"));
    // `left.s` of one wiring and `left/s` of another are 100 mm apart.
    let far = "(assembly case (instance sec socket)) (assembly root (instance left.sec socket (at (move -50 0 0))) (instance left case (at (move 50 0 0)))
        (instance m box2 (at (move -50 40 0))) (instance n box2 (at (move 50 40 0)))";
    let d =
        load(format!("{far} (wiring a (wire x left.sec/s/+ m/p/+ (fep-wire 24))) (wiring b (wire y left/sec/s/+ n/p/+ (fep-wire 24)) (wire z left.sec/s/- m/p/- (fep-wire 24))))"))
            .unwrap_or_else(|e| panic!("{e:?}"));
    let root = d.assembly("root").unwrap();
    let to: Vec<String> = root.wirings.iter().flat_map(|w| &w.wires).map(|w| w.cores[0].ends[0].as_ref().unwrap().to_string()).collect();
    assert!(to.contains(&"a/<left.sec>.s-plug/wires/+".into()) && to.contains(&"a/<left.sec>.s-plug/wires/-".into()) && to.contains(&"b/left.sec.s-plug/wires/+".into()), "{to:?}");
    // Two assemblies whose plugs have one name take what their own crimps take.
    let seats = |ways: [u32; 2]| {
        let unit = |k: usize, name: &str| {
            format!(
                "(body socket-{name} (shape (box-bounds -8 8 -4 0 0 12)) (port s (at (rot-x -90) (move 0 0 6)) (pins + -) (pitch 6) (mates plug (crimp plug (ways {})))))
                 (assembly {name} (instance s socket-{name}) (instance a box2 (at (move 0 40 0))) (wiring loom (wire x a/p/+ s/s/+ (fep-wire 24)) (wire y a/p/- s/s/+ (fep-wire 24))))",
                ways[k]
            )
        };
        let d = load(format!("{} {} (assembly root (instance a one) (instance b two (at (move 40 0 0))))", unit(0, "one"), unit(1, "two"))).unwrap_or_else(|e| panic!("{e:?}"));
        let Claim::Value(v, ..) = d.asserts.iter().find(|a| a.name == "wiring:root/seats").unwrap().claim else { panic!("a value") };
        d.load_value(v).unwrap()
    };
    assert_eq!([seats([2, 2]), seats([2, 1]), seats([1, 2])], [0., -1., -1.]);
    // Cores that go to two sockets of one part, each with a plug whose port is `wires`.
    let two = "(body wide (shape (box-bounds -58 58 -4 0 0 12)) (port s (at (rot-x -90) (move -50 0 6)) (pins + -) (pitch 6) (mates plug)) (port q (at (rot-x -90) (move 50 0 6)) (pins + -) (pitch 6) (mates plug)))";
    let said = load(format!(
        "{two} (assembly root (instance l wide) (instance a box2 (at (move 0 80 0))) (wiring loom (wire c (concat (fep-wire 24) (vec (vec \"cores\" \"1\" \"2\"))) (cores (1 l/s/+ a/p/+) (2 l/q/- a/p/-)))))"
    ));
    assert!(said.err().expect("they part").message.contains("part to different ports"));
}

#[test]
fn plugs_go_on_and_leads_come_with_their_part() {
    let (d, w) = wired(
        "(instance s socket (at (move -50 0 0))) (instance m motor (at (move 40 20 0)))
         (wiring loom (wire lead m/coil s/s (supplied)))",
    );
    let wires: Vec<_> = w.wires.iter().map(|x| (x.name.as_str(), x.length.round(), x.supplied.as_deref())).collect();
    assert_eq!(wires, [("lead-+", 120., Some("m")), ("lead--", 120., Some("m"))]);
    assert_eq!(w.wires[0].cores[0].ends[1].as_ref().unwrap().to_string(), "loom/s.s-plug/wires/+");
    let mates: Vec<String> = w.mates.iter().map(|m| format!("{} {}", m[0], m[1])).collect();
    assert_eq!(mates, ["s/s/+ loom/s.s-plug/wires/+", "s/s/- loom/s.s-plug/wires/-"]);
    let plug = d.assembly("root/loom").unwrap().instances[0].clone();
    // Face to face with the socket's port, so its own origin is on it.
    assert_eq!((plug.name.as_str(), plug.at.t.map(|n| d.g.as_const(n).unwrap())), ("s.s-plug", [-50., 0., 6.]));
}

/// A comb is one part with a place for each wire: they lie apart by what is said, and in the places named.
#[test]
fn one_part_holds_in_several_places() {
    let comb = "(instance c comb (axes (origin 0 0 0) (x 0 1 0) (z 1 0 0)))";
    let (mut d, w) = wired(&format!("{TWO} {comb} (wiring loom (clearance 0.4) (wire one a/p/+ b/p/- (fep-wire 24) c/right) (wire two a/p/- b/p/+ (fep-wire 24) c/left))"));
    assert_eq!(w.holds.iter().map(|h| (h.name.as_str(), h.wires.clone())).collect::<Vec<_>>(), [("c/right", vec![0]), ("c/left", vec![1])]);
    let [one, two] = ["one", "two"].map(|n| wire_at(&mut d, &format!("root/loom/{n}"), [0., if n == "one" { 10. } else { -10. }, 4.2]));
    assert!(one < 0. && two < 0., "{one} {two}");
    let said = no(&format!("{TWO} {comb} (wiring loom (wire one a/p/+ b/p/- (fep-wire 24) c))"));
    assert!(said.contains("'c' holds wires in 2 places: name one, c/left, c/right"), "{said}");
}

#[test]
fn halves_that_mate_meet_pin_on_pin() {
    let value = |turn: &str| {
        let (d, _) = wired(&format!("(instance a box2) (instance b box2 (frame-of a p {turn}) p) (wiring w (mate a/p b/p))"));
        let claim = d.asserts.iter().find(|a| a.name == "wiring:root/w/mates/a/p").unwrap();
        let Claim::Value(v, ..) = claim.claim else { panic!("a value") };
        d.load_value(v).unwrap()
    };
    // Met face to face, x along x, + is on +. Turned half round it is on -.
    assert!(value("") > 0., "{}", value(""));
    assert!(value("(rot-z 180)") < 0., "{}", value("(rot-z 180)"));
    // Half a pitch is for aside: 2 mm out, the halves do not meet.
    assert!(value("(move 0 0 2)") < 0., "{}", value("(move 0 0 2)"));
}

#[test]
fn what_cannot_be_wired_is_said() {
    let wire = |w: &str| no(&format!("{TWO} (wiring w {w})"));
    for (w, says) in [
        (
            "(wire x a/p b/q (fep-wire 24))",
            "a/p has the pins + -, and b/q a b: pins pair by name only where both have the same. Say which goes where: (cores (CORE a/p/+ b/q/a) ...)",
        ),
        ("(wire x a/p b/p (fep-wire 24))", "has 1 cores, and a/p and b/p have 2 pins to join"),
        ("(wire x a/p/+ c/p/+ (fep-wire 24))", "no part 'c' is placed above"),
        ("(wire x a/p/+ b/p/plus (fep-wire 24))", "'b/p' has no pin 'plus'"),
        ("(wire x a b (fep-wire 24))", "'a' is a part: a wire goes to a port or a pin of it"),
        ("(wire x a/p/+ b/p/+ (fep-wire 24) deck)", "'deck' does not say how it holds a wire"),
        ("(wire x a/p/+ b/p/+ (fep-wire 24) (length 20))", "it has 20.0 mm and is pulled straight. One length found to fit, by estimate, is"),
        ("(wire x a/p/+ b/p/+ (supplied))", "'a' comes with no wires"),
        ("(wire x a/p/+ b/p/+ (fep-wire 24 \"rad\"))", "no colour 'rad'"),
        ("(wire x a/p/+ b/p/+ (fep-wire 24)) (wire x a/p/- b/p/- (fep-wire 24))", "two parts of wiring 'w' are called 'x'"),
        ("(wire x a/p/+ b/p/+ (fep-wire 24)) (apart x y 5)", "no wire 'y' here"),
        ("(wire x a/p/+ b/p/+ (fep-wire 24)) (clearance -1)", "a clearance is 0 or more"),
        ("(wire x (vec 1 4 9 20 40 (vec \"cores\" \"1\" \"1\")) (cores (1 a/p/+ b/p/+)))", "a make has two cores named '1'"),
        ("(wire x (fep-wire 24) (cores (1 a/p/+ b/p/+)) (cores (1 a/p/- b/p/-)))", "wire 'x' says its cores twice"),
        ("(mate a/p a/none)", "'a' has no port or frame 'none'"),
        ("(part a b)", "'a' names two parts"),
        ("(wire x a/p/+ b/p/+ (fep-wire 24) (end left mount))", "is no end of a wire"),
        ("(wire x a/screw b/p/+ (fep-wire 24) (end from plug))", "'a/screw' is a plain frame"),
        ("(state a on)", "'a' has no state 'on'"),
    ] {
        let said = wire(w);
        assert!(said.contains(says), "{w}: {said}");
        assert!(!said.contains("(via ") && !said.contains("loose"), "in a wiring's own words: {said}");
    }
    let said = no("(instance m motor (at (move 40 20 0))) (instance a box2 (at (move -50 30 0))) (wiring w (wire x m/coil/+ a/p/+ (fep-wire 24)))");
    assert!(said.contains("comes with its own wires"), "{said}");
    let said = no("(instance m motor (at (move 40 20 0))) (instance n motor (at (move -40 20 0))) (wiring w (wire x m/coil/+ n/coil/+ (supplied)))");
    assert!(said.contains("comes with its own wires too"), "{said}");
    let said = no("(instance a box2) (instance b box2 (at (move (* 10mm/s t) 40 0))) (wiring w (wire x a/p/+ b/p/+ (fep-wire 24)))");
    assert!(said.contains("'a' to 'b', which move apart"), "{said}");
}

/// Past the end of its jacket each core is a wire of its own, as long as the strip says or from a frame to its pin.
#[test]
fn cores_go_on_alone_past_their_jacket() {
    const CORE: &str = "(vec \"core\" (fep-wire 24))";
    let cable = |said: &str| format!("(concat (vec 1.8 12 14 60 200 \"2 x 24\") (vec (vec \"cores\" \"r\" \"k\") {said}))");
    let wire = |make: &str, more: &str| {
        format!(
            "(instance a box2 (at (move -50 30 0))) (instance b box2 (at (move 50 30 0))) (instance c box2 (at (move 20 30 0))) (wiring w (clearance 0.2) (wire x {} (cores (r a/p/+ b/p/+) (k a/p/- c/p/-)) {more}))",
            cable(make)
        )
    };
    for (more, long) in [("(strip to 45)", Some(45.)), ("(strip to (at (rot-x 90) (move 35 -20 10)))", None)] {
        let (d, w) = wired(&wire(CORE, more));
        let made: Vec<String> = d.assembly("root/w").unwrap().instances.iter().map(|i| i.name.clone()).collect();
        assert_eq!(made, ["x.r-to", "x.k-to", "x"]);
        let x = &w.wires[0];
        for core in &x.loose {
            assert!(core.length > 30. && long.is_none_or(|mm: f64| core.length < mm + 1e-6), "{more}: {}", core.length);
        }
        assert!(x.length > x.loose.iter().map(|c| c.length).fold(0., f64::max) + 60., "{more}: it is as long as its jacket and a core, {}", x.length);
        let ctx = d.ctx(&[], 0.).unwrap();
        let clear: Vec<Claim> = d.asserts.iter().filter(|a| a.name.ends_with("/clear")).map(|a| a.claim.clone()).collect();
        assert_eq!(clear.len(), 3);
        let mut view = view::ModelView::new(d, ctx);
        for claim in clear {
            assert_eq!(claims::check(&mut view, claim, None, Default::default()).unwrap().status, claims::Status::Holds, "{more}");
        }
    }
    for (make, more, says) in [
        (CORE, "", "nothing says where its jacket ends"),
        (CORE, "(strip to 20)", "need 24 mm to reach aside"),
        (CORE, "(strip 45)", "is not (strip from MM) or (strip to MM), or either with a frame"),
        ("(vec \"core\" \"r\" (fep-wire 24))", "(strip to 45)", "says nothing of its core 'k' alone"),
    ] {
        let said = no(&wire(make, more));
        assert!(said.contains(says), "{more}: {said}");
    }
    let said = no(&format!("{TWO} (wiring w (wire x a/p/+ b/p/+ (fep-wire 24) (strip to 20)))"));
    assert!(said.contains("it has no jacket to strip"), "{said}");
}

/// Stripped from a hold on, a cable's jacket ends just past that, in line with where it lies in it. That is nowhere a builder
/// can say before it is laid.
#[test]
fn a_jacket_ends_past_the_hold_it_is_stripped_from() {
    const CABLE: &str = "(concat (vec 1.8 12 14 60 200 \"2 x 24\") (vec (vec \"cores\" \"r\" \"k\") (vec \"core\" (fep-wire 24))))";
    let ties = "(for k (range 2) (instance t$k mount (axes (origin (- (* 50 k) 25) -15 0) (x 0 1 0) (z 1 0 0))))";
    let model = |also: &str, way: &str| format!("{TWO} {ties} (wiring w {also} (wire x a/p b/p {CABLE} {way}))");
    let beside = "(wire y a/q/a b/q/a (fep-wire 20) t0 t1) (wire z a/q/b b/q/b (fep-wire 20) t0 t1)";
    for (also, way) in [("", "(strip from t0) t0 t1 (strip to t1)"), ("", "(strip from t0/clip) t0 t1 (strip to t1/clip)"), (beside, "t0 t1 (strip to t1)")] {
        let (_, w) = wired(&model(also, way));
        let x = w.wires.iter().find(|x| x.name == "x").unwrap();
        assert!(!x.loose.is_empty());
        for core in &x.loose {
            // Its grip is 9.2 mm, and the jacket ends its own diameter past it: 8.2 from the middle.
            let [[from, _], _] = core.at;
            let end = [-25. - 8.2, 25. + 8.2][core.side];
            assert!((from[0] - end).abs() < 1e-6, "{way}: {from:?}");
            // On the bridge, 4.6 mm up, where the jacket's own middle is 1.8 mm higher.
            assert!((from[2] - 6.4).abs() < 0.7, "{way}: {from:?}");
        }
    }
    // Any slack said at that end is its cores': past the hold the jacket has none.
    let long = |way: &str| wired(&model("", way)).1.wires[0].loose[0].length;
    let (as_is, more) = (long("t0 t1 (strip to t1)"), long("t0 t1 (strip to t1) (spare 15)"));
    assert!(more > as_is + 5., "{as_is} {more}");
    assert!(no(&model("", "(strip from t1) t0 t1")).contains("stripped at 't1', which is not the first place on its way"));
    // Before a frame it is the cores' too, and past it the jacket's.
    let frame = "(strip from (at (rot-y 90) (move -42 -15 7)))";
    assert!(long(&format!("(spare 20) {frame} t0 t1")) > long(&format!("{frame} t0 t1")) + 5.);
}

/// A port is of one body: the wire on it touches that, or is not connected, and nothing beside it is excused.
#[test]
fn a_wire_ends_on_the_one_body_its_port_is_of() {
    // A housing whose holes are narrower than the wire, 0.63 mm thick, or wider; and one of no holes.
    let bodies = "(body holed (shape (subtract (box-bounds -6 6 -3 3 -14 0) (cylinder-z 0.4 80))) (frame back (at))) (body open (shape (subtract (box-bounds -6 6 -3 3 -14 0) (cylinder-z 0.9 80))))
        (body wide (shape (subtract (box-bounds -16 16 -16 16 -3 0) (cylinder-z 10 80)))) (body slot (shape (subtract (box-bounds -6 6 -6 6 -3 0) (cylinder-z 2.5 80) (box-bounds 0 8 -1 1 -4 1))))
        (body slit (shape (subtract (box-bounds -6 6 -6 6 -3 0) (cylinder-z 0.8 80) (rotate-z (box-bounds 0 12 -0.1 0.1 -4 1) 13))))
        (body block (shape (box-bounds -6 6 -3 3 -14 0))) (body side (shape (box-bounds 0.4 5 -3 3 0 3))) (body beside (shape (box-bounds 0.3 5 -3 3 -2 3)))";
    let and = |more: &str, cap: &str| {
        let brass = format!("{bodies} {more}").replace(" (shape", " (attr material \"brass\") (shape");
        format!(
            "{PARTS} {brass} (assembly cap {cap}) (assembly root (instance h cap (at (rot-x 90) (move -20 0 10))) (instance b box2 (at (move 50 30 0))) (wiring w (wire x h/w/a b/p/+ (fep-wire 24))))"
        )
    };
    let made = |cap: &str| and("", cap);
    let off = |d: &Doc, ctx: &Ctx| {
        let Claim::Value(off, ..) = d.asserts.iter().find(|a| a.name == "wiring:root/w/ends").unwrap().claim else { panic!("it is a number") };
        eval_point(&Tape::new(&d.g, off), ctx, [0.; 3])
    };
    // Of one whose other wires need not lie.
    let on = |src: &str| {
        let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
        (10. * off(&d, &d.load_ctx())).round() / 10.
    };
    let ends = |cap: &str| lies(&made(cap)).map(|d| off(&d, &d.load_ctx())).map_err(|e| e.message);
    let port = |up: f64| format!("(port w (at (move 0 0 {up})) (pins a) (lead 3))");
    // On a face, a little in it, over a hole, or in one; or its copper, 0.51 mm thick, so many mm off, however its body is written or turned.
    for (part, up, says) in [
        ("block", 0., 0.),
        ("block", -2., 0.),
        ("block", 0.7, -0.7),
        ("block", 20., -20.),
        ("holed", 0., 0.),
        ("open", 0., 0.),
        ("wide", 0., -9.7),
        ("slot", 0., -2.2),
        ("slit", 0., 0.),
    ] {
        assert_eq!(on(&made(&format!("(instance part {part}) {}", port(up)))), says, "{part} {up}");
    }
    let far = "(instance far block (at (move 30 0 0)))";
    let cases = [
        ("(body thin (shape (box-bounds -2 2 -2 2 -0.018 0)))", format!("(instance part thin) {far} {}", port(0.)), 0.),
        ("(body tab (shape (box-bounds 0.2 0.35 -0.08 0.08 -2 0)))", format!("(instance part tab (at (rot-z 22.5))) {}", port(0.)), 0.),
        ("(body faint (shape (* 0.01 (box-bounds -6 6 -3 3 -14 0))))", format!("(instance part faint) {}", port(10.)), -10.),
        // It can leave between two half rings, one behind the other, and is 0.9 mm off them.
        (
            "(fn half (r side) (max (- (abs (- (len2 x y) r)) 0.1) side (- (abs (+ z 2)) 2))) (body stagger (shape (min (half 1.3 (neg y)) (half 3.4 y))))",
            format!("(instance part stagger) {}", port(-1.)),
            -0.9,
        ),
        // Through a frame between, though another is where the wire ends.
        (
            "(body low (shape (box-bounds -3 3 -3 3 -15 -10)) (frame pad (at))) (assembly inner (instance low low) (instance spare block) (frame pad (frame-of low pad)))",
            "(instance sub inner) (port w (frame-of sub pad) (pins a) (lead 3))".to_string(),
            -10.,
        ),
        // So for a pin that is written on another than its port, and passed on.
        (
            "(body low (shape (box-bounds -3 3 -3 3 -15 -10)) (frame pad (at))) (body near (shape (box-bounds -5 5 -3 3 -3 0)) (frame pad (at (move 4 0 0))))
             (assembly inner (instance low low) (instance near near) (port pad (at) (pins (pin p (frame-of low pad)) (pin q (frame-of near pad)))))
             (assembly passed (instance piece inner) (port pad (frame-of piece pad)))",
            "(instance sub passed) (port w (at) (pins (pin a (at (frame-of sub pad/p)))) (lead 3))".to_string(),
            -10.,
        ),
    ];
    for (more, cap, says) in &cases {
        assert_eq!(on(&and(more, cap)), *says, "{cap}");
    }
    // Insulation that touches the one beside it, at its rim or all along, connects nothing: its copper is off that.
    let next = |by: &str| on(&made(&format!("(instance far block (at (move 0 0 -40))) (instance next block (at (move 6.64 0 {by}))) {}", port(0.))));
    assert_eq!([next("0"), next("3")], [-0.4, -0.4]);
    // One that moves, or may be elsewhere, is off it there.
    let slid = |by: &str| and(by, &format!("(instance part block (at (move 0 0 pos))) {}", port(0.)));
    let (moves, may) = ("(t-span 0s 1s) (def pos (* -10mm/s t))", "(param pos 0mm (tol -10mm 0mm))");
    for by in [moves, may] {
        let d = Doc::load_str_in(&CORE, &slid(by), "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{by}: {}", e.message));
        let mut there = d.load_ctx();
        assert!(off(&d, &there) >= 0., "{by}");
        match by == moves {
            true => there.t = 1.,
            false => there.params = vec![-10.; there.params.len()],
        }
        assert!(off(&d, &there) < 0., "{by}");
    }
    // One that slides under it by less than the wire is thick stays, though no place of the wire's end stays over it.
    let thin = "(param pos 0mm (tol -0.25mm 0.25mm)) (body thin (shape (box-bounds -0.1 0.1 -1 1 -1 0)))";
    let d = Doc::load_str_in(&CORE, &and(thin, &format!("(instance part thin (at (move pos 0 0))) {}", port(0.))), "t", Path::new("."), &[])
        .unwrap_or_else(|e| panic!("{}", e.message));
    for pos in [-0.25, 0., 0.25] {
        let mut there = d.load_ctx();
        there.params = there.params.iter().map(|_| pos).collect();
        assert!(off(&d, &there) > 0., "{pos}");
    }
    // What stands beside it is in its way, whether it is of the same part, the only thing there, or as near as its own.
    let next = "(instance next block (at (move 6.4 0 0)))";
    for (beside, says) in [
        ("(instance part holed) (instance side side)", "'root/h/side' is in front of it"),
        ("(instance far block (at (move 0 0 -40))) (instance side beside)", "'root/h/side' is in front of it"),
    ] {
        let said = ends(&format!("{beside} {}", port(0.))).unwrap_err();
        assert!(said.contains(says), "{said}");
    }
    let said = ends(&format!("(instance part holed) {next} {}", port(0.))).unwrap_err();
    assert!(said.contains("on two bodies of 'h', 'h/part' and 'h/next'"), "{said}");
    // In a crimp it may meet what that is on, right behind its end; but nothing else there.
    let butt = |y: f64| {
        lies(&format!(
            "{PARTS} (body stub (shape (rod-z 1.2 -20 0 0 0)) (attr material \"brass\") (port p (at) (pins a) (lead 0))) (body bar (shape (rod-z 1.1 -20 0 0 0)))
             (body butt (shape (subtract (rod-z 2.4 -5 1 0 0) (rod-z 1.3 -6 2 0 0))) (attr material \"brass\") (frame mate (at (rot-x 180))) (port wire (at (move 0 0 0.9)) (lead 0.1)))
             (assembly root (instance h stub (at (rot-x 90) (move -20 0 10))) (instance n bar (at (rot-x 90) (move -20 {y} 10))) (instance b box2 (at (move 50 30 0)))
               (wiring w (clearance 0.4) (wire x h/p/a b/p/+ (fep-wire 24) (end from butt))))"
        ))
    };
    assert_eq!(refused(butt(50.)), None);
    assert!(refused(butt(0.)).is_some_and(|said| said.contains("'root/n'")));
    // A plug is known by name as a placed part is: off its one body a wire is still of that, and of several it is of the one written.
    let plugged = |plug: &str| {
        let d = Doc::load_str_in(
            &CORE,
            &format!(
                "{PARTS} (body stub (shape (rod-z 1.2 -20 0 0 0)) (attr material \"brass\") (port p (at) (pins a) (lead 0))) (body shell (shape (rod-z 2.4 0 4 0 0)) (attr material \"brass\") (frame mate (at (rot-x 180))) (frame top (at (move 0 0 4))) (port wire (at (move 0 0 4.3)) (lead 0.1)))
                 (body half (shape (box-bounds -2 0 -2 2 0 4)) (frame top (at (move 0 0 4)))) (assembly halves (instance l half) (instance r half (at (rot-z 180))) (frame mate (at (rot-x 180))) (port wire (frame-of l top) (lead 0.1)))
                 (assembly root (instance h stub (at (rot-x 90) (move -20 0 10))) (instance b box2 (at (move 50 30 0))) (wiring w (clearance 0.4) (wire x h/p/a b/p/+ (fep-wire 24) (end from {plug}))))"
            ),
            "t",
            Path::new("."),
            &[],
        );
        d.map(|d| ((10. * off(&d, &d.load_ctx())).round() / 10., d.asserts.iter().any(|a| a.name.contains("/laid/")))).map_err(|e| e.message)
    };
    assert_eq!(plugged("shell"), Ok((-0.3, false)));
    assert!(!plugged("halves").is_err_and(|said| said.contains("on two bodies")));
    // Written from one it is of that, and the other is in its way.
    let said = ends(&format!("(instance part holed) {next} (port w (frame-of part back) (pins a) (lead 3))")).unwrap_err();
    assert!(said.contains("'root/h/next' is right behind it"), "{said}");
}

/// Where nothing says that what a wire touches is its contact, whether it is on it is not settled; and what it may have missed is named.
#[test]
fn a_wire_on_what_may_be_plastic_is_not_settled() {
    let shaped = |shape: &str, case: &str, port: &str| {
        let src = format!(
            "{PARTS} (t-span 0s 1s) (body case (shape {shape}) {case}) (body bar (shape (box-bounds 8 12 -3 3 -14 0)) (attr material \"brass\") (frame top (at (move 10 0 0))))
             (assembly pole (instance case case) (instance bar bar) (port w {port} (pins a) (lead 3))) (assembly block (instance p pole) (port w (frame-of p w)))
             (assembly root (instance h block (at (rot-x 90) (move -20 0 10))) (instance b box2 (at (move 50 30 0))) (wiring w (wire x h/w/a b/p/+ (fep-wire 24))))"
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{port}: {}", e.message));
        let claim = d.asserts.iter().find(|a| a.name == "wiring:root/w/ends").unwrap().clone();
        let ctx = d.load_ctx();
        let settled = claims::check(&mut view::ModelView::new(d, ctx), claim.claim.clone(), None, Default::default()).unwrap().status;
        (settled, claim.text)
    };
    let block = |case: &str, port: &str| shaped("(box-bounds -6 6 -3 3 -14 0)", case, port);
    for (case, why) in [
        ("", "which is not said to be metal there"),
        ("(attr material \"nylon\")", "which states that it is of nylon"),
        ("(attr material \"LCP\") (attr metallic 1)", "which states that it is of LCP"),
        ("(attr material \"Zytonal\") (attr metallic 1)", "which states Zytonal, which Ink does not know"),
    ] {
        let (status, said) = block(case, "(at)");
        assert_eq!(status, claims::Status::Unknown, "{case}");
        assert!(said.contains(&format!("on 'h/p/case' at h/p/w/a, {why}")) && said.contains("is 'h/p/bar', 7.7 mm off"), "{said}");
    }
    // Written on its plastic by name it is no more joined to anything.
    let (status, said) = block("(attr material \"nylon\") (frame back (at))", "(frame-of case back)");
    assert_eq!(status, claims::Status::Unknown, "{said}");
    assert_eq!(block("(attr material \"brass\")", "(at)").0, claims::Status::Holds);
    // One written as one body looks it, or not, where the wire is.
    for (from, status) in [("-1.5", claims::Status::Holds), ("2", claims::Status::Unknown)] {
        let (found, said) = block(&format!("(attr material (data density 2g/cm3)) (attr metallic (min 1 (max 0 (- x {from}))))"), "(at)");
        assert_eq!((found, said.contains("At h/p/w/a on metal, as it is drawn (no material stated)")), (status, status == claims::Status::Holds), "{said}");
    }
    // In a hole of metal it is on it, though that is wider or slit. Between a bar and a spring it is in none, though they leave it no way out.
    let clamp = |foot: f64| format!("(min (box-bounds -2 2 -1.5 -0.7 -14 0) (subtract (box-bounds -2 2 {foot} 1.5 -14 0) (box-bounds -1.2 1.2 -3 1 -15 1)))");
    let barrel = "(subtract (cylinder-z 1.1 28) (cylinder-z 0.8 40) (slab-z -1 9)";
    use claims::Status::{Fails, Holds, Unknown};
    let slit = format!("{barrel} (box-bounds 0 2 -0.15 0.15 -20 1))");
    for (shape, looks, brass) in [(format!("{barrel})"), Holds, Holds), (slit, Holds, Holds), (clamp(-0.7), Holds, Holds), (clamp(-0.4), Unknown, Fails)] {
        for (case, status) in [("(attr metallic 1)", looks), ("(attr material \"brass\")", brass)] {
            let (found, said) = shaped(&shape, case, "(at (move 0 0 -2))");
            assert_eq!(found, status, "{shape} {case}: {said}");
        }
    }
    // Nor in a hook of one piece that it can slip out of, or between two halves of a ring, one lower than the other.
    let half = |r: f64, side: &str| format!("(subtract (cylinder-z {} 28) (cylinder-z {r} 40) (slab-z -1 9) (box-bounds {side} -9 9 -20 20))", r + 0.3);
    let hook = format!("(min {} {} (box-bounds -0.2 0.2 0.8 2.2 -14 -1))", half(0.8, "0 9"), half(1.9, "-9 0"));
    let step = format!("(min (max {} (+ z 2.02)) (max {} (- -1.98 z)))", half(0.8, "0.05 9"), half(0.8, "-9 -0.05"));
    for shape in [hook, step] {
        for (case, status) in [("(attr metallic 1)", Unknown), ("(attr material \"brass\")", Fails)] {
            let (found, said) = shaped(&shape, case, "(at (move 0 0 -2))");
            assert_eq!(found, status, "{shape} {case}: {said}");
        }
    }
    // It is to look it at every moment.
    let (status, said) = block("(attr metallic (min 1 (max 0 (- x 2 (* 8 (/ t 1s))))))", "(at (move 4 0 0))");
    assert_eq!(status, claims::Status::Unknown, "{said}");
    assert_eq!(block("", "(frame-of bar top)").0, claims::Status::Holds);
    // Off it by no more than a part is drawn to it is not settled, and by more it is not on it.
    for (port, status) in [("(at (frame-of bar top) (move 0 0 0.15))", claims::Status::Unknown), ("(at (frame-of bar top) (move 0 0 0.3))", claims::Status::Fails)] {
        assert_eq!(block("", port).0, status, "{port}");
    }
    // Nor is it settled in a clamp that is open for a thicker one.
    for (up, status) in [(0.5, claims::Status::Unknown), (0.8, claims::Status::Fails)] {
        assert_eq!(block("", &format!("(at (frame-of bar top) (move 0 0 {up})) (takes-wire (mm2 0.2 2))")).0, status, "{up}");
    }
    // Off the body it is of and on another it says so.
    let (status, said) = block("", "(at (frame-of bar top) (move -10 0 0))");
    assert_eq!(status, claims::Status::Fails);
    assert!(said.contains("ends on 'h/p/case' at h/p/w/a, 7.7 mm off 'h/p/bar', which its port is of"), "{said}");
}

/// What turns is in the way as far as it reaches, and no farther.
#[test]
fn a_loose_core_lies_beside_what_turns() {
    let beside = |y: f64, also: &str| {
        let turns = "(t-span 0 1s) (param more 0 (tol 0 8)) (body arm (shape (box-bounds 0 20 -2 2 -2 2))) (body under (shape (+ z 200)))
            (body longer (shape (box-bounds 0 (+ 20 more) -2 2 -2 2)))";
        let cable = "(concat (vec 1.8 12 14 60 200 \"2 x 24\") (vec (vec \"cores\" \"+\" \"-\") (vec \"core\" (fep-wire 24))))";
        let src = format!(
            "{PARTS} {turns} (assembly root (instance arm arm (at (move 0 0 10)) (turn z (* 360 (/ t 1s)))) {also}
             (instance a box2 (at (rot-z 90) (move -40 {y} 0))) (instance b box2 (at (rot-z -90) (move 70 {y} 0)))
             (wiring w (wire x {cable} (cores (+ a/p/+ b/p/-) (- a/p/- b/p/+)) (strip from (axes (origin 0 {y} 10) (x 0 1 0) (z 1 0 0))))))"
        );
        lies(&src)
    };
    // (One that turns and has no end to it is as big as it is.)
    for also in ["", "(instance under under (at) (turn z (* 360 (/ t 1s))))"] {
        assert_eq!(refused(beside(25., also)), None, "{also}");
    }
    let said = refused(beside(14., "")).expect("the arm comes by it");
    assert!(said.contains("arm"), "{said}");
    // It is as long, and stands as far, as its tolerance lets it.
    for may in ["longer (at (move 0 0 10))", "arm (at (move 0 more 10))"] {
        let said = refused(beside(23., &format!("(instance other {may} (turn z (* 360 (/ t 1s))))"))).expect(may);
        assert!(said.contains("the part 'root/other' is in front of it"), "{may}: {said}");
    }
}

/// What a loose core is asked is what a wire is: it is one, of the cable it is cut from.
#[test]
fn loose_cores_are_counted_with_their_cable() {
    const CORE: &str = "(vec \"core\" (fep-wire 24))";
    const FRAME: &str = "(strip to (at (rot-x 90) (move 35 -20 10)))";
    let model = |c: &str, core: &str, cores: &str, more: &str| {
        let make = format!("(concat (vec 1.8 12 14 60 200 \"2 x 24\") (vec (vec \"cores\" \"r\" \"k\") {core}))");
        let d = if more.contains("d/p") { "(instance d box2 (at (rot-z 180) (move 50 -20 0)))" } else { "" };
        let to = if cores.contains("s/t") {
            "(instance s steps (at (move 35 20 0)))".to_string()
        } else {
            format!("(instance b box2 (at (move 50 30 0))) (instance c box2 (at {c})) {d}")
        };
        load(&format!("(instance a box2 (at (move -50 30 0))) {to} (wiring w (clearance 0.2) (wire x {make} (cores {cores}) {more}))"))
    };
    const C: &str = "(move 20 30 0)";
    const R: &str = "(r a/p/+ b/p/+)";
    const K: &str = "(k a/p/- c/p/-)";
    let ok = |d: R<Doc>| d.unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
    let wire = |d: &Doc| d.assembly("root").unwrap().wirings[0].wires[0].clone();
    let holds = |d: Doc| {
        let ctx = d.ctx(&[], 0.).unwrap();
        let asked: Vec<(String, Claim)> =
            d.asserts.iter().filter(|a| a.name.contains("/apart/") || a.name.ends_with("/clear")).map(|a| (a.name.clone(), a.claim.clone())).collect();
        let mut view = view::ModelView::new(d, ctx);
        let mut no = asked.iter().filter(|(_, claim)| claims::check(&mut view, claim.clone(), None, Default::default()).unwrap().status != claims::Status::Holds);
        (asked.len(), no.next().map(|n| n.0.clone()))
    };
    // Cut to a length it is that long, wherever its jacket ends, and whichever order its cores are written in.
    let seen = |d: Doc| {
        let x = wire(&d);
        let to = d.body("root/w/x").unwrap().attrs.iter().find(|a| a.0 == "to").map(|a| format!("{:?}", a.1));
        (x.length, x.loose.iter().map(|l| (l.name.clone(), l.length, l.make.radius)).collect::<Vec<_>>(), to)
    };
    for more in [format!("{FRAME} (length 220)"), "(strip to 45) (length 220)".into()] {
        let one = seen(ok(model(C, CORE, &format!("{R} {K}"), &more)));
        assert!((one.0 - 220.).abs() < 1e-6 && one.2.as_ref().is_some_and(|to| to.contains("b/p and c/p")), "{more}: {one:?}");
        assert_eq!(one, seen(ok(model(C, CORE, &format!("{K} {R}"), &more))), "{more}");
    }
    // What is said of one core is said over what is said of any, in either order: to the bill as to the shape.
    let r = "(vec \"core\" \"r\" (fep-wire 26))";
    for both in [format!("{r} {CORE}"), format!("{CORE} {r}")] {
        let x = wire(&ok(model(C, &both, &format!("{R} {K}"), "(strip to 45)")));
        let size = |core: &str| (x.cores.iter().find(|c| c.name == core).unwrap().make.as_ref().unwrap().size, x.loose.iter().find(|l| l.core == core).unwrap().make.size);
        let awg = |mm| Some(crate::wiring::Size::Awg(mm));
        assert_eq!((size("r"), size("k")), ((awg(26.), awg(26.)), (awg(24.), awg(24.))));
    }
    // Each is cut to its own pin, and the longest to what is said: pins that stand one behind another, and one far aside.
    let steps = wire(&ok(model("(move 20 12 0)", CORE, &format!("{R} {K}"), "(strip to 60)")));
    let long = |core: &str| steps.loose.iter().find(|l| l.core == core).unwrap().length;
    assert!((long("r") - 60.).abs() < 1e-6 && (35. ..50.).contains(&long("k")), "{} {}", long("r"), long("k"));
    // Where that is a short way far aside, as long as is said it may be.
    for (r, k, more) in [("b/p/+", "c/p/-", "(strip to 30)"), ("s/t/11", "s/t/14", "(strip to 30) (length 220)")] {
        assert_eq!(holds(ok(model("(move 20 13 0)", CORE, &format!("(r a/p/+ {r}) (k a/p/- {k})"), more))), (3, None), "{more}");
    }
    // Two cables that share contacts lie there by where they come from: what they are called changes no cut.
    let cuts = |x: &str| {
        let make = format!("(concat (vec 1.8 12 14 60 200) (vec (vec \"cores\" \"r\" \"k\") {CORE}))");
        let wire = |name: &str, from: [&str; 2], z: i32| {
            format!("(wire {name} {make} (cores (r a/p/{} b/p/+) (k a/p/{} b/q/a)) (strip to (at (rot-x 90) (move 47 -20 {z}))))", from[0], from[1])
        };
        let (_, w) = wired(&format!(
            "(instance a four (at (move -50 30 0))) (instance b taken (at (move 50 30 0))) (wiring w (clearance 0.2) {} {})",
            wire(x, ["+", "v"], 4),
            wire("y", ["-", "u"], 22)
        ));
        let mut all: Vec<(bool, f64)> = w.wires.iter().map(|w| (w.name == "y", w.length)).collect();
        all.sort_by_key(|a| a.0);
        all
    };
    assert_eq!(cuts("x"), cuts("z"));
    // A bare frame is a place on its way at either end, and ends no jacket.
    let e = model(C, CORE, &format!("{R} {K}"), "(at (rot-x 90) (move 35 -20 10))").err().unwrap();
    assert!(e.message.contains("nothing says where its jacket ends") && e.hint.unwrap().contains("(strip to FRAME)"));
    // On a contact that has a wire on it, or another core, one lies beside that.
    for more in ["(strip to 45)) (wire y b/p/+ c/p/+ (fep-wire 24)", "(strip to 45)) (wire y b/p/- c/p/+ (fep-wire 24)"] {
        let k = if more.contains("b/p/+") { K } else { "(k a/p/- b/p/+)" };
        assert_eq!(holds(ok(model(C, CORE, &format!("{R} {k}"), more))), (4, None), "{more}");
    }
    // One core alone comes out of the ring they lie in too.
    assert_eq!(wire(&ok(model(C, CORE, "(r a/p/+ b/p/+) (k a/p/- open)", "(strip to 45)"))).loose.len(), 1);
    for cores in [format!("{R} {K}"), format!("{K} {R}")] {
        let e = model("(rot-z 90) (move 20 -8 0)", CORE, &cores, "(strip to 42)").err().unwrap();
        assert!(e.message.contains("face different ways"), "{}", e.message);
    }
    // Every bit of a cable is kept apart from another, and clear of all else: the cores past its other end too.
    let near = "(strip to 45)) (wire y b/p/- d/p/+ (fep-wire 24) (length 30)) (apart x y 10";
    assert_eq!(holds(ok(model(C, CORE, &format!("{R} {K}"), near))), (5, Some("wiring:root/w/apart/x/y".into())));
    assert_eq!(holds(ok(model("(move 0 30 0)", CORE, "(r a/p/+ c/p/+) (k c/p/- b/p/-)", "(strip from 65) (strip to 65)"))), (5, None));
}

/// A refusal names what is in the way, and what it says to change is enough: how far to raise two holds with a part in
/// line between them, and how long a lead is to be on a terminal the wire runs along.
#[test]
fn a_refusal_names_what_is_in_the_way_and_a_change_that_works() {
    let raised = |face: f64| {
        let src = format!(
            "{PARTS} (body high (shape tie-mount-shape) (hold clip (at) (grip 9.2) (face {face}) (wide 9.2))) (body bump (shape (box-bounds -2 2 -14 14 0 7)))
             (assembly root (instance deck deck) (instance a box2 (at (move -65 30 0))) (instance b box2 (at (move 65 30 0))) (instance bump bump (at (move 12 -15 0))) (for k (range 2) (instance t$k high (axes (origin (- (* 50 k) 25) -15 0) (x 0 1 0) (z 1 0 0))))
               (wiring loom (wire one a/p/+ b/p/+ (h07v-k 2.5 \"black\") t0 t1)))"
        );
        lies(&src)
    };
    let leading = |lead: &str| {
        let src = format!(
            "{PARTS} (body ledge (shape (subtract (box-bounds -8 8 -18 10 0 20) (box-bounds -9 9 -19 -10 8 21))) (port p (at (rot-x 90) (move 0 -10 8.1)) (pins l) {lead}))
             (assembly root (instance s ledge (at (move -20 45 40))) (instance e box2 (at (move 20 45 40))) (wiring loom (wire one s/p e/q/a (fep-wire 24))))"
        );
        lies(&src)
    };
    let number =
        |said: &str, after: &str| said.split(after).nth(1).unwrap_or_else(|| panic!("{said}")).split(|c: char| !(c.is_ascii_digit() || c == '.')).next().unwrap().to_string();
    let said = refused(raised(4.6)).expect("it cannot lie");
    assert!(said.contains("the part 'root/bump'"), "{said}");
    let mm: f64 = number(&said, "raise both holds ").parse().unwrap();
    assert_eq!(refused(raised(4.6 + mm)), None, "{said}");
    let said = refused(leading("")).expect("it cannot lie");
    assert!(said.contains("the part 'root/s'"), "{said}");
    let lead = number(&said, "(lead ");
    assert_eq!(refused(leading(&format!("(lead {lead})"))), None, "{said}");
}

/// Every wire that does not lie is said, each with what is in its way and what to change; those that do are laid as they
/// would be alone; and what is changed is all that is laid again.
#[test]
fn a_wire_that_is_refused_takes_no_other_with_it() {
    let model = |lead: &str, long: &str| {
        let src = format!(
            "{PARTS} (body screwed (shape (subtract (box-bounds -8 8 -18 10 0 20) (box-bounds -9 9 -19 -10 8 21))) (port p (at (rot-x 90) (move 0 -10 8.1)) (pins l) {lead}))
             (assembly root {TWO} (instance s screwed (at (move -20 45 40))) (instance e box2 (at (move 20 45 40)))
               (wiring loom (clearance 0.5) (wire good a/p/+ b/p/+ (h07v-k 1.5 \"red\")) (wire blocked s/p e/q/a (fep-wire 24)) (wire short a/q/a b/q/b (fep-wire 26) (length {long}))))
             (require apart (disjoint (shape-of root/loom/blocked) (box-bounds -80 80 -50 50 -30 -20)))"
        );
        let doc = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
        let laid = doc.assembly("root").unwrap().wirings[0].clone();
        (doc, laid)
    };
    let (d, w) = model("", "50");
    let said = |d: &Doc| d.asserts.iter().filter(|a| a.name.contains("/laid/")).map(|a| (a.name.clone(), a.text.clone())).collect::<Vec<_>>();
    let all = said(&d);
    assert_eq!(all.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["wiring:root/loom/laid/blocked", "wiring:root/loom/laid/short"]);
    assert!(all[0].1.contains("the part 'root/s' is in front of it") && all[0].1.contains("(lead "), "{}", all[0].1);
    assert!(all[1].1.contains("is too short"), "{}", all[1].1);
    let not_laid = |w: &crate::wiring::Wiring| w.wires.iter().filter(|x| x.refused.is_some()).count();
    assert_eq!((not_laid(&w), w.wires[0].make.size), (2, Some(crate::wiring::Size::Mm2(1.5))));
    // No answer rests on where a guess lies, nor is one given as if it were not there.
    let ctx = d.load_ctx();
    let asked: Vec<_> =
        d.asserts.iter().filter(|a| ["apart", "wiring:root/loom/bend", "wiring:root/loom/good/clear"].contains(&a.name.as_str())).map(|a| a.claim.clone()).collect();
    assert_eq!(asked.len(), 3);
    let mut view = view::ModelView::new(d, ctx);
    for claim in asked {
        let answer = claims::check(&mut view, claim, None, Default::default());
        assert!(answer.as_ref().map_or(true, |c| c.status == claims::Status::Unknown), "{:?}", answer.map(|c| c.status));
    }
    // Changed as they say, they lie, and the one that did is where it was.
    let lead = all[0].1.split("(lead ").nth(1).unwrap().split(')').next().unwrap();
    let (d, mended) = model(&format!("(lead {lead})"), "120");
    assert_eq!(said(&d), []);
    let length = |w: &crate::wiring::Wiring| w.wires.iter().find(|x| x.name == "good").unwrap().length;
    assert!((length(&w) - length(&mended)).abs() < 1e-6 && not_laid(&mended) == 0, "{} {}", length(&w), length(&mended));
}

/// One that does not lie in an assembly brought from another file is a no of the machine it is placed in.
#[test]
fn a_wire_refused_in_an_import_is_a_no_of_the_machine() {
    let dir = Scratch::new("wire-refused-in-an-import");
    let unit = r#"(import "std") (body left (shape (box-bounds -8 0 -8 8 -8 8)) (port p (at (rot-y 90)) (pins a))) (body right (shape (box-bounds 0 8 -8 8 -8 8)) (port p (at (rot-y -90)) (pins a)))
      (assembly unit (instance l left) (instance r right (at (move 100 0 0))) (wiring loom (wire one l/p r/p (fep-wire 24) (length 60))))"#;
    std::fs::write(dir.join("unit.ink"), unit).unwrap();
    std::fs::write(dir.join("half.ink"), r#"(import "std") (import "unit.ink" as u) (assembly half (instance in u.unit))"#).unwrap();
    let root = r#"(import "std") (import "half.ink" as h) (assembly root (instance a h.half) (instance b h.half (at (move 0 90 0))))"#;
    let d = Doc::load_str_in(&CORE, root, "t", &dir, &[]).unwrap();
    let asks = d.asked_of_file();
    let asked: Vec<_> = d.asserts.iter().filter(|a| asks(a) && a.name.contains("/laid/")).map(|a| (a.name.as_str(), a.text.contains("is too short"))).collect();
    assert_eq!(asked, [("wiring:h.u.unit/loom/laid/one", true)]);
}

/// One that was refused in an assembly is in no way of a wire that the assembly above lays across it.
#[test]
fn a_wire_refused_in_a_placed_assembly_is_in_no_way_above_it() {
    let src = r#"(import "std") (body left (shape (box-bounds -8 0 -8 8 -8 8)) (port p (at (rot-y 90)) (pins a))) (body right (shape (box-bounds 0 8 -8 8 -8 8)) (port p (at (rot-y -90)) (pins a)))
        (assembly unit (instance l left (at (move -50 0 0))) (instance r right (at (move 50 0 0))) (wiring loom (wire bad l/p r/p (fep-wire 24) (length 60))))
        (assembly root (instance u unit) (instance l left (at (move -50 0 0) (rot-z 90))) (instance r right (at (move 50 0 0) (rot-z 90))) (wiring loom (wire good l/p r/p (fep-wire 24))))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap();
    let refused: Vec<&str> = d.asserts.iter().map(|a| a.name.as_str()).filter(|n| n.contains("/laid/")).collect();
    assert_eq!(refused, ["wiring:unit/loom/laid/bad"]);
}

/// Where a wire that was refused will lie is not known, so nor is how it bends the wires it may yet push: of another wiring
/// here, and of the assembly it is placed in.
#[test]
fn a_refused_wire_leaves_how_all_near_it_bend_open() {
    let bend = |more: &str, of: &str| {
        let src = format!(
            "{PARTS} (body end (shape (box-bounds -8 0 -8 8 -8 8)) (port p (at (rot-y 90)) (pins a)))
             (assembly unit (instance l end) (instance r end (at (rot-z 180) (move 100 0 0))) (wiring loom (wire one l/p r/p (fep-wire 24) {more})))
             (assembly beside {TWO} (instance u unit) (wiring loom (wire good a/p/+ b/p/+ (fep-wire 24))))
             (assembly root {TWO} (instance l end (at (move 0 90 0))) (instance r end (at (rot-z 180) (move 100 90 0)))
               (wiring other (wire good a/p/+ b/p/+ (fep-wire 24))) (wiring loom (wire one l/p r/p (fep-wire 24) {more})))"
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
        let asked = d.asserts.iter().find(|a| a.name == of).unwrap_or_else(|| panic!("no {of}"));
        let (claim, text, ctx) = (asked.claim.clone(), asked.text.clone(), d.load_ctx());
        (claims::check(&mut view::ModelView::new(d, ctx), claim, None, Default::default()).map_or(claims::Status::Unknown, |c| c.status), text)
    };
    for (of, refused) in [("wiring:root/other/bend", "wire 'loom/one' lies"), ("wiring:beside/loom/bend", "wire 'u/loom/one' lies")] {
        let ((lain, said), (open, told)) = (bend("", of), bend("(length 60)", of));
        assert!(lain != claims::Status::Unknown && !said.contains("lies"), "{of}: {said}");
        assert!(open == claims::Status::Unknown && told.contains(refused), "{of}: {told}");
    }
}

/// Every number a refusal gives was tried: a wire between two ends that face each other, too near for it or too short,
/// changed by what it is told, lies.
#[test]
fn a_number_in_a_refusal_is_enough() {
    let load = |mm2: f64, apart: f64, aside: f64, length: Option<f64>| {
        let length = length.map_or(String::new(), |mm| format!("(length {mm})"));
        let src = format!(
            "(import \"std\") (body left (shape (box-bounds -8 0 -8 8 -8 8)) (port p (at (rot-y 90)) (pins a))) (body right (shape (box-bounds 0 8 -8 8 -8 8)) (port p (at (rot-y -90)) (pins a)))
             (assembly root (instance l left) (instance r right (at (move {apart} {aside} 0))) (wiring loom (wire one l/p r/p (h07v-k {mm2}) {length})))"
        );
        lies(&src).map(|_| ()).map_err(|e| format!("{} | {}", e.message, e.hint.unwrap_or_default()))
    };
    let number = |said: &str, after: &str| said.split(after).nth(1)?.split(' ').next()?.parse::<f64>().ok();
    let mut told = [0; 4];
    for (mm2, apart, aside, length) in [
        (2.5, 14., 26., None),
        (6., 19., 36., None),
        (2.5, 14.03, 0., Some(15.)),
        (1.5, 60., 30., Some(68.)),
        (1.5, 60., 30., Some(60.)),
        (2.5, 14., 26., Some(60.)),
        (1.5, 60., 0., Some(59.976)),
        (2.5, 25.025, 0., Some(24.024)),
    ] {
        let said = load(mm2, apart, aside, length).expect_err("it cannot lie");
        if let Some(by) = number(&said, "move them ") {
            told[0] += 1;
            assert_eq!(load(mm2, apart + by, aside, length), Ok(()), "{said}");
        }
        if said.contains("bring them into line") {
            told[1] += 1;
            assert_eq!(load(mm2, apart, 0., length), Ok(()), "{said}");
        }
        // (Its own length is said as it was given.)
        assert!(!said.contains("too short") || said.contains(&format!("it has {:?} mm", length.unwrap())), "{said}");
        let more = number(&said, "give it ").map(|more| length.unwrap() + more);
        for (k, long) in [number(&said, "by estimate, is "), number(&said, "make it ").or(more)].into_iter().enumerate() {
            if let Some(long) = long {
                told[2 + k] += 1;
                assert_eq!(load(mm2, apart, aside, Some(long)), Ok(()), "{said}");
            }
        }
        assert!(!said.contains("does not help"), "{said}");
    }
    assert!(told[0] >= 3 && told[2] >= 1 && told[3] >= 3, "{told:?}");
    // (In line with nothing said it is drawn straight, however short.)
    assert_eq!(load(2.5, 14.03, 0., None), Ok(()));
}

/// Two wires on one contact, and a plain frame as an end, each counted where it is.
#[test]
fn a_contact_holds_what_its_port_seats() {
    let claim = |wires: &str| {
        let (d, _) = wired(&format!("{TWO} (wiring w {wires})"));
        let Claim::Value(v, ..) = d.asserts.iter().find(|a| a.name == "wiring:root/seats").unwrap().claim else { panic!("a value") };
        d.load_value(v).unwrap()
    };
    let two = "(wire x a/p/+ b/p/+ (fep-wire 24)) (wire y a/p/+ b/screw (fep-wire 24))";
    assert_eq!(claim(two), 0.);
    // Whichever wiring they are of.
    let apart = "(wire x a/q/a b/p/+ (fep-wire 24))) (wiring v (wire y a/q/a b/p/- (fep-wire 24))";
    assert_eq!(claim(apart), -1.);
    assert_eq!(claim("(wire x a/q/a b/p/+ (fep-wire 24)) (wire y a/q/a b/p/- (fep-wire 24))"), -1.);
}

/// A port that passes on a plain frame says nothing about how many wires it can take.
#[test]
fn every_shared_contact_needs_room() {
    use claims::Status::{Fails, Holds, Unknown};
    let check = |source: &str, outlet: &str, second: &str| {
        let d = lies(&format!(
            r#"(import "std")
            (body pad (shape (box 10 10 2)) (frame p (at (move 0 0 1))))
            (assembly tab (instance pad pad) (port p (frame-of pad p)))
            (body single (shape (box 10 10 2)) (port p (at (move 0 0 1)) (pins 1) (seats 1)))
            (assembly root (instance a {source}) (instance b {outlet} (at (move -35 0 0))) (instance c {outlet} (at (move 35 0 0)))
                (wiring loom (wire w1 a/{} b/{} (fep-wire 28)) {second}))"#,
            if source == "single" { "p/1" } else { "p" },
            if outlet == "single" { "p/1" } else { "p" },
        ))
        .unwrap();
        let seat = d.asserts.iter().find(|a| a.name == "wiring:root/seats").unwrap().clone();
        let ctx = d.load_ctx();
        let status = claims::check(&mut view::ModelView::new(d, ctx), seat.claim, None, Default::default()).unwrap().status;
        (status, seat.text)
    };
    let (status, text) = check("tab", "single", "(wire w2 a/p c/p/1 (fep-wire 28))");
    assert_eq!(status, Unknown, "{text}");
    assert!(text == "root/a/pad/p has 2 connections and does not say how many it takes" && !text.contains("fullest"), "{text}");
    assert_eq!(check("single", "single", "(wire w2 a/p/1 c/p/1 (fep-wire 28))").0, Fails);
    assert_eq!(check("tab", "single", "(wire w2 a/p b/p/1 (fep-wire 28))").0, Fails);
    assert_eq!(check("tab", "pad", "(wire w2 a/p c/p (fep-wire 28))").0, Unknown);
    assert_eq!(check("tab", "pad", "").0, Holds);
}

/// A wire to a contact that a wire inside a placed assembly is on already lies beside that one, a cable's core too. Whether
/// it may go there is the port's to say, and the wires on it are named.
#[test]
fn a_wire_lies_beside_one_that_is_wired_inside_a_part() {
    let model = |port: &str, wire: &str| {
        lies(&format!(
            "{PARTS} (assembly unit {TWO} (wiring in (wire x a/{port} b/p/- (fep-wire 24))))
             (assembly root (instance u unit) (instance c box2 (at (move -20 -40 0) (rot-z 180))) (wiring out {wire}))"
        ))
        .unwrap_or_else(|e| panic!("{port}: {} {:?}", e.message, e.hint))
    };
    let cable = "(concat (vec 1.8 12 14 60 200) (vec (vec \"cores\" \"r\" \"k\") (vec \"core\" (fep-wire 24))))";
    // (The core goes round the other wire: the jacket ends the nearer for it, and 30 mm of it are still 30.)
    for (port, room, said) in [("p/+", 0., "the fullest is root/u/a/p/+"), ("q/a", -1., "root/u/a/q/a takes 1 and has root/out/")] {
        for wire in [format!("(wire y u/a/{port} c/p/+ (fep-wire 24))"), format!("(wire y {cable} (cores (r u/a/{port} c/p/+) (k u/a/p/- c/p/-)) (strip from 30))")] {
            let d = model(port, &wire);
            let a = d.asserts.iter().find(|a| a.name == "wiring:root/seats").unwrap();
            let Claim::Value(v, ..) = a.claim else { panic!("a value") };
            assert_eq!(d.load_value(v), Some(room), "{}", a.text);
            assert!(a.text.contains(said) && (room == 0. || a.text.contains("root/u/in/x")), "{}", a.text);
        }
    }
}

/// A frame an assembly writes itself, of no part in it, is an end as any other plain frame is.
#[test]
fn a_wire_ends_at_an_assembly_s_own_frame() {
    let d = lies(&format!("{PARTS} (assembly base (frame ring (at (rot-x 90) (move 40 20 10))) (instance post post)) (assembly root (instance a box2 (at (move -50 30 0))) (instance b base) (wiring w (wire pe a/p/+ b/ring (fep-wire 24))))"))
    .unwrap_or_else(|e| panic!("{e:?}"));
    let end = d.assembly("root").unwrap().wirings[0].wires[0].cores[0].ends[1].clone().unwrap();
    assert_eq!(end.to_string(), "b/ring");
}

/// Two wires of two wirings on one pin of a plug: one plug, and one crimp that takes both.
#[test]
fn a_plug_has_one_crimp_on_each_pin_that_is_wired() {
    let (d, _) = wired(
        "(instance s socket (at (move -50 0 0))) (instance b box2 (at (move 50 30 0))) (wiring v (wire x s/s/+ b/p/+ (fep-wire 24))) (wiring w (wire y s/s/+ b/p/- (fep-wire 24)))",
    );
    let made = |of: &str| d.assembly(of).unwrap().instances.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
    assert_eq!((made("root/v"), made("root/w")), (vec!["s.s-plug".to_string(), "s.s-plug.+-crimp".into(), "x".into()], vec!["y".to_string()]));
    let Claim::Value(room, ..) = d.asserts.iter().find(|a| a.name == "wiring:root/seats").unwrap().claim else { panic!("a value") };
    assert_eq!(d.load_value(room), Some(0.));
    // Where a crimp goes there is one of them, however many wires the plug would seat.
    let two =
        load("(wiring v (wire x b/p/+ s/s/+ (fep-wire 24)) (wire y b/p/- s/s/+ (fep-wire 24))) (instance s socket1 (at (move -50 0 0))) (instance b box2 (at (move 50 30 0)))")
            .unwrap();
    let Claim::Value(room, ..) = two.asserts.iter().find(|a| a.name == "wiring:root/seats").unwrap().claim else { panic!("a value") };
    assert_eq!(two.load_value(room), Some(-1.));
    // A stripped core is what its crimp is round, and its jacket is not.
    let cable = "(concat (vec 1.8 12 14 60 200) (vec (vec \"cores\" \"r\" \"k\") (vec \"core\" (fep-wire 24))))";
    let (d, _) = wired(&format!(
        "(instance s socket (at (move -50 0 0))) (instance b box2 (at (move 50 30 0))) (wiring v (wire x {cable} (cores (r b/p/+ s/s/+) (k b/p/- s/s/-)) (strip to 30)))"
    ));
    let round: Vec<&str> = d.assembly("root").unwrap().relations.iter().map(|r| r.b.as_str()).filter(|b| b.contains("/x")).collect();
    assert_eq!(round, ["v/x.r-to", "v/x.k-to"]);
    // Each goes into the crimp and the plug there, and keeps clear of all else.
    let (d, _) = wired("(instance s socket (at (move -50 0 0))) (instance b box2 (at (move 50 30 0))) (wiring v (clearance 0.4) (wire x s/s/+ b/p/+ (fep-wire 24)))");
    let claim = d.asserts.iter().find(|a| a.name == "wiring:root/v/x/clear").unwrap().claim.clone();
    let ctx = d.ctx(&[], 0.).unwrap();
    assert_eq!(claims::check(&mut view::ModelView::new(d, ctx), claim, None, Default::default()).unwrap().status, claims::Status::Holds);
}

/// A plug says where its wires leave, behind its pins: turned round on its socket, it is no fit.
#[test]
fn a_plug_put_on_the_wrong_way_round_is_seen() {
    let value = |mate: &str| {
        let src = PARTS.replace("(frame mate (at (rot-x 90)))", mate);
        let src = format!("{src} (assembly root (instance s socket (at (move -50 0 0))) (instance a box2 (at (move 40 30 0))) (wiring w (wire x s/s/+ a/p/+ (fep-wire 24))))");
        let d = lies(&src).unwrap_or_else(|e| panic!("{e:?}"));
        let Claim::Value(v, ..) = d.asserts.iter().find(|a| a.name == "wiring:root/w/mates/s/s").unwrap().claim else { panic!("a value") };
        d.load_value(v).unwrap()
    };
    assert!(value("(frame mate (at (rot-x 90)))") > 0.);
    assert!(value("(frame mate (at (rot-z 180) (rot-x 90)))") < 0.);
    // A face of its own that calls its pins otherwise is measured, where they stand.
    assert!(value("(port mate (at (rot-x 90)) (pins 1 2) (pitch 6))") > 0.);
    assert!(value("(port mate (at (rot-x 90)) (pins 1 2) (pitch 20))") < 0.);
    // What is joined is what the wire ends on, and no contact that is only the face's.
    let src = PARTS.replace("(frame mate (at (rot-x 90)))", "(port mate (at (rot-x 90)) (pins 1 2) (pitch 6))");
    let d = lies(&format!("{src} (assembly root (instance s socket) (instance a box2 (at (move 90 30 0))) (wiring w (wire x s/s/+ a/p/+ (fep-wire 24))))")).unwrap();
    let w = d.assembly("root").unwrap().wirings[0].clone();
    assert_eq!((w.mates[0][1].at.as_str(), &w.mates[0][1]), ("wires/+", w.wires[0].cores[0].ends[0].as_ref().unwrap()));
}

const HOUSED: &str = r##"
    (body housing (shape (box-bounds -6 6 -2 4 0 6)) (attr material "brass") (frame mate (at (rot-x 180))) (port wires (at (move 0 -0.5 6)) (pins 1 2 3 4) (pitch 2.5) (lead 2)))
    (body lug (shape (box-bounds -3 3 -1.5 1.5 0 8)) (attr material "brass") (frame mate (at (rot-x 180))) (port wire (at (rot-z 90) (move 0 0 8)) (lead 2)))
    (body pair (shape (box-bounds -3 3 -1.5 1.5 0 9)) (attr material "brass") (frame mate (at (rot-x 180))) (port wire (at (rot-z 90) (move 0 0 9)) (lead 2)))
    (body board (shape (box-bounds -30 30 -6 6 -2 0)) (attr material "brass") (port motor (at) (pins A1 A2 B2 B1) (pitch 2.5) (mates housing)) (port power (at (move 20 0 0)) (pins + -) (pitch 6) (mates lug)))
    (body coil (shape (box-bounds -8 8 -4 4 0 20)) (port leads (at (rot-x 90) (move 0 -4 10)) (pins a b) (pitch 6) (lead 2) (leads (fep-wire 26) 300mm "red" "#112233")))"##;

fn housed(clauses: &str) -> R<Doc> {
    lies(&format!(
        "{PARTS} {HOUSED} (assembly root (instance o board) (instance a box2 (at (rot-z 180) (move 0 -80 0))) (instance c coil (at (move 0 60 0))) (wiring w {clauses}))"
    ))
}

/// A wire is asked of the contact it ends in: the crimp on it, or the pin itself. Two in one crimp go in together, and what the
/// maker prints by gauge and by area is one range.
#[test]
fn a_wire_fits_the_contact_it_ends_in() {
    let fits = |lug: &str, clauses: &str| {
        let src = format!(
            "{PARTS} {} (assembly root (instance o board) (instance a box2 (at (rot-z 180) (move 0 -80 0))) (instance c coil (at (move 0 60 0))) (wiring w {clauses}))",
            HOUSED.replacen("(lead 2)))\n    (body pair", &format!("(lead 2) {lug}))\n    (body pair"), 1)
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).map_err(|e| e.message)?;
        Ok::<_, String>(fit(&d))
    };
    let x = |make: &str| format!("(wire x o/power/+ a/p/+ ({make}))");
    let mm2 = |area: f64| format!("vec 0.5 5 2 1 2 \"hookup\" (vec \"mm2\" {area})");
    assert_eq!(fits("", &x("fep-wire 24")), Ok(None));
    // 24 AWG is 0.205 mm2, 22 AWG 0.326.
    for (takes, wire, said) in [
        // In the wire's own unit, by what is printed.
        ("(awg 28 24)", "fep-wire 24", "yes"),
        ("(awg 28 24)", "fep-wire 22", "no"),
        ("(mm2 0.14 4) (awg 24 12)", "fep-wire 26", "no"),
        ("(mm2 0.25 0.5) (awg 24 20)", "fep-wire 24", "yes"),
        ("(mm2 0.1 0.3) (awg 28 22)", &mm2(0.34), "no"),
        // In the other, where that is all there is: within a gauge of a limit, rounding decides.
        ("(mm2 0.2 0.5)", "fep-wire 24", "yes"),
        ("(mm2 0.05 0.2)", "fep-wire 24", "not settled"),
        ("(mm2 0.05 0.2)", "fep-wire 22", "no"),
        ("(awg 28 22)", &mm2(0.3), "yes"),
        ("(awg 28 22)", &mm2(0.34), "not settled"),
        ("(awg 28 22)", &mm2(0.5), "no"),
        // The wire must fit a single contact, not one contact's barrel and another's insulation support.
        ("(contact (awg 30 24) (over 0.8mm 1.5mm)) (contact (awg 32 28) (over 0.5mm 0.9mm))", "stranded-wire 7 0.08 1.4 30 1.4 3 32 \"PVC\"", "no"),
        ("(contact (awg 30 24) (over 0.8mm 1.5mm)) (contact (awg 32 28) (over 0.5mm 0.9mm))", "stranded-wire 7 0.08 0.8 30 1.4 3 32 \"PVC\"", "yes"),
        // Each kind of conductor its own.
        ("(mm2 0.2 4) (mm2 0.14 4)", &mm2(0.15), "not settled"),
        ("(mm2 0.2 4) (mm2 0.14 4)", &mm2(0.25), "yes"),
        ("(mm2 0.2 4) (mm2 0.14 4)", &mm2(0.1), "no"),
        // The thickest alone: past it is a no, and a thinner one nobody says.
        ("(mm2 6) (awg 22)", "fep-wire 20", "no"),
        ("(mm2 6) (awg 22)", "fep-wire 22", "yes"),
        ("(mm2 6) (awg 22)", "fep-wire 24", "not settled"),
        ("(mm2 0.5)", &mm2(0.5), "yes"),
        ("(mm2 0.5)", &mm2(0.34), "not settled"),
        ("(mm2 0.5)", &mm2(0.75), "no"),
        ("(awg 28 24) (over 1.2mm)", "pvc-wire 24", "no"),
        ("(awg 28 24) (over 3mm)", "pvc-wire 24", "yes"),
        ("(awg 28 24) (over 2.9mm 4.3mm)", "pvc-wire 24", "no"),
    ] {
        let (is, text) = fits(&format!("(takes-wire {takes})"), &x(wire)).unwrap().unwrap();
        assert_eq!(is, said, "{takes}, {wire}: {text}");
        assert!(text.contains("root/w/x in it") && text.contains("checked wire sizes at 1 contact (1 without limits)"), "{text}");
        assert_eq!(text.contains("Not settled: "), said == "not settled", "{text}");
        assert_eq!(text.contains("wire does not fit"), said == "no", "{text}");
        assert_eq!(text.contains("nearest its limits"), said == "yes", "{text}");
    }
    let (_, text) = fits("(takes-wire (mm2 6))", &x("fep-wire 24")).unwrap().unwrap();
    assert!(text.contains("takes 6 mm2 at most") && text.contains("Not settled: the maker gives no thinnest"), "{text}");
    // Two in one crimp are taken together; what they are over their insulation then, no one says.
    let two = |a: &str, b: &str| format!("(wire x o/power/+ a/p/+ ({a}) (end from lug (ways 2))) (wire y o/power/+ a/p/- ({b}) (end from lug (ways 2)))");
    let both = |takes: &str, a: &str, b: &str| fits(&format!("(takes-wire {takes})"), &two(a, b)).unwrap().unwrap();
    let (is, text) = both("(awg 28 24)", "fep-wire 24", "fep-wire 24");
    assert!(is == "no" && text.contains("root/w/x and root/w/y in it, 0.409 mm2 where it takes 28 to 24 AWG"), "{text}");
    assert_eq!(both("(awg 24 20)", "fep-wire 26", "fep-wire 26").0, "yes");
    assert_eq!(both("(mm2 0.1 0.39) (awg 28 22)", "fep-wire 24", &mm2(0.2)).0, "no", "past both");
    assert_eq!(both("(awg 24 20) (over 1.9mm)", "fep-wire 24", "fep-wire 24").0, "not settled");
    let plain = "(vec 0.5 5 2 1 2 \"hookup\")";
    assert!(fits("(takes-wire (awg 28 24))", &format!("(wire x o/power/+ a/p/+ {plain})")).unwrap_err().contains("does not say its conductor"));
    for wrong in ["(awg 24 28)", "(over 1mm)", "0.2mm2 0.5mm2"] {
        assert!(fits(&format!("(takes-wire {wrong})"), &x("fep-wire 24")).unwrap_err().contains("from the least to the most"), "{wrong}");
    }
}

/// Two wires on one pin that seats two are each held to what it takes alone; and a core whose own size its cable does not
/// say is not taken for its jacket.
#[test]
fn a_wire_on_a_pin_is_held_to_its_own_size() {
    let fits = |takes: &str, clauses: &str| {
        let rated = PARTS.replacen("(pins + -) (pitch 6) (lead 3) (seats 2))", &format!("(pins + -) (pitch 6) (lead 3) (seats 2) (takes-wire {takes}))"), 1);
        let src = format!("{rated} (assembly root (instance o box2) (instance a box2 (at (rot-z 180) (move 0 -80 0))) (wiring w {clauses}))");
        fit(&Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"))).unwrap().0
    };
    let two = |awg: u32| format!("(wire x o/p/+ a/p/+ (fep-wire {awg})) (wire y o/p/+ a/p/- (fep-wire {awg}))");
    assert_eq!([fits("(awg 28 24)", &two(24)), fits("(awg 24 22)", &two(26))], ["yes", "no"]);
    let cable = |core: &str| format!("(wire x (vec 1.8 12 14 60 200 24 \"cable\" {core} (vec \"cores\" \"r\" \"k\")) (cores (r o/p/+ a/p/+) (k o/p/- a/p/-)))");
    assert_eq!(["", "(vec \"core\" (fep-wire 24))"].map(|core| fits("(awg 28 24) (over 1.6mm)", &cable(core))), ["not settled", "yes"]);
}

/// Whether every wire fits, and what the claim says.
fn fit(d: &Doc) -> Option<(&'static str, String)> {
    let c = d.asserts.iter().find(|a| a.name == "wiring:root/fits")?;
    let Claim::Value(v, ..) = c.claim else { panic!("a value") };
    let room = d.g.real_value(v).unwrap().band;
    Some((
        if room.lo >= 0. {
            "yes"
        } else if room.hi < 0. {
            "no"
        } else {
            "not settled"
        },
        c.text.clone(),
    ))
}

fn claimed(d: &Doc, name: &str) -> f64 {
    let Claim::Value(v, ..) = d.asserts.iter().find(|a| a.name == name).unwrap_or_else(|| panic!("no {name}")).claim else { panic!("a value") };
    d.load_value(v).unwrap()
}

/// A housing may say of each of its contacts what that takes, and list them as parts too: the two agree, and one contact takes a wire whole.
#[test]
fn a_housing_says_what_each_of_its_contacts_takes() {
    let part = |name: &str, takes: &str| {
        format!(
            "(body {name} (shape (subtract (box-bounds -0.9 0.9 -0.9 0.9 -2.5 0.5) (extrude-z (circle-2d 0.3) 0 1))) (attr material \"brass\") (port wire (at) (takes-wire {takes})))"
        )
    };
    let (thick, thin) = ("(awg 30 24) (over 0.8mm 1.5mm)", "(awg 32 28) (over 0.5mm 0.9mm)");
    let says = format!("(takes-wire (contact {thick}) (contact {thin}))");
    let run = |port: &str, make: &str| {
        let src = format!(
            "{PARTS} {} {} (body hull (shape (box-bounds -5 5 0 4 -3 3)) (attr material \"nylon\") (port wires (at (rot-x -90) (move 0 4 0)) (pins + -) (pitch 6) (lead 2) {port}))
             (assembly root (instance h hull (at (move -50 0 0))) (instance b box2 (at (move 50 30 0))) (instance c box2 (at (move 90 30 0))) (wiring w (wire x h/wires/+ b/p/+ ({make}))))",
            part("thick", thick),
            part("thin", thin)
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{port} {make}: {}", e.message));
        let crimps: Vec<String> = d.assembly("root/w").unwrap().instances.iter().filter(|i| i.name.ends_with("-crimp")).map(|i| i.child.clone()).collect();
        (crimps, fit(&d).map(|f| f.0))
    };
    let list = "(crimp thick thin (all))";
    for (make, crimp, fits) in [
        ("stranded-wire 7 0.08 1.4 30 1.4 3 26 \"PVC\"", vec!["thick"], "yes"),
        ("stranded-wire 7 0.08 0.6 30 1.4 3 32 \"PVC\"", vec!["thin"], "yes"),
        // The copper of the thin one, and the insulation of the thick one.
        ("stranded-wire 7 0.08 1.4 30 1.4 3 32 \"PVC\"", vec![], "no"),
    ] {
        let crimp: Vec<String> = crimp.into_iter().map(String::from).collect();
        assert_eq!(run(&says, make), (vec![], Some(fits)), "{make}");
        assert_eq!(run(list, make), (crimp.clone(), Some(fits)), "{make}");
        assert_eq!(run(&format!("{says} {list}"), make), (crimp, Some(fits)), "{make}");
    }
    // With a wire of no size said in the same way: too thick for each contact stays a no, and too thin for them may yet be made up.
    for (known, fits) in [("14", Some("no")), ("22", Some("no")), ("34", None), ("26", None)] {
        let both = format!("stranded-wire 7 0.08 1.4 30 1.4 3 {known} \"PVC\")) (wire y h/wires/+ b/p/- (vec 0.3 5 2 1 2 \"hookup\"");
        assert_eq!(run(&format!("{says} {list}"), &both).1, fits, "{known}");
    }
}

/// The contact is picked on the housing's own way, however deep the assembly that passes it on: its port, or one pin of it as a port.
/// Wires that come to it by different names share the one that takes them together.
#[test]
fn a_crimp_is_picked_on_a_way_that_is_passed_on() {
    let run = |a: &str, wires: &str| {
        let src = format!(
            r#"{PARTS}
            (body coarse (shape (subtract (box-bounds -0.9 0.9 -0.9 0.9 -2.5 0.5) (extrude-z (circle-2d 0.3) 0 1))) (attr material "brass") (port wire (at) (takes-wire (awg 24 20))))
            (body fine (shape (subtract (box-bounds -0.9 0.9 -0.9 0.9 -2.5 0.5) (extrude-z (circle-2d 0.3) 0 1))) (attr material "brass") (port wire (at) (takes-wire (awg 30 24))))
            (body hull (shape (box-bounds -5 5 0 4 -3 3)) (attr material "nylon")
                (port wires (at (rot-x -90) (move 0 4 0)) (pins + -) (pitch 6) (lead 2) (crimp fine coarse (ways 2) (all))))
            (assembly ports (instance h hull) (port q (frame-of h wires)))
            (assembly pin (instance h hull) (port q (frame-of h wires/+)))
            (assembly deep (instance d pin) (port r (frame-of d q)))
            (assembly root (instance a {a} (at (move -50 0 0))) (instance b box2 (at (move 50 30 0))) (instance c box2 (at (move 90 30 0))) (wiring w {wires}))"#
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{a} {wires}: {}", e.message));
        let crimps: Vec<String> = d.assembly("root/w").unwrap().instances.iter().filter(|i| i.name.ends_with("-crimp")).map(|i| i.child.clone()).collect();
        let ends: Vec<_> = d.wire_ends("root").into_iter().filter(|e| e.part.starts_with("root/a")).map(|e| (e.part, e.at, e.picked)).collect();
        (crimps, ends, fit(&d).map(|f| f.0))
    };
    for (a, end, part) in [("hull", "a/wires/+", "root/a"), ("ports", "a/q/+", "root/a/h"), ("pin", "a/q", "root/a/h"), ("deep", "a/r", "root/a/d/h")] {
        let way = |picked| (part.to_string(), "wires/+".to_string(), picked);
        let one = |make: &str| run(a, &format!("(wire x {end} b/p/+ ({make}))"));
        assert_eq!(one("fep-wire 28"), (vec!["fine".into()], vec![way(true)], Some("yes")), "{a} {end}");
        assert_eq!(one("fep-wire 22"), (vec!["coarse".into()], vec![way(true)], Some("yes")), "{a} {end}");
        // None of the maker's list takes it: none is drawn, and it is a no.
        assert_eq!(one("fep-wire 14"), (vec![], vec![way(false)], Some("no")), "{a} {end}");
    }
    // Each wire alone would have the fine one; the two together are too much copper for it.
    let two = run("deep", "(wire x a/d/q b/p/+ (fep-wire 26)) (wire y a/r c/p/+ (fep-wire 26))");
    let way = || ("root/a/d/h".to_string(), "wires/+".to_string(), true);
    assert_eq!(two, (vec!["coarse".into()], vec![way(), way()], Some("yes")));
}

/// A housing says which contacts go in it, and the wires in a way pick the one there, placed by hand or put on by its socket: by
/// their size together. Where they settle none, none is drawn, and it is a no only where the maker has no other.
#[test]
fn a_wire_picks_its_crimp() {
    let contact = |name: &str, takes: &str| {
        format!("(body {name} (shape (subtract (box-bounds -0.9 0.9 -0.9 0.9 -2.5 0.5) (extrude-z (circle-2d 0.3) 0 1))) (attr material \"brass\") (port wire (at) {takes}))")
    };
    let parts =
        [contact("coarse", "(takes-wire (awg 24 20))"), contact("fine", "(takes-wire (awg 30 24))"), contact("silent", ""), contact("lug", "(takes-wire (awg 16 10))")].join(" ");
    // On the ways of a housing that stands there, and of one that its socket puts on: the crimps, whether each end is on metal, and the fit.
    let asked = |list: &str, socket: &str, wires: &str, on: &str| {
        let src = format!(
            "{PARTS} {parts}
             (body hull (shape (box-bounds -5 5 0 4 -3 3)) (attr material \"nylon\") (frame mate (at (rot-x 90))) (port wires (at (rot-x -90) (move 0 4 0)) (pins + -) (pitch 6) (lead 2) (crimp {list})))
             (body jack (shape (box-bounds -8 8 -4 0 0 12)) (attr material \"brass\") (port s (at (rot-x -90) (move 0 0 6)) (pins + -) (pitch 6) (mates hull {socket})))
             (assembly root (instance h {on} (at (move -50 0 0))) (instance b box2 (at (move 50 30 0))) (instance c box2 (at (move 90 30 0))) (wiring w {}))",
            wires.replace("H/", if on == "hull" { "h/wires/" } else { "h/s/" })
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).map_err(|e| e.message)?;
        let crimps: Vec<String> = d.assembly("root/w").unwrap().instances.iter().filter(|i| i.name.ends_with("-crimp")).map(|i| i.child.clone()).collect();
        let claim = d.asserts.iter().find(|a| a.name == "wiring:root/w/ends").unwrap().clone();
        let (fits, ctx) = (fit(&d), d.load_ctx());
        let ends = claims::check(&mut view::ModelView::new(d, ctx), claim.claim, None, Default::default()).unwrap().status;
        Ok::<_, String>((crimps, ends == claims::Status::Holds, claim.text, fits))
    };
    let one = |make: &str, more: &str| format!("(wire x H/+ b/p/+ ({make}) {more})");
    let two = |make: &str, more: &str| format!("(wire x H/+ b/p/+ ({make}) {more}) (wire y H/+ c/p/+ ({make}) {more})");
    let both = "coarse fine (ways 2)";
    for (list, socket, wires, crimps, fits) in [
        // Thin and thick; where both take it, the first; and by the two of them together where two share one.
        ("coarse fine", "", one("fep-wire 28", ""), vec!["fine"], Some("yes")),
        ("coarse fine", "", one("fep-wire 22", ""), vec!["coarse"], Some("yes")),
        ("coarse fine", "", one("fep-wire 24", ""), vec!["coarse"], Some("yes")),
        ("fine coarse", "", one("fep-wire 24", ""), vec!["fine"], Some("yes")),
        (both, "", two("fep-wire 26", ""), vec!["coarse"], Some("yes")),
        // One that does not say its size settles none, nor does a contact that does not say its wires.
        ("coarse fine", "", one("vec 0.5 5 2 1 2 \"hookup\"", ""), vec![], None),
        ("silent", "", one("fep-wire 24", ""), vec![], None),
        // (Nor with one beside it that alone is too thin for each.)
        ("coarse fine (ways 2) (all)", "", format!("{} (wire y H/+ c/p/+ (vec 0.5 5 2 1 2 \"hookup\"))", one("vec 0.25 5 2 1 2 32 \"hookup\"", "")), vec![], None),
        // Too thick for each: a no where the maker has no other.
        ("coarse fine", "", one("fep-wire 14", ""), vec![], None),
        ("coarse fine (all)", "", one("fep-wire 14", ""), vec![], Some("no")),
        // Named on the wire, that one is it, whether it takes the wire or not.
        ("coarse fine", "", one("fep-wire 28", "(end from coarse)"), vec!["coarse"], Some("no")),
        ("silent coarse", "", one("fep-wire 24", "(end from silent)"), vec!["silent"], None),
        ("coarse fine", "", two("fep-wire 26", "(end from coarse (ways 2))"), vec!["coarse"], Some("yes")),
        // It takes as many as its housing says, or as one of the wires in it does; and one that the list has not, where that may be short.
        (both, "", two("fep-wire 26", "(end from coarse)"), vec!["coarse"], Some("yes")),
        ("coarse fine", "", format!("{} (wire y H/+ c/p/+ (fep-wire 26))", one("fep-wire 26", "(end from coarse (ways 2))")), vec!["coarse"], Some("yes")),
        ("coarse", "", one("fep-wire 28", "(end from fine)"), vec!["fine"], Some("yes")),
        // Named by the socket too; and of what that lists the wire picks.
        ("coarse fine", "(crimp coarse)", one("fep-wire 28", ""), vec!["coarse"], Some("no")),
        ("coarse", "(crimp coarse fine)", one("fep-wire 28", ""), vec!["fine"], Some("yes")),
        ("coarse fine", "(crimp coarse)", one("fep-wire 28", "(end from fine)"), vec!["fine"], Some("yes")),
    ] {
        for on in ["hull", "jack"].into_iter().skip(usize::from(!socket.is_empty())) {
            let case = format!("{list} | {socket} | {wires} | {on}");
            let (found, ends, said, fit) = asked(list, socket, &wires, on).unwrap_or_else(|e| panic!("{case}: {e}"));
            assert_eq!(
                (&found[..], ends, fit.as_ref().map(|f| f.0)),
                (&crimps.iter().map(|c| c.to_string()).collect::<Vec<_>>()[..], !crimps.is_empty(), fits),
                "{case}: {said} {fit:?}"
            );
            assert_eq!(said.contains("name the contact, (end from|to PART), one of"), crimps.is_empty(), "{case}: {said}");
        }
    }
    // One that the design places there itself, on the pin or with its own port on it, however deep, is the contact: no second is drawn.
    for by in ["(instance k fine (frame-of h wires/+))", "(instance k coarse (at (rot-x -90) (move -53 4 0)))", "(instance deep held)"] {
        let src = format!(
            "{PARTS} {parts} (body hull (shape (box-bounds -5 5 0 4 -3 3)) (attr material \"nylon\") (port wires (at (rot-x -90) (move 0 4 0)) (pins + -) (pitch 6) (lead 2) (crimp coarse fine)))
             (assembly held (instance k fine (at (rot-x -90) (move -53 4 0))))
             (assembly root (instance h hull (at (move -50 0 0))) {by} (instance b box2 (at (move 50 30 0))) (wiring w (wire x h/wires/+ b/p/+ (fep-wire 28)) (wire y h/wires/- b/p/- (fep-wire 28))))"
        );
        let d = lies(&src).unwrap_or_else(|e| panic!("{by}: {}", e.message));
        let drawn: Vec<&str> = d.assembly("root/w").unwrap().instances.iter().map(|i| i.name.as_str()).filter(|n| n.ends_with("-crimp")).collect();
        assert_eq!(drawn, ["h.wires.--crimp"], "{by}");
        let claim = d.asserts.iter().find(|a| a.name == "wiring:root/w/ends").unwrap().clone();
        let on: Vec<Option<String>> = d.wire_ends("root").into_iter().filter(|e| e.part == "root/h").map(|e| e.crimp).collect();
        assert_eq!(on, [Some(if by.contains("deep") { "root/deep/k" } else { "root/k" }.to_string()), Some("root/w/h.wires.--crimp".into())], "{by}");
        let ctx = d.load_ctx();
        assert_eq!(claims::check(&mut view::ModelView::new(d, ctx), claim.claim, None, Default::default()).unwrap().status, claims::Status::Holds, "{by}: {}", claim.text);
    }
    // So is one that is an assembly, and one that the housing does not list. What stands in the way but not on its pin settles nothing,
    // and no second is drawn over it; what stands elsewhere on the housing is no contact of it.
    let hull = |list: &str| {
        format!(
            "(body hull (shape (box-bounds -5 5 0 4 -3 3)) (attr material \"nylon\") (frame terminal-1 (at (rot-x -90) (move -3 3 0.25))) (frame earth (at (rot-x -90) (move 25 4 0)))
           (port wires (at (rot-x -90) (move 0 4 0)) (pins + -) (pitch 6) (lead 2) {list}))"
        )
    };
    let set = |list: &str, by: &str, wires: &str| {
        let src = format!(
            "{PARTS} {parts} (assembly held (instance k fine) (port wire (frame-of k wire))) {} 
             (assembly root (instance h hull (at (move -50 0 0))) {by} (instance b box2 (at (move 50 30 0))) (instance c box2 (at (move 90 30 0))) (wiring w {wires}))",
            hull(list)
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).map_err(|e| format!("{}; {}", e.message, e.hint.unwrap_or_default()))?;
        Ok::<_, String>((d.wire_ends("root").into_iter().filter(|e| e.part == "root/h").map(|e| e.crimp).collect::<Vec<_>>(), fit(&d).map(|f| f.0)))
    };
    let thin = "(wire x h/wires/+ b/p/+ (fep-wire 28))";
    let k = |fits| Ok((vec![Some("root/k".to_string())], fits));
    for by in ["(frame-of h terminal-1)", "(at (rot-x -90) (move -53 3.7 0))", "(at (rot-x -90) (move -53 2 0))"] {
        for part in ["coarse", "fine"] {
            assert_eq!(set("(crimp coarse fine)", &format!("(instance k {part} {by})"), thin), Ok((vec![None], None)), "{part} {by}");
        }
        let said = set("(crimp coarse (all))", &format!("(instance k fine {by})"), thin).unwrap_err();
        assert!(said.contains("'h/wires/+' has fine in it, and takes only coarse"), "{said}");
    }
    let picks = Ok((vec![Some("root/w/h.wires.+-crimp".to_string())], Some("yes")));
    assert_eq!(set("(crimp coarse fine)", "(instance k lug (frame-of h earth))", thin), picks);
    let said = set("(crimp coarse fine)", "(instance k fine (frame-of h wires/+)) (instance deep coarse (frame-of h terminal-1))", thin).unwrap_err();
    assert!(said.contains("'h/wires/+' has two contacts placed in it") && said.contains("'k'") && said.contains("'deep'"), "{said}");
    // Where its maker has no other, no other goes in: placed on the pin, by its frame or by numbers, or named on the wire.
    let named = "(wire x h/wires/+ b/p/+ (fep-wire 28) (end from fine))";
    for (by, wires) in [("(instance k fine (frame-of h wires/+))", thin), ("(instance k fine (at (rot-x -90) (move -53 4 0)))", thin), ("", named)] {
        let said = set("(crimp coarse (all))", by, wires).unwrap_err();
        assert!(said.contains("'h/wires/+' has fine in it, and takes only coarse"), "{by}: {said}");
    }
    // A limit of the housing that nothing settles stays open, whatever the contact takes.
    let core = "(wire x (concat (fep-wire 24) (vec (vec \"cores\" \"1\" \"2\"))) (cores (1 h/wires/+ b/p/+) (2 h/wires/- b/p/-)))";
    assert_eq!(set("(takes-wire (awg 30 20) (over 0.6mm)) (crimp fine)", "", core).map(|x| x.1), Ok(Some("not settled")));
    assert_eq!(set("(crimp held)", "(instance k held (frame-of h wires/+))", thin), k(Some("yes")));
    assert_eq!(set("(crimp coarse)", "(instance k fine (frame-of h wires/+))", thin), k(Some("yes")));
    assert_eq!(set("(takes-wire (awg 24 20)) (crimp coarse)", "(instance k fine (frame-of h wires/+))", thin), k(Some("no")));
    assert_eq!(set("(takes-wire (awg 26 20)) (crimp coarse)", "", thin), Ok((vec![None], Some("no"))));
    let said = set("(crimp coarse fine)", "(instance k fine (frame-of h wires/+))", "(wire x h/wires/+ b/p/+ (fep-wire 28) (end from coarse))").unwrap_err();
    assert!(said.contains("'h/wires/+' has 'k' placed in it, fine, and this puts coarse there"), "{said}");
    // A tube has no conductor to crimp.
    assert_eq!(set("(crimp coarse)", "", "(wire x h/wires/+ b/p/+ (concat (vec 1.5 15 10 2 4 \"tube\") (vec (vec \"cores\"))))"), Ok((vec![], None)));
    // The contact in a way is worked out by the one assembly that wires it, however often that is placed. A second that puts a wire or
    // a contact there is told of both places.
    let twice = |more: &str| {
        let src = format!("{PARTS} {parts} {} (assembly sub (instance a hull) (instance b box2 (at (move 100 30 0))) (port q (frame-of a wires)) (wiring lead (wire x a/wires/+ b/p/+ (fep-wire 28))))
             (assembly root (instance s sub) (instance t sub (at (move 0 90 0))) (instance c box2 (at (move 100 -60 0))) {more})", hull("(crimp coarse fine)"));
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[])
            .map(|d| d.wire_ends("root").iter().filter_map(|e| e.crimp.clone()).collect::<Vec<_>>())
            .map_err(|e| format!("{}; {}", e.message, e.hint.unwrap_or_default()))
    };
    let both_drawn = ["root/s/lead/a.wires.+-crimp", "root/t/lead/a.wires.+-crimp"].map(String::from).to_vec();
    assert_eq!(twice(""), Ok(both_drawn.clone()));
    // (The way beside it is free.)
    assert_eq!(twice("(wiring w (wire y s/q/- c/p/- (fep-wire 28)))").map(|all| all.len()), Ok(3));
    let said = twice("(wiring w (wire y s/q/+ c/p/+ (fep-wire 28)))").unwrap_err();
    assert!(said.contains("'s/a/wires/+' is wired here and in 's' ((wiring lead ...), t:") && said.contains("write both wires in one (wiring ...)"), "{said}");
    let said = twice("(instance k fine (frame-of s/a wires/+))").unwrap_err();
    assert!(said.contains("'k' is placed in 's/a/wires/+', whose contact 's' works out ((wiring lead ...), t:"), "{said}");
    // Nor by its socket: one that this names, one of those it lists, and one that the wire names beside it.
    for (socket, more) in [("(crimp fine)", ""), ("(crimp fine silent)", ""), ("(crimp coarse)", "(end from fine)"), ("", "(end from fine)")] {
        let said = asked("coarse (all)", socket, &one("fep-wire 28", more), "jack").unwrap_err();
        assert!(said.contains("has fine in it, and takes only coarse"), "{socket} {more}: {said}");
    }
    // Two that share a way name the same.
    let said = asked(both, "", &format!("{} {}", one("fep-wire 26", "(end from coarse)"), "(wire y H/+ c/p/+ (fep-wire 26) (end from fine))"), "hull").unwrap_err();
    assert!(said.contains("'h/wires/+' has coarse on it by one of its wires, and fine by this"), "{said}");
}

/// A housing numbers its ways, a board names its pins: each way is the pin it stands on, and the housing is set by them.
#[test]
fn a_plug_goes_on_by_where_its_contacts_are() {
    let d = housed("(part board o) (wire x board/motor/B2 a/p/+ (fep-wire 24))").unwrap_or_else(|e| panic!("{e:?}"));
    let w = d.assembly("root").unwrap().wirings[0].clone();
    assert_eq!(w.wires[0].cores[0].ends[0].as_ref().unwrap().to_string(), "w/o.motor-plug/wires/3");
    assert_eq!(w.mates.iter().map(|m| m[1].at.as_str()).collect::<Vec<_>>(), ["wires/1", "wires/2", "wires/3", "wires/4"]);
    let plug = d.assembly("root/w").unwrap().instances.iter().find(|i| i.name == "o.motor-plug").unwrap().at.t.map(|n| d.g.as_const(n).unwrap());
    assert!((plug[1] - 0.5).abs() < 1e-9 && plug[0].abs() < 1e-9, "its contacts are 0.5 mm off its middle: {plug:?}");
    assert!(claimed(&d, "wiring:root/w/mates/o/motor") > 0.);
}

/// A housing may say both its sides: the one that faces as its `mate` does meets the socket, in the maker's order, and the
/// wires go in at the other.
#[test]
fn a_housing_of_two_sides_meets_by_the_one_that_faces_the_socket() {
    let two = "(port wires (at (move 0 -0.5 6)) (pins 1 2 3 4) (pitch 2.5) (lead 2))";
    let both = "(port wires (axes (origin 0 -0.5 6) (x -1 0 0) (z 0 0 1)) (pins 1 2 3 4) (pitch 2.5) (lead 2)) (port pins (axes (origin 0 -0.5 0) (x -1 0 0) (z 0 0 -1)) (pins 1 2 3 4) (pitch 2.5))";
    assert!(HOUSED.contains(two));
    let src = format!(
        "{PARTS} {} (assembly root (instance o board) (instance a box2 (at (rot-z 180) (move 0 -80 0))) (wiring w (wire x o/motor/A1 a/p/+ (fep-wire 24))))",
        HOUSED.replace(two, both)
    );
    let d = lies(&src).unwrap_or_else(|e| panic!("{e:?}"));
    let w = d.assembly("root").unwrap().wirings[0].clone();
    // Its way 1 is at +x, where the socket's last pin is.
    assert_eq!((w.wires[0].cores[0].ends[0].as_ref().unwrap().at.as_str(), w.mates.len()), ("wires/4", 4));
    assert!(claimed(&d, "wiring:root/w/mates/o/motor") > 0.);
}

/// A lug is on one screw: each that has a wire gets its own, and a wire may say another, which two can share: side by
/// side there, each on the side it goes to.
#[test]
fn each_wired_screw_gets_its_own_lug() {
    let plugs = |clauses: &str| {
        let d = housed(clauses).unwrap_or_else(|e| panic!("{e:?}"));
        let w = d.assembly("root").unwrap().wirings[0].clone();
        (
            w.plugs.iter().map(|p| format!("{} {} on {}", p.name, p.part, p.on.iter().map(|e| e.to_string()).collect::<Vec<_>>().join(" "))).collect::<Vec<_>>(),
            claimed(&d, "wiring:root/seats"),
        )
    };
    assert_eq!(plugs("(wire x o/power/+ a/p/+ (fep-wire 24))"), (vec!["o.power.+-plug lug on o/power/+".into()], 0.));
    let two =
        "(wire x o/power/+ a/p/+ (fep-wire 24) (end from pair (ways 2))) (wire y o/power/+ a/p/- (fep-wire 24) (end from pair (ways 2))) (wire z o/power/- a/q/a (fep-wire 24))";
    let (mut on, room) = plugs(two);
    on.sort();
    assert_eq!((on, room), (vec!["o.power.+-plug pair on o/power/+".into(), "o.power.--plug lug on o/power/-".into()], 0.));
    // Two in a lug for one; and two lugs in one place, which is no place for either.
    assert_eq!(plugs("(wire x o/power/+ a/p/+ (fep-wire 24)) (wire y o/power/+ a/p/- (fep-wire 24))").1, -1.);
    let said = housed("(wire x o/power/+ a/p/+ (fep-wire 24)) (wire y o/power/+ a/p/- (fep-wire 24) (end from pair))").err().unwrap().message;
    assert!(said.contains("'o/power/+' has lug on it, and this puts pair in the same place"), "{said}");
}

/// What a part comes with is cut to fit, never made longer, and each lead has its own colour.
#[test]
fn leads_are_cut_to_fit() {
    let one = |cut: &str| housed(&format!("(wire x c/leads/a o/power/+ (supplied) {cut})"));
    let d = one("(length 120)").unwrap_or_else(|e| panic!("{e:?}"));
    assert!((d.assembly("root").unwrap().wirings[0].wires[0].length - 120.).abs() < 1e-6);
    let color = |wire: &str| {
        let mut d = housed(wire).unwrap_or_else(|e| panic!("{e:?}"));
        let its = d.items("root/w/x").unwrap()[0].attrs.iter().find(|(k, _)| k == "color").unwrap().1.clone();
        let Value::Vec(rgb) = its else { panic!("three numbers") };
        rgb.iter().map(|v| if let Value::Field(f, _) = v { d.load_value(*f).unwrap() } else { panic!("a number") }).collect::<Vec<_>>()
    };
    for (pin, its) in [("a", "red"), ("b", "#112233")] {
        assert_eq!(color(&format!("(wire x c/leads/{pin} o/power/+ (supplied) (length 120))")), color(&format!("(wire x a/p/+ o/power/+ (fep-wire 26 \"{its}\"))")));
    }
    // A lead passed on by itself is that lead, with its own colour.
    let passed = |port: &str, wire: &str| {
        let src = format!(
            "{PARTS} {HOUSED} (assembly unit (instance c coil) (port {port})) (assembly root (instance o board) (instance u unit (at (move 0 60 0))) (wiring w (wire x u/{wire} o/power/+ (supplied) (length 120))))"
        );
        let mut d = lies(&src).unwrap_or_else(|e| panic!("{e:?}"));
        let its = d.items("root/w/x").unwrap()[0].attrs.iter().find(|(k, _)| k == "color").unwrap().1.clone();
        let Value::Vec(rgb) = its else { panic!("three numbers") };
        rgb.iter().map(|v| if let Value::Field(f, _) = v { d.load_value(*f).unwrap() } else { panic!("a number") }).collect::<Vec<_>>()
    };
    assert_eq!(
        [passed("l (frame-of c leads)", "l/b"), passed("b (frame-of c leads/b)", "b")],
        [color("(wire x c/leads/b o/power/+ (supplied) (length 120))"), color("(wire x c/leads/b o/power/+ (supplied) (length 120))")]
    );
    let said = one("(length 301)").err().unwrap().message;
    assert!(said.contains("is cut to 301 mm, and comes 300 mm long"), "{said}");
}

/// Halves that name their pins alike must meet name on name; others, every pin of either on one of the other.
#[test]
fn halves_of_other_names_meet_by_place() {
    let value = |at: &str| {
        let src = format!(
            "(import \"std\") (body one (shape (box 9 9 2)) (port f (at (move 0 0 1)) (pins 1 2 3) (pitch 3))) (body two (shape (box 9 9 2)) (port f (at (rot-x 180) (move 0 0 -1)) (pins x y z) (pitch 3)))
             (assembly m (instance a one) (instance b two (at (move {at} 2))) (wiring w (mate a/f b/f)))"
        );
        let d = lies(&src);
        d.map(|d| (claimed(&d, "wiring:m/w/mates/a/f"), d.assembly("m").unwrap().wirings[0].mates.len())).unwrap_or_else(|e| panic!("{e:?}"))
    };
    let (on, off) = (value("0 0"), value("3 0"));
    assert!(on.0 > 0. && on.1 == 3, "{on:?}");
    assert!(off.0 < 0. && off.1 == 2, "one pin has nothing on it: {off:?}");
}

/// A tie runs in the slot behind the wires, in nothing of the part, and a hold's frame may stand on the face itself.
#[test]
fn a_tie_goes_round_by_its_slot() {
    let tie = |solid: &str, round: &str| {
        let clip = format!("(body clip (shape {solid}) (hold c (at) (grip 8) (face 0) (wide 6) (tie {round})))");
        let src = format!("{PARTS} {clip} (assembly root {TWO} (instance k clip (axes (origin 0 0 0) (x 0 1 0) (z 1 0 0))) (wiring loom (wire one a/p/+ b/p/- (fep-wire 24) k)))");
        lies(&src)
    };
    let block = "(box-bounds -6 6 -8 0 -4 4)";
    let slotted = format!("(subtract {block} (box-bounds -7 7 -7 -3 -3 3) (box-bounds -7 -2.8 -7 1 -3 3) (box-bounds 2.8 7 -7 1 -3 3))");
    let round = "(vec -3 -5) (map (lambda (x) (vec x -5)) (vec 0 3)) (vec -3 0) (vec 3 0)";
    let into = |solid: &str| {
        let mut d = tie(solid, round).unwrap_or_else(|e| panic!("{e:?}"));
        // In the hold's own coordinates: the band is 5 under the face, and none of it is just under the face.
        assert!(wire_at(&mut d, "root/loom/tie-1", [0., -5.5, 0.]) < 0.);
        assert!(wire_at(&mut d, "root/loom/tie-1", [0., -2., 0.]) > 0.);
        let [clip, band] = ["root/k", "root/loom/tie-1"].map(|p| d.items(p).unwrap()[0].clone());
        let (clip, band) = (d.placed_field(&clip), d.placed_field(&band));
        let both = d.g.max(clip, band);
        let clear = ink_kernel::query::prove_empty(&Arc::new(Tape::new(&d.g, both)), &d.load_ctx(), [-10., -10., -10.], [10., 10., 10.], None, 0.01, 0.003);
        !matches!(clear.verdict, ink_kernel::query::Verdict::Proven)
    };
    assert_eq!([into(&slotted), into(block)], [false, true], "only the block without the slot is in its way");
    assert!(tie(&slotted, "(vec -3V -5A) (vec 3 -5) (vec -3 0) (vec 3 0)").is_err(), "a point is of lengths");
}

/// A wire in the hollow of a crimp touches its sleeve, though none of the metal is where the wire ends; and one that fills
/// it is not clear of its rim at once.
#[test]
fn a_wire_may_touch_the_part_it_goes_into() {
    for hole in [0.7, 0.6] {
        let sleeve = format!(
            "(body sleeve (shape (subtract (rod-z 2 0 9 0 0) (rod-z {hole} 3.5 10 0 0))) (frame mate (at (rot-x 180))) (port wire (at (move 0 0 4)) (lead 5)))
             (body post2 (shape (box-bounds -5 5 -5 5 -9 0)) (port screw (at) (mates sleeve)))"
        );
        let src = format!("{PARTS} {sleeve} (assembly root (instance s post2) (instance b box2 (at (rot-z 180) (move 0 -80 0))) (wiring w (wire x s/screw b/p/+ (fep-wire 24))))");
        let d = lies(&src).unwrap_or_else(|e| panic!("{hole}: {e:?}"));
        assert_eq!(d.assembly("root").unwrap().wirings[0].wires.len(), 1);
    }
}

/// Parts to plug together: a socket whose port is `s` and what goes on it, both facing up, and a box over them the wires go to.
const FITTED: &str =
    r#"(import "std") (body top (shape (box-bounds -9 9 -5 5 104 108)) (attr material "brass") (port p (at (rot-x 180) (move 0 0 104)) (pins a b) (pitch 6) (lead 2)))"#;

/// Whether what goes on socket `s` is on it, and the contacts recorded as one: the claim's value, and how many. `pins` are
/// the socket's, `plug` the ports of what goes on, `wires` what the wiring says.
fn fitted(pins: &str, plug: &str, wires: &str) -> R<(f64, usize)> {
    let src = format!(
        "{FITTED} (body plug (shape (box-bounds -5 5 -3 3 0 4)) {plug}) (body post (shape (box-bounds -9 9 -5 5 -4 0)) (attr material \"brass\") (port s (at) {pins} (mates plug)))
         (assembly root (instance s post) (instance t top) (wiring w {wires}))"
    );
    let d = lies(&src)?;
    let on = d.asserts.iter().filter(|a| a.name.starts_with("wiring:root/w/mates/")).map(|a| claimed(&d, &a.name)).fold(f64::INFINITY, f64::min);
    Ok((on, d.assembly("root").unwrap().wirings[0].mates.len()))
}

/// Every contact of a plug and of its socket is on one of the other, one to one, or the two are no fit.
#[test]
fn a_plug_that_does_not_fit_is_a_no() {
    let sides = |face: &str, wires: &str| format!("(port mate (at (rot-x 180)) {face}) (port wires (at (move 0 0 4)) {wires} (lead 2))");
    let (row, one) = ("(pins + -) (pitch 6)", "(wire x s/s/+ t/p/a (fep-wire 24))");
    // Turned over about x a row keeps its x: contact 1 is under +.
    for (socket, plug, is, mates, what) in [
        (row, sides("(pins 1 2) (pitch 6)", "(pins + -) (pitch 6)"), true, 2, "in the maker's order"),
        (row, sides("(pins 1 2) (pitch 6)", "(pins - +) (pitch 6)"), false, 0, "wired the other way about"),
        (row, sides("(pins 1 2) (pitch 6)", "(pins 3 4) (pitch 6)"), true, 2, "whose sides are each numbered"),
        (row, sides("(pins 1 2 3) (pitch 6)", "(pins 1 2 3) (pitch 6)"), false, 2, "with a contact more"),
        ("(pins +) (pitch 6)", sides("(pins 1 2) (pitch 6)", "(pins 1 2) (pitch 6)"), false, 1, "of two on one pin"),
        (row, sides("(pins 1 2) (pitch 3)", "(pins 1 2) (pitch 6)"), false, 1, "of half the pitch"),
        ("(pins (pin + (at (move 5 0 0))))", "(frame mate (at (rot-x 180))) (port wire (at (move 0 0 4)) (lead 2))".into(), true, 1, "of one contact, on a pin off the middle"),
    ] {
        let (on, n) = fitted(socket, &plug, one).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        assert_eq!((on > 0., n), (is, mates), "a plug {what}: {on}");
    }
    // Which wire is behind which contact is said once, for all of them, or not at all.
    for face in ["(pins gnd +) (pitch 6)", "(pins 1 2 3) (pitch 6)"] {
        let e = fitted(row, &sides(face, "(pins + -) (pitch 6)"), one).expect_err("nothing says it");
        assert!(e.message.contains("does not say which of its wires (+ -) is behind which contact"), "{e:?}");
    }
}

/// Two halves meet the same whichever is named first, and half a pitch aside no pin is on either of its neighbours.
#[test]
fn halves_meet_the_same_either_way_round() {
    let met = |pitch: [f64; 2], at: [f64; 2], mate: &str| {
        let src = format!(
            "(import \"std\") (body one (shape (box 20 20 2)) (attr material \"brass\") (port f (at (move 0 0 1)) (pins a b) (pitch {}))) (body two (shape (box 20 20 2)) (attr material \"brass\") (port f (at (rot-x 180) (move 0 0 -1)) (pins 1 2) (pitch {})))
             (assembly m (instance a one) (instance b two (at (move {} 0 {}))) (wiring w (mate {mate})))",
            pitch[0], pitch[1], at[0], at[1] + 2.
        );
        let d = lies(&src).unwrap_or_else(|e| panic!("{e:?}"));
        let claim = d.asserts.iter().find(|a| a.name.starts_with("wiring:m/w/mates/")).unwrap().name.clone();
        (claimed(&d, &claim) > 0., d.assembly("m").unwrap().wirings[0].mates.len())
    };
    for (pitch, at, is) in [
        ([6., 6.], [0., 0.], (true, 2)),
        ([6., 6.], [3., 0.], (false, 0)),
        ([6., 6.], [2.9, 0.], (true, 2)),
        ([6., 2.], [0., 0.], (false, 0)),
        ([0.6, 0.6], [0., 0.4], (true, 2)),
        ([6., 6.], [0., 0.6], (false, 0)),
    ] {
        assert_eq!([met(pitch, at, "a/f b/f"), met(pitch, at, "b/f a/f")], [is, is], "pitches {pitch:?}, {at:?} off");
    }
}

/// What is on a contact is counted over the machine, whatever each is called and whichever is written first: a bare wire and
/// a lug on one screw, a crimp that takes two on another pin of the plug, two on one.
#[test]
fn what_is_on_a_contact_is_counted_however_it_is_said() {
    let lugs = "(body lug (shape (box-bounds -1 1 1 4 0 4)) (attr material \"brass\") (frame mate (at (rot-x 180))) (port wire (at (move 0 3 4)) (lead 2)))";
    let said = |one: &str, two: &str| {
        let mut all = Vec::new();
        for (names, turned) in [(["alpha", "beta"], false), (["zulu", "beta"], false), (["alpha", "beta"], true)] {
            let mut looms = [(names[0], one), (names[1], two)].map(|(n, wires)| format!("(wiring {n} {wires})"));
            if turned {
                looms.reverse();
            }
            let src = format!(
                "{FITTED} {lugs} (body plug (shape (box-bounds -5 5 -3 3 0 4)) (frame mate (at (rot-x 180))) (port wires (at (move 0 0 4)) (pins + -) (pitch 6) (lead 2)))
                 (body post (shape (box-bounds -9 9 -5 5 -4 0)) (port s (at) (pins + -) (pitch 6) (lead 3) (mates plug (crimp lug))))
                 (body screw (shape (box-bounds -9 9 -5 5 -4 0)) (port s (at) (lead 3)))
                 (assembly root (instance s post) (instance t top) (instance v screw (at (move 40 0 0))) (instance u top (at (move 40 0 0))) {})",
                looms.join(" ")
            );
            all.push(lies(&src).map_or_else(|e| e.message.split(" by one").next().unwrap().to_string(), |d| claimed(&d, "wiring:root/seats").to_string()));
        }
        all.dedup();
        all.join(" or ")
    };
    // A bare wire and a lug; a crimp on another pin of the housing; and two that share one, side by side.
    assert_eq!(said("(wire x v/s u/p/a (fep-wire 24))", "(wire y v/s u/p/b (fep-wire 24) (end from lug))"), "-1");
    assert_eq!(said("(wire x s/s/- t/p/b (fep-wire 24) (end from plug (ways 2)))", "(wire y s/s/+ t/p/a (fep-wire 24)) (wire z s/s/+ u/p/a (fep-wire 24))"), "-1");
    assert_eq!(said("(wire x v/s u/p/a (fep-wire 24) (end from lug (ways 2)))", "(wire y v/s u/p/b (fep-wire 24) (end from lug (ways 2)))"), "0");
    assert!(said("(wire x v/s u/p/a (fep-wire 24) (end from lug (ways 2)))", "(wire y v/s u/p/b (fep-wire 24) (end from lug))").starts_with("the crimp on 'v/s/s' takes "));
}

/// What a wire may touch in a plug is what it goes into, not what is beside that.
#[test]
fn a_plug_has_parts_in_the_wires_way() {
    let load = |guard: &str| {
        let src = format!(
            "{FITTED} (body metal (shape (box-bounds -3 3 -3 3 0 4)) (frame mate (at (rot-x 180))) (port wire (at (move 0 0 4)) (lead 8))) (body guard (shape (box-bounds {guard} 2 -2 2 7 9)))
             (assembly plug (instance contact metal) (instance guard guard) (frame mate (frame-of contact mate)) (port wire (at (move 0 0 4)) (lead 8)))
             (body post (shape (box-bounds -5 5 -5 5 -4 0)) (port s (at) (mates plug)))
             (assembly root (instance s post) (instance t top (at (move 3 0 0))) (wiring w (clearance 0.25mm) (wire x s/s t/p/a (fep-wire 24) (length 100))))"
        );
        lies(&src)
    };
    assert!(load("1.2").is_ok(), "0.5 mm off it");
    let e = load("0.75").err().expect("0.12 mm off it");
    assert!(e.message.contains("guard"), "{e:?}");
}

mod free;
mod hints;
mod proof;

/// What of a machine is in what else, by the names of the two.
fn clashes(d: Doc, items: Vec<Item>) -> Vec<String> {
    clashes_at(d, items, &[])
}

pub(super) fn clashes_at(mut d: Doc, items: Vec<Item>, at: &[(String, Given)]) -> Vec<String> {
    let (target, ctx) = (d.target("root"), d.ctx(at, 0.).unwrap());
    let mut v = view::ModelView::new(d, ctx);
    let plan = interfere::plan(&mut v, items, target.as_ref(), None, None).unwrap();
    let mut out: Vec<String> = plan.run(&mut v, None, &|_| None).unwrap().iter().filter(|p| p.status() != claims::Status::Holds).map(|p| p.items.join(" ")).collect();
    out.sort();
    out
}

/// A wire's end is in the clamp it goes into, whose hole is narrower than it: no clash, as far as it is held straight there.
/// Another part on it there is one, and so is the clamp's own body anywhere else.
#[test]
fn a_wire_is_in_what_it_goes_into_and_nothing_else() {
    let src = format!(
        "{PARTS} (body clamp (shape (subtract (box-bounds -8 0 -10 10 -10 10) (place (extrude-z (circle-2d 0.3) -9 9) (at (rot-y 90))))) (attr material \"brass\") (port p (at (rot-y 90) (move -6 0 0)) (pins 1) (lead 6)))
         (assembly unit (instance a clamp (at (move -50 0 10))) (instance b clamp (at (rot-z 180) (move 50 0 10))) (wiring loom (wire one a/p b/p (fep-wire 24))))
         (assembly root (instance u unit))"
    );
    let mut d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let zone = d.relations_under("root").into_iter().find(|r| r.b == "root/u/a").unwrap().zone.unwrap();
    let (zone, ctx) = (Tape::new(&d.g, zone), d.load_ctx());
    let may = |x: f64, z: f64| eval_point(&zone, &ctx, [x, 0., 10. + z]) < 0.;
    assert!(may(-55.9, 0.) && may(-55.9, 0.5) && may(-50.1, 0.5) && !may(-52., 0.) && !may(-48., 0.5) && !may(-52., 1.));
    let mut items = d.items("root").unwrap();
    assert_eq!(clashes(d.clone(), items.clone()), Vec::<String>::new());
    // Another part, all the same and in the same place, is none that it goes into.
    let guard = Item { label: "root/guard".into(), ..items[0].clone() };
    let clash = clashes(d.clone(), items.iter().cloned().chain([guard]).collect());
    assert!(clash.contains(&"root/u/loom/one root/guard".to_string()), "{clash:?}");
    // The clamp, were it wider: 2 mm past it, where the wire lies free, stands some more of it.
    let k = items.iter().position(|i| i.label == "root/u/a").unwrap();
    let (x, [lo, hi]) = (d.g.var(Var::X), [2., 3.].map(|v| d.g.constant(v)));
    let (before, after) = (d.g.sub(lo, x), d.g.sub(x, hi));
    let wall = d.g.max(before, after);
    items[k].shape = d.g.min(items[k].shape, wall);
    items[k].instance.as_mut().unwrap().0 = "clamp-and-wall".into();
    let clash = clashes(d, items);
    assert!(clash.contains(&"root/u/a root/u/loom/one".to_string()), "{clash:?}");
}

/// In its terminal a wire is stripped: metal may be in its insulation as it is drawn, and in its copper, 0.26 mm in radius
/// here, at the tip alone.
#[test]
fn a_terminal_is_round_the_copper_of_a_wire() {
    let clash = |more: &str| {
        let src = format!(
            "{PARTS} (def bored (lambda (r y) (subtract (box-bounds 2 5 -9 9 -9 9) (move (place (extrude-z (circle-2d r) -9 9) (at (rot-y 90))) 0 y 0))))
             (body term (shape (min (box-bounds -8 0 -9 9 -9 9) {more})) (attr material \"brass\") (port p (at (rot-y 90)) (pins 1) (lead 6)))
             (body end (shape (box-bounds -8 0 -9 9 -9 9)) (attr material \"brass\") (port p (at (rot-y 90)) (pins 1) (lead 6)))
             (assembly root (instance a term (at (move -50 0 10))) (instance b end (at (rot-z 180) (move 50 0 10))) (wiring loom (wire one a/p b/p (fep-wire 24))))"
        );
        let mut d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{more}: {e:?}"));
        let items = d.items("root").unwrap();
        clashes(d, items)
    };
    for (more, what) in
        [("(bored 0.3 0)", "a hole over its copper"), ("(box-bounds -1 0.2 -9 9 -9 9)", "what its tip is on"), ("(box-bounds 1 5 0.3 9 -9 9)", "a spring beside it")]
    {
        assert_eq!(clash(more), Vec::<String>::new(), "{what}");
    }
    for (more, what) in [
        ("(box-bounds 2 3 -9 9 -9 9)", "a wall across it"),
        ("(bored 0.2 0)", "a hole too narrow for its copper"),
        ("(bored 0.5 0.4)", "a hole beside it"),
        ("(place (extrude-z (circle-2d 0.8) -9 9) (at (move 3 0.9 0)))", "a screw in its side"),
    ] {
        assert_eq!(clash(more), ["root/a root/loom/one"], "{what}");
    }
}

/// Which side of each other wires stand in a tie: their names from its left, seen along world x.
fn abreast<'a>(d: &mut Doc, wires: &[&'a str], tie: [f64; 2]) -> Vec<&'a str> {
    let mut on: Vec<(&str, f64)> = Vec::new();
    for w in wires {
        let middle = (-46..=46).flat_map(|y| (-88..=88).filter(|z| i32::abs(*z) >= 48).map(move |z| [tie[0], tie[1] + 0.1 * f64::from(y), 0.1 * f64::from(z)]));
        let (at, off) = deepest(d, &format!("root/loom/{w}"), middle);
        assert!(off < 0., "{w} is in the tie at {tie:?}");
        on.push((w, at[1]));
    }
    on.sort_by(|a, b| b.1.total_cmp(&a.1));
    on.into_iter().map(|o| o.0).collect()
}

/// Wires that go on together stand in one order in every tie they share. Two whose ends are on different sides must cross:
/// once, past the last of those ties. And of three that part in different places each may belong left of the next, round.
#[test]
fn wires_keep_their_sides_from_tie_to_tie() {
    // Ties by their x, the one in the middle facing down, and for each wire where its ends are and what it goes through.
    let load = |ties: &[f64], wires: &[(&str, [f64; 2], [f64; 2], &str)]| {
        let ties: String =
            ties.iter().enumerate().map(|(k, x)| format!("(instance t{k} mount (axes (origin {x} 0 0) (x 0 {} 0) (z 1 0 0)))", if *x == 0. { -1 } else { 1 })).collect();
        let pin = |n: &str, [x, y]: [f64; 2]| format!("(instance {n} pin (at (rot-z {}) (move {x} {y} 0)))", if x < 0. { 90 } else { -90 });
        let ends: String = wires.iter().map(|(n, l, r, _)| pin(&format!("{n}-l"), *l) + &pin(&format!("{n}-r"), *r)).collect();
        let said: String = wires.iter().map(|(n, _, _, through)| format!("(wire {n} {n}-l/p {n}-r/p (fep-wire 24) {through})")).collect();
        let pin = "(body pin (shape (box-bounds -3 3 0 6 0 12)) (port p (at (rot-x 90) (move 0 0 6)) (lead 3)))";
        let src = format!("{PARTS} {pin} (assembly root {ends} {ties} (wiring loom {said}))");
        lies(&src).map_err(|e| e.message)
    };
    let mut d = load(&[-25., 0., 25.], &[("b", [-75., 4.], [75., 30.], "t0 t1 t2"), ("a", [-75., 20.], [75., 14.], "t0 t1 t2")]).unwrap();
    for x in [-25., 0., 25.] {
        assert_eq!(abreast(&mut d, &["a", "b"], [x, 0.]), ["a", "b"], "at {x}");
    }
    let round = [("a", [-130., 12.], [80., -25.6], "t0 t1 t2 t3"), ("b", [-130., 4.5], [130., -23.], "t0 t1 t2 t3 t4"), ("c", [-80., -38.5], [130., 23.], "t1 t2 t3 t4")];
    let mut d = load(&[-80., -25., 0., 25., 80.], &round).unwrap();
    let [first, second, third] = [-25., 0., 25.].map(|x| abreast(&mut d, &["a", "b", "c"], [x, 0.]));
    assert!(first == second && second == third, "{first:?} {second:?} {third:?}");
    // They are followed from tie to tie, which ends because none comes to one twice.
    let twice = ["a", "b"].map(|n| (n, [-75., 4.], [75., 4.], "t0 t1 t0"));
    assert!(load(&[-25., 25.], &twice).err().unwrap().contains("goes through 't0' twice"));
}

/// More wires than a row has room for: the last in the order they are laid, thickest first and then by where they start, is over
/// the others at every tie, whichever sides they come from and which way the tie faces.
#[test]
fn a_fifth_wire_lies_over_the_four_a_tie_takes() {
    let narrow = "(body narrow (shape tie-mount-shape) (hold clip (at) (grip 9.2) (face 4.6) (wide 5.6) (tie 1.2)))
        (body pin (shape (box-bounds -3 3 0 6 0 12)) (port p (at (rot-x 90) (move 0 0 6)) (lead 3)))";
    let ties = "(instance t0 narrow (axes (origin -30 0 0) (x 0 1 0) (z 1 0 0))) (instance t1 narrow (axes (origin 0 0 0) (x 0 -1 0) (z 1 0 0)))
        (instance t2 narrow (axes (origin 30 0 0) (x 0 1 0) (z 1 0 0)))";
    let wire = |(n, l, r): &(&str, f64, f64)| {
        let ends = format!("(instance {n}-l pin (at (rot-z 90) (move -90 {l} 0))) (instance {n}-r pin (at (rot-z -90) (move 90 {r} 0)))");
        (ends, format!("(wire {n} {n}-l/p {n}-r/p (fep-wire 24) t0 t1 t2)"))
    };
    let (ends, said): (String, String) = [("a", 0., 8.), ("b", -8., -16.), ("c", 8., 16.), ("d", -16., 0.), ("e", 16., -8.)].iter().map(wire).unzip();
    let src = format!("{PARTS} {narrow} (assembly root {ends} {ties} (wiring loom {said}))");
    let mut d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
    for (x, up) in [(-30., 1.), (0., -1.), (30., 1.)] {
        let mut off = |w: &str| {
            let spots = (-30..=30).flat_map(|y| (46..=88).map(move |z| [x, 0.1 * f64::from(y), up * 0.1 * f64::from(z)]));
            up * deepest(&mut d, &format!("root/loom/{w}"), spots).0[2]
        };
        let [a, b, c, d, e] = ["a", "b", "c", "d", "e"].map(&mut off);
        assert!([a, b, c, d].iter().all(|o| e > o + 0.8), "at {x}: {a:.1} {b:.1} {c:.1} {d:.1}, {e:.1}");
    }
}

/// Wires in no hold settle together only where they can meet: one that needs more spare gives none to one a metre off.
#[test]
fn wires_far_apart_settle_apart() {
    let easy = "(wire easy a/p b/p (fep-wire 24))";
    let length = |wires: &str| {
        let src = format!(
            "{PARTS} (body pin (shape (box-bounds -3 3 0 6 0 12)) (port p (at (rot-x 90) (move 0 0 6)) (lead 3)))
             (assembly root (instance a pin (at (rot-z 90))) (instance b pin (at (rot-z -90) (move 60 0 0)))
               (instance c pin (at (rot-z 90) (move 1000 0 0))) (instance d pin (at (rot-z 90) (move 1000 20 0))) (wiring w {wires}))"
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
        d.assembly("root").unwrap().wirings[0].wires.iter().find(|w| w.name == "easy").unwrap().length
    };
    assert_eq!(length(easy), length(&format!("{easy} (wire hard c/p d/p (fep-wire 18))")));
}

/// Two that cannot meet as they are first cut settle one after another: one that is then cut longer goes round the other.
#[test]
fn a_wire_cut_longer_goes_round_one_that_lies() {
    // A wall 34 mm deep stands between the ends of `long`: alone, it goes round its edge just where `short` passes.
    let lie = |wires: &str| {
        let src = format!(
            "{PARTS} (body pin (shape (box-bounds -2 2 0 6 -2 2)) (port p (at (rot-x 90)) (lead 3))) (body wall (shape (box-bounds -90 34 -0.5 0.5 -90 90)))
             (assembly root (instance wall wall) (instance a pin (at (rot-z 90) (move 0 -4 0))) (instance b pin (at (rot-z 90) (move 0 4 0)))
               (instance c pin (at (rot-x -90) (move 36 0 -9))) (instance d pin (at (rot-x 90) (move 36 0 9))) (wiring w {wires}))"
        );
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message))
    };
    let (long, short) = ("(wire long a/p b/p (fep-wire 30))", "(wire short c/p d/p (fep-wire 30) (length 18.1))");
    // How deep into each other they lie, where they come nearest.
    let near = |d: &mut Doc, e: &mut Doc| {
        let seen = [(d, "long"), (e, "short")].map(|(d, n)| {
            let shape = d.items(&format!("root/w/{n}")).unwrap()[0].shape;
            (Tape::new(&d.g, shape), d.load_ctx())
        });
        let at = |i: usize| [35. + 0.1 * (i % 40) as f64, -4. + 0.1 * (i / 40 % 80) as f64, -2.5 + 0.1 * (i / 3200) as f64];
        (0..160_000).map(|i| seen.each_ref().map(|(of, ctx)| eval::eval_point(of, ctx, at(i))).into_iter().fold(f64::NEG_INFINITY, f64::max)).fold(f64::INFINITY, f64::min)
    };
    let alone = near(&mut lie(long), &mut lie(short));
    let both = format!("{long} {short}");
    let both = near(&mut lie(&both), &mut lie(&both));
    assert!(alone < -0.05 && both > -0.01, "{alone} deep in each other alone, {both} together");
}

/// An earth is green with a yellow stripe down two sides, and any wire may have one.
#[test]
fn a_wire_has_a_stripe() {
    let seen = |make: &str| {
        let mut d = housed(&format!("(wire x a/p/+ o/power/+ {make})")).unwrap_or_else(|e| panic!("{e:?}"));
        let item = d.items("root/w/x").unwrap()[0].clone();
        let Value::Vec(rgb) = item.attrs.iter().find(|(k, _)| k == "color").unwrap().1.clone() else { panic!("three numbers") };
        let Value::Field(blue, _) = rgb[2] else { panic!("a number") };
        let (shape, blue, ctx) = (Tape::new(&d.g, item.shape), Tape::new(&d.g, blue), d.load_ctx());
        // Round its first straight, out of the board's lug: the insulation's colours there.
        let round = (0..36).map(|k| (f64::from(k) * 10.).to_radians()).map(|a| [17. + 0.6 * a.cos(), 0.6 * a.sin(), 9.5]);
        let mut found: Vec<i64> = round.filter(|p| eval_point(&shape, &ctx, *p) < 0.).map(|p| (eval_point(&blue, &ctx, p) * 1e3).round() as i64).collect();
        found.sort_unstable();
        found.dedup();
        found.len()
    };
    assert_eq!((seen("(fep-wire 24 \"green\")"), seen("(fep-wire 24 \"green-yellow\")"), seen("(fep-wire 24 \"red\" \"white\")")), (1, 2, 2));
}

/// Wires go round each other, one that moves too. A claim measures it, and one that would lie in another's very end is refused.
#[test]
fn a_wire_that_lies_in_another_is_told_of() {
    let ends = |k: &str, at: &str| {
        let end = |n: u8, there: &str| format!("(instance {k}{n} pin (at {there} {at}))");
        format!("{} {}", end(1, "(rot-y 90) (move -40 0 0)"), end(2, "(rot-y -90) (move 40 0 0)"))
    };
    let room = |lifted: &str| {
        let src = format!(
            "(import \"std\") (param lift 0 (limits -20 20)) (body pin (shape (box-bounds -2 2 -2 2 -4 0)) (attr material \"brass\") (port p (at) (pins pin) (lead 4)))
             (assembly root {} {} (wiring loom (wire one a1/p a2/p (fep-wire 24)) (wire two b1/p b2/p (fep-wire 24))))",
            ends("a", "(move 0 0 0)"),
            ends("b", &format!("(rot-z 90) (move 0 0 {lifted})"))
        );
        let d = lies(&src).unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
        let claim = d.asserts.iter().find(|a| a.name == "wiring:root/loom/clear").expect("it is asked");
        let (Claim::Value(room, Cmp::Ge, 0.0), text) = (claim.claim.clone(), claim.text.clone()) else { panic!("{}", claim.text) };
        (d.load_value(room).unwrap(), text)
    };
    // One on a slider, that would go through the other's middle; and well above it.
    let (round, text) = room("lift");
    assert!((0.0..0.5).contains(&round) && text.contains("'one' and 'two', at ("), "{round} {text}");
    let above = room("(+ lift 9)").0;
    assert!((7.0..9.0).contains(&above), "{above}");
    assert!(room("0").0 >= 0.0);

    // One goes by the other's very end, or into it: an end goes into nothing but what its port is of.
    for x in [-0.65, -0.5] {
        let src = format!(
            "(import \"std\") (param lift 0 (limits -20 20)) (body pin (shape (box-bounds -2 2 -2 2 -10 -8)) (port p (at) (pins pin) (lead 4)))
             (assembly root (instance a1 pin (at (rot-y 90))) (instance a2 pin (at (rot-y -90) (move 80 0 0)))
               (instance b1 pin (at (rot-x -90) (move {x} -8 lift))) (instance b2 pin (at (rot-x 90) (move {x} 8 lift)))
               (wiring loom (wire one a1/p a2/p (fep-wire 24)) (wire two b1/p b2/p (fep-wire 24))))"
        );
        assert!(refused(lies(&src)).is_some_and(|said| said.contains("'root/loom/two' is right behind it")), "{x}");
    }
}

/// Two wires that go into one crimp lie side by side out of it, and a cable's own cores are one run: neither is a wire in another.
#[test]
fn wires_that_share_a_crimp_or_a_jacket_are_clear() {
    let make = "(concat (vec 1.8 12 14 60 200) (vec (vec \"cores\" \"r\" \"k\") (vec \"core\" (fep-wire 24))))";
    let crimped = "(instance s socket) (instance a box2 (at (move 0 60 0))) (wiring w (wire x s/s/+ a/p/+ (fep-wire 24)) (wire y s/s/+ a/p/- (fep-wire 24)))";
    let cable = "(instance a box2 (at (move -50 30 0))) (instance b box2 (at (move 50 30 0)))";
    let cores = format!("{cable} (wiring w (wire x {make} (cores (r a/p/+ b/p/+) (k a/p/- b/p/-)) (strip to 45)) (wire y a/q/a b/q/a (fep-wire 24)))");
    let shared = format!("{cable} (wiring w (wire x {make} (cores (r a/p/+ b/p/+) (k a/p/- b/p/-)) (strip to 45)) (wire y a/p/+ b/p/+ (fep-wire 24)))");
    for model in [crimped, &cores, &shared] {
        let room = claimed(&wired(model).0, "wiring:root/w/clear");
        assert!(room >= -0.003, "{model}: {room}");
    }
}

const UNIT: &str = r#"(import "std")
    (body near (shape (box-bounds -8 0 -10 10 0 20)) (attr material "brass") (port p (at (rot-y 90) (move 0 0 10)) (pins 1) (lead 2)))
    (body far (shape (box-bounds 0 8 -10 10 0 20)) (attr material "brass") (port p (at (rot-y -90) (move 0 0 10)) (pins 1) (lead 2)))
    (body post (shape (box-bounds -4 4 -14 14 -20 40)))
    (assembly unit (instance a near (at (move -50 0 0))) (instance b far (at (move 50 0 0))) (wiring loom (wire one a/p b/p (fep-wire 24))))"#;

/// The thickest wire is laid first, whichever wiring of the assembly it is in: three wires in two lie as they do in one. The
/// thin one crosses the way of the middle one, and shares a wiring with the thickest, which is far off.
#[test]
fn wirings_lie_as_one_would() {
    let across = |name: &str, y: f64, turn: f64| {
        format!("(instance {name}0 near (at (move -50 0 0) (rot-z {turn}) (move 0 {y} 0))) (instance {name}1 far (at (move 50 0 0) (rot-z {turn}) (move 0 {y} 0)))")
    };
    let parts = [("a", 100., 0.), ("b", 0., 0.), ("c", 0., 90.)].map(|(name, y, turn)| across(name, y, turn)).join(" ");
    let [thick, middle, thin] = ["(wire thick a0/p a1/p (pvc-wire 16))", "(wire middle b0/p b1/p (pvc-wire 20))", "(wire thin c0/p c1/p (fep-wire 26))"];
    let lie = |wirings: String| {
        let d = Doc::load_str_in(&CORE, &format!("{UNIT} (assembly root {parts} {wirings})"), "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
        let wires = d.assembly("root").unwrap().wirings.iter().flat_map(|w| &w.wires);
        let mut out: Vec<(String, [f64; 2])> = wires.map(|w| (w.name.clone(), [w.length, w.tightest].map(|x| (x * 1e6).round()))).collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };
    let one = lie(format!("(wiring all {thick} {middle} {thin})"));
    assert_eq!(lie(format!("(wiring p {thin} {thick}) (wiring q {middle})")), one);
}

/// Two pairs of wires cross at a block, and settled as one none has room: each pair settles by itself, and the wires that then stand
/// in another's way out go round it. Which are laid first is of the wires, whatever their names, their order and their wiring.
#[test]
fn a_wire_with_no_room_among_the_others_is_laid_before_them() {
    let has = |down: f64| {
        let ports = [("p", -0.8), ("q", 0.8)].map(|(name, x)| format!("(port {name} (at (move {x} 0 0)) (pins a))")).join(" ");
        format!("(shape (box-bounds -3 3 -2 2 {down} 0)) (attr material \"brass\") {ports}")
    };
    let lie = |wirings: &str| {
        let mut d = lies(&format!(
            "(import \"std\") (body block (shape (box-bounds -5 5 -5 5 -5 5))) (body pad {}) (body plug {}) (assembly root (instance block block)
             (instance a0 pad (at (move 0.3 -16.1 -8.7))) (instance a1 plug (at (rot-x 180) (move -3.7 14.2 -3.5)))
             (instance b0 pad (at (rot-x 180) (move -2.3 -17 -3.8))) (instance b1 plug (at (move 0.6 16.7 -8.3))) {wirings})",
            has(-1.),
            has(-4.)
        ))
        .unwrap_or_else(|e| panic!("{wirings}: {} | {:?}", e.message, e.hint));
        let wires = d.assembly("root").unwrap().wirings.iter().flat_map(|w| &w.wires);
        let mut long: Vec<i64> = wires.map(|w| (w.length * 1e6).round() as i64).collect();
        long.sort_unstable();
        let items = d.items("root").unwrap();
        assert_eq!(clashes(d, items), Vec::<String>::new(), "{wirings}");
        long
    };
    let wire = |name: &str, at: &str, port: &str, spare: f64| format!("(wire {name} {at}0/{port} {at}1/{port} (fep-wire 30) (spare {spare}))");
    let one = lie(&format!("(wiring w {} {} {} {})", wire("k", "a", "p", 20.), wire("l", "a", "q", 20.), wire("m", "b", "p", 10.), wire("n", "b", "q", 10.)));
    let other = format!("(wiring v {} {}) (wiring w {} {})", wire("k", "b", "q", 10.), wire("l", "a", "q", 20.), wire("m", "b", "p", 10.), wire("n", "a", "p", 20.));
    assert_eq!(lie(&other), one);
}

/// What a faster way to refuse a short wire got wrong: it lost wires that could be laid beside it, and a whole loom of good
/// ones, one of which has a tie past its hold.
#[test]
fn a_short_wire_costs_no_other_its_place() {
    let refused = |src: &str| {
        let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
        d.asserts.iter().filter_map(|a| a.name.strip_prefix("wiring:root/loom/laid/").map(str::to_string)).collect::<Vec<_>>()
    };
    let small = r#"(import "std")
(body block (shape (box-bounds -4.5 4.5 -4.5 4.5 -4.5 4.5)))
(body plug (shape (box-bounds -2.4000000000000004 2.4000000000000004 -1 1 -2 0)) (attr material "brass") (port p0 (at (move -1.6 0 0)) (pins a))(port p1 (at (move 0.0 0 0)) (pins a))(port p2 (at (move 1.6 0 0)) (pins a)))
(assembly root (instance block block)
(instance a0 plug (at (rot-x -90) (move -5.873 -12 -3.145)))
(instance b0 plug (at (rot-x 90) (move 5.777 12 0.101)))
(instance a3 plug (at (rot-x -90) (move -5.855 -12 -0.111)))
(instance b3 plug (at (rot-x 90) (move -6.122 12 -0.198)))
(instance a5 plug (at (rot-x -90) (move 5.876 -12 -0.212)))
(instance b5 plug (at (rot-x 180) (move -5.748 12 3.286)))
(wiring loom
(wire w0 a0/p0 b0/p0 (fep-wire 28) (length 25))
(wire w10 a3/p1 b3/p1 (fep-wire 28) (spare 2))
(wire w15 a5/p0 b5/p0 (fep-wire 24) (spare 2))
(wire w16 a5/p1 b5/p1 (fep-wire 28) (spare 6))
 ))"#;
    assert!(!refused(small).contains(&"w10".into()));
    let tied = r#"(import "std")
(body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
(body clip (shape (box-bounds 3 4 -2 2 -2 2)) (hold c (at) (grip 8)))
(body block (shape (box-bounds -5 5 -5 5 -5 5)))
(body pad (shape (box-bounds -3 3 -2 2 -1 0)) (attr material "brass") (port p (at (move -0.8 0 0)) (pins a)) (port q (at (move 0.8 0 0)) (pins a)))
(body plug (shape (box-bounds -3 3 -2 2 -4 0)) (attr material "brass") (port p (at (move -0.8 0 0)) (pins a)) (port q (at (move 0.8 0 0)) (pins a)))
(assembly root
 (instance a socket (at (move 75 0 -40))) (instance b socket (at (rot-y 180) (move 75 0 40)))
 (instance clip clip (at (move 75 0 0)))
 (instance block block)
 (instance a0 pad (at (move 0.3 -16.1 -8.7))) (instance a1 plug (at (rot-x 180) (move -3.7 14.2 -3.5)))
 (instance b0 pad (at (rot-x 180) (move -2.3 -17 -3.8))) (instance b1 plug (at (move 0.6 16.7 -8.3)))
 (wiring loom (wire w a/p b/p (fep-wire 24) (stretch 40) clip/c (stretch 40)) (tied 60 w)
 (wire k a0/p a1/p (fep-wire 30) (spare 20))
 (wire l a0/q a1/q (fep-wire 30) (spare 20))
 (wire m b0/p b1/p (fep-wire 30) (spare 10))
 (wire n b0/q b1/q (fep-wire 30) (spare 10))))"#;
    assert_eq!(refused(tied), Vec::<String>::new());
}

/// Three wires in a ring of three parts, no two between the same: each stands in the way of another whichever is laid first, and those
/// settle together.
#[test]
fn wires_in_each_others_way_settle_together() {
    let mut d = lies(
        r#"(import "std") (body floor (shape (box-bounds -40 40 -40 40 -4 0)))
        (body pad (shape (box-bounds -2 2 -3 3 -4 0)) (attr material "brass") (port p (at (move 0 -1.4 0)) (pins a)) (port q (at (move 0 1.4 0)) (pins a)))
        (assembly root (instance floor floor) (instance a pad (at (rot-y 90) (move 6 1 3)))
          (instance b pad (at (rot-y 90) (rot-z 90) (move -7 8 3))) (instance c pad (at (rot-y 90) (rot-z 270) (move -3 -6 3)))
          (wiring w (wire ab a/p b/p (fep-wire 18) (spare 4)) (wire bc b/q c/p (fep-wire 18) (spare 8)) (wire ca c/q a/q (fep-wire 18) (spare 4))))"#,
    )
    .unwrap_or_else(|e| panic!("{} | {:?}", e.message, e.hint));
    let items = d.items("root").unwrap();
    assert_eq!(clashes(d, items), Vec::<String>::new());
}

/// A machine of `unit`s: how long the wire came out in each assembly that has one, and what is in what.
fn machine(clauses: &str) -> Result<(Vec<(String, f64)>, Vec<String>), String> {
    let mut d = lies(&format!("{UNIT} {clauses}")).map_err(|e| format!("{} | {}", e.message, e.hint.unwrap_or_default()))?;
    let long = |a: &Assembly| Some((a.name.clone(), a.wirings.first()?.wires[0].length));
    let mut long: Vec<_> = d.assemblies.iter().filter_map(long).collect();
    long.sort_by(|a, b| a.0.cmp(&b.0));
    let items = d.items("root").unwrap();
    Ok((long, clashes(d, items)))
}

/// Wires go round all of the machine, whatever assembly of it they are written in.
#[test]
fn wires_go_round_what_is_beside_their_assembly() {
    let alone = machine("(assembly root (instance u unit))").unwrap().0[0].1;
    for root in [
        "(assembly root (instance u unit) (instance p post))",
        // Two levels up, turned and moved there, and in another assembly.
        "(assembly mid (instance u unit (at (rot-z 90) (move 0 30 5)))) (assembly posts (instance p post (at (rot-z 90)))) (assembly root (instance m mid (at (move 7 0 0))) (instance p posts (at (move 7 30 5))))",
        // The two go along together.
        "(t-span 0 1s) (assembly root (instance u unit (at (rot-z (* 40deg/s t)) (move (* 9mm/s t) 0 0))) (instance p post (at (rot-z (* 40deg/s t)) (move (* 9mm/s t) 0 0))))",
    ] {
        let (long, clash) = machine(root).unwrap_or_else(|e| panic!("{root}: {e}"));
        assert!((long[0].1 - alone).abs() > 1., "{root}: {long:?}, alone {alone}");
        assert_eq!(clash, Vec::<String>::new(), "{root}");
    }
}

/// A place a wire is laid through holds nothing: how far from it the wire came to rest is said, of the one it is farthest from.
#[test]
fn a_wire_says_how_far_it_rests_from_where_it_was_led() {
    let led = |steps: &str, more: &str| {
        let unit = UNIT.replace("(fep-wire 24)", &format!("(fep-wire 24) {steps}"));
        let d = lies(&format!("{unit} (assembly root (instance u unit) {more})")).unwrap_or_else(|e| panic!("{steps}: {e:?}"));
        d.assembly("unit").unwrap().wirings[0].wires[0].strays.clone()
    };
    assert!(led("", "").is_none());
    let near = led("(at (move 0 0 -3))", "").unwrap();
    // Out of the middle of a post 8 mm by 28: past a side of it, and by no more than it takes.
    let far = led("(at (move -30 0 10)) (at (move 0 0 10))", "(instance p post)").unwrap();
    assert!(near.mm < 6. && near.place == "(at (move 0 0 -3))", "{near:?}");
    assert!(far.mm > 14. && far.mm < 35. && far.place == "(at (move 0 0 10))", "{far:?}");
}

/// The same model edited: its wires go round what is there now, and not what was.
#[test]
fn wires_of_an_import_go_round_what_the_file_has_now() {
    let dir = Scratch::new("wires-edit");
    std::fs::write(dir.join("unit.ink"), UNIT).unwrap();
    let long = |post: &str, cold: bool| {
        let model = dir.join("model.ink");
        std::fs::write(&model, format!("(import \"unit.ink\" as u) (assembly root (instance u u.unit) (instance p u.post (at (move 0 {post} 0))))")).unwrap();
        crate::warm::COLD.set(cold);
        let d = Doc::load_file_importing(&CORE, &model, &[], &[]).unwrap_or_else(|e| panic!("{e:?}"));
        crate::warm::COLD.set(false);
        d.assembly("u.unit").unwrap().wirings[0].wires[0].length
    };
    let there: Vec<f64> = ["0", "30", "1", "0"].map(|post| long(post, false)).into();
    assert_eq!(there, ["0", "30", "1", "0"].map(|post| long(post, true)));
    assert!(there[0] != there[1] && there[0] != there[2], "{there:?}");
}

/// How a machine stands is found once, and again as soon as anything that it was found from has changed: the design, what it
/// imports or what that reads. What is loaded is what it would be if nothing were kept.
#[test]
fn how_a_machine_stands_is_found_anew_once_what_it_read_changes() {
    use crate::hung::FINDS;
    let dir = Scratch::new("stands-kept");
    let model = dir.join("model.ink");
    let write = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    let half = "(body half (shape (box-bounds -8 0 -10 10 0 20)) (port p (at (rot-y 90) (move 0 0 10)) (pins 1) (lead 2)))";
    write(
        "unit.ink",
        &format!(
            "(import \"std\") {half} (assembly unit (instance a half (at (move -50 0 0))) (instance b half (at (rot-z 180) (move 50 0 0))) (wiring loom (wire one a/p b/p (fep-wire 24) (spare 9))))"
        ),
    );
    // How many readings it took only to find how that stands. The wire hangs down in the machine, however it is turned there.
    let load = |given: &[(String, Given)], end: f64| {
        let lies = |cold: bool| {
            // (As another process loads it.)
            crate::warm::forget_warm(Some(&model));
            crate::warm::COLD.set(cold);
            crate::warm::stored::ON.set(!cold);
            let before = FINDS.get();
            let mut d = Doc::load_file_importing(&CORE, &model, given, &[]).unwrap_or_else(|e| panic!("{e:?}"));
            crate::warm::COLD.set(false);
            crate::warm::stored::ON.set(false);
            let item = d.items("root/u/loom/one").unwrap().remove(0);
            let wire = d.placed_field(&item);
            let (tape, ctx) = (Tape::new(&d.g, wire), d.load_ctx());
            let off: Vec<f64> = (-30..=30).map(|mm| eval_point(&tape, &ctx, [0., 0., end + f64::from(mm)])).collect();
            (off, FINDS.get() - before)
        };
        let ((kept, found), (cold, once)) = (lies(false), lies(true));
        assert_eq!((&kept, once), (&cold, 1), "it lies as it would with nothing kept");
        assert!(kept[..28].iter().any(|v| *v < 0.) && kept[33..].iter().all(|v| *v > 0.), "it hangs down from {end}: {kept:?}");
        found
    };
    write("turn.json", r#"{"turn": 0}"#);
    write(
        "model.ink",
        "(import \"std\") (import \"unit.ink\" as u) (param aside 0) (def there (read-json \"turn.json\")) (assembly root (instance u u.unit (at (rot-x (get there \"turn\")) (move aside 0 0))))",
    );
    assert_eq!([load(&[], 10.), load(&[], 10.)], [1, 0]);
    // A number in a file that the design reads.
    write("turn.json", r#"{"turn": 180}"#);
    assert_eq!([load(&[], -10.), load(&[], -10.)], [1, 0]);
    // A param given.
    let aside = [("aside".to_string(), Given::from(5.))];
    assert_eq!([load(&aside, -10.), load(&aside, -10.)], [1, 0]);
    // A part the import has now, beside its wires.
    let unit = std::fs::read_to_string(dir.join("unit.ink")).unwrap();
    write("unit.ink", &unit.replace("(instance a half", "(instance c half (at (move 0 60 0))) (instance a half"));
    assert_eq!([load(&[], -10.), load(&[], -10.)], [1, 0]);
    // One the design has there, that its wires have to go round: what is round them is not kept, and is found each time.
    let text = std::fs::read_to_string(&model).unwrap();
    std::fs::write(&model, text.replace("(assembly root ", "(assembly root (instance p u.half (at (move 4 0 -60))) ")).unwrap();
    assert_eq!([load(&[], -10.), load(&[], -10.)], [1, 1]);
}

/// An assembly has one shape: placed twice, its wires do in both places or it is refused.
#[test]
fn an_assembly_placed_twice_is_right_in_both_places() {
    let two = |more: &str| machine(&format!("(assembly root (instance u unit) (instance v unit (at (move 0 200 0))) {more})"));
    let alone = two("").unwrap();
    // The post is in the way in one place, and the wire goes by it without leaning on it, or it leans on it.
    let (long, clash) = two("(instance p post (at (move 0 -14.8 0)))").unwrap();
    assert_eq!((&long, &clash), (&alone.0, &vec![]));
    let e = two("(instance p post)").unwrap_err();
    assert!(e.contains("lies on 'root/p', and there is nothing for it to lie on as root/v") && e.contains("an assembly of its own"), "{e}");
    let (_, clash) = two("(instance p post) (instance q post (at (move 0 200 0)))").unwrap();
    assert_eq!(clash, Vec::<String>::new());
    // One rail that the wires of both lie on, or of each turned its own way, is one thing under each; one that ends before
    // the other is not.
    let rail = |to: f64, turn: f64| {
        machine(&format!(
            "(body rail (shape (box-bounds -4 4 -40 {to} -30 12))) (assembly root (instance u unit) (instance v unit (at (rot-z {turn}) (move 0 200 0))) (instance r rail))"
        ))
    };
    for turn in [0., 180.] {
        assert_eq!(rail(300., turn).unwrap().1, Vec::<String>::new());
    }
    let e = rail(100., 0.).unwrap_err();
    assert!(e.contains("lies on 'root/r', and there is nothing for it to lie on as root/v"), "{e}");
    let e = machine("(assembly root (instance u unit) (instance v unit (at (rot-z 90))))").unwrap_err();
    assert!(e.contains("lies on 'root/"), "{e}");
}

/// A cover over the end of a wire that the machine says the two may meet at is not in its way, and is where nothing says so.
#[test]
fn a_wire_may_meet_what_the_machine_says_it_may() {
    let covered = |more: &str| machine(&format!("(body cover (shape (box 5 5 5))) (assembly root (instance u unit) (instance k cover (at (move -47 0 10))) {more})"));
    let e = covered("").unwrap_err();
    assert!(e.contains("the part 'root/k' is in front of it"), "{e}");
    covered("(contact k u/a (box 6 6 6)) (contact k u/loom/one (box 6 6 6))").unwrap();
    let e = covered("(contact k u/a (box 6 6 6))").unwrap_err();
    assert!(e.contains("the part 'root/k' is in front of it"), "{e}");
}

/// Wires of two assemblies go round each other, whichever is written first.
#[test]
fn wires_of_two_assemblies_go_round_each_other() {
    let other = UNIT.split_once("(assembly unit").unwrap().1.replace("(fep-wire 24)", "(pvc-wire 16)");
    let across = |first: bool| {
        let root = "(assembly root (instance u unit) (instance v other (at (rot-z 90))))";
        let (unit, more) = (UNIT.split_once("(assembly unit").unwrap(), format!("(assembly other{other}"));
        let src = if first { format!("{} {more} (assembly unit{} {root}", unit.0, unit.1) } else { format!("{UNIT} {more} {root}") };
        let mut d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
        let long: Vec<f64> = ["unit", "other"].iter().map(|a| d.assembly(a).unwrap().wirings[0].wires[0].length).collect();
        let items = d.items("root").unwrap();
        assert_eq!(clashes(d, items), Vec::<String>::new());
        long
    };
    assert_eq!(across(true), across(false));
    // And of two alike, whichever has which name.
    let named = |names: [&str; 2]| {
        let (parts, unit) = UNIT.split_once("(assembly unit").unwrap();
        let [one, turned] = names;
        let src = format!("{parts} (assembly {one}{unit} (assembly {turned}{unit} (assembly root (instance u {one}) (instance v {turned} (at (rot-z 90))))");
        let mut d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
        let bends = names.map(|a| (d.assembly(a).unwrap().wirings[0].wires[0].tightest * 1e6).round());
        let items = d.items("root").unwrap();
        assert_eq!(clashes(d, items), Vec::<String>::new());
        bends
    };
    let bends = named(["one", "two"]);
    assert_ne!(bends[0], bends[1], "one of them gives way");
    assert_eq!(bends, named(["two", "one"]));
}

/// One that was refused is in no way of another assembly's, and that one lies as it would alone.
#[test]
fn a_refused_wire_is_in_no_way_of_another_assembly() {
    let other = UNIT.split_once("(assembly unit").unwrap().1.replace("(fep-wire 24)", "(pvc-wire 16) (length 50)");
    let src = format!("{UNIT} (assembly other{other} (assembly root (instance u unit) (instance v other (at (rot-z 90))))");
    let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let said: Vec<&str> = d.asserts.iter().filter(|a| a.name.contains("/laid/")).map(|a| a.name.as_str()).collect();
    assert_eq!(said, ["wiring:other/loom/laid/one"]);
    let alone = machine("(assembly root (instance u unit))").unwrap().0[0].1;
    assert_eq!(d.assembly("unit").unwrap().wirings[0].wires[0].length, alone);
}

/// How far a wire runs from one thing that holds it to the next: along it, a tie round it in the air holding nothing, and
/// asked by `(held every MM)` or else named.
#[test]
fn a_long_run_that_nothing_holds_is_said() {
    let far = "(instance a box2 (at (move -50 30 0))) (instance b box2 (at (move 450 30 0))) (instance m mount (axes (origin 100 -15 0) (x 0 1 0) (z 1 0 0)))";
    let of = |clauses: &str| wired(&format!("{far} (wiring loom {clauses})"));
    let (d, w) = of("(wire bare a/p/+ b/p/+ (pvc-wire 20)) (tied 250 bare) (wire tied a/p/- b/p/- (pvc-wire 20) m)");
    let u = |w: &crate::wiring::Wiring, k: usize| w.wires[k].unheld.clone().unwrap();
    let bare = u(&w, 0);
    assert!((bare.mm - w.wires[0].length).abs() < 1e-6 && bare.between == ["a/p", "b/p"], "{bare:?}");
    let tied = u(&w, 1);
    assert!(tied.mm > 340. && tied.mm < w.wires[1].length - 140. && tied.between == ["m", "b/p"], "{tied:?} of {}", w.wires[1].length);
    let named: Vec<String> = d.wires_unheld().into_iter().map(|w| w.0).collect();
    assert_eq!(named, ["root/loom/bare", "root/loom/tied"]);

    let (mut d, _) = of("(held every 400mm) (wire bare a/p/+ b/p/+ (pvc-wire 20)) (wire tied a/p/- b/p/- (pvc-wire 20) m)");
    assert!(d.wires_unheld().is_empty(), "it is asked");
    assert!((claimed(&d, "wiring:root/loom/held") - (400. - bare.mm)).abs() < 2., "{}", bare.mm);
    let text = &d.asserts.iter().find(|a| a.name == "wiring:root/loom/held").unwrap().text;
    assert!(text.contains("'bare' runs the farthest") && !text.contains("Also over it"), "{text}");
    d = of("(held every 200mm) (wire bare a/p/+ b/p/+ (pvc-wire 20)) (wire tied a/p/- b/p/- (pvc-wire 20) m)").0;
    assert!(d.asserts.iter().any(|a| a.name == "wiring:root/loom/held" && a.text.contains("Also over it: 'tied'")));
    assert!(no("(wiring loom (held every 0))").contains("more than 0"));
    // How far a wire that is refused runs is not known: a no of another stands, a yes does not.
    for (every, open) in [("900mm", true), ("400mm", false)] {
        let wires = "(wire bare a/p/+ b/p/+ (pvc-wire 20)) (wire short a/p/- b/p/- (pvc-wire 20) (length 100))";
        let text = format!("{PARTS} (assembly root (instance deck deck) {far} (wiring loom (held every {every}) {wires}))");
        let d = Doc::load_str_in(&CORE, &text, "t", Path::new("."), &[]).unwrap();
        assert!(d.asserts.iter().any(|a| a.name == "wiring:root/loom/laid/short"));
        let Claim::Value(v, ..) = d.asserts.iter().find(|a| a.name == "wiring:root/loom/held").unwrap().claim else { panic!("a value") };
        let refused = d.solves_read(&[v]).iter().any(|&i| d.guard_over(i, &d.load_ctx()).is_some_and(|g| g.is_err()));
        assert_eq!(refused, open, "{every}");
        assert!(d.wires_unheld().is_empty(), "it is asked");
    }

    // A frame in empty space holds nothing. One in a wall, with the wire in its hole, does.
    let held = |x: f64| {
        let wall = "(body wall (shape (subtract (box-bounds -2 2 -20 0 0 40) (move (extrude-x (circle-2d 1.4) -5 5) 0 -15 16))) (frame hole (at (rot-y 90) (move 0 -15 16))) (frame air (at (rot-y 90) (move 100 -15 16))))";
        let text = format!(
            "{PARTS} {wall} (assembly root (instance deck deck) {far} (instance wall wall (at (move {x} 0 0))) (wiring loom (held every 300mm) (wire one a/p/+ b/p/+ (pvc-wire 20) (held wall/{}))))",
            if x > 150. { "hole" } else { "air" }
        );
        let d = Doc::load_str_in(&CORE, &text, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{} {:?}", e.message, e.hint));
        let text = d.asserts.iter().find(|a| a.name == "wiring:root/loom/held").unwrap().text.clone();
        (claimed(&d, "wiring:root/loom/held"), text)
    };
    let (in_wall, in_air) = (held(200.), held(100.));
    assert!(in_wall.0 > 0. && !in_wall.1.contains("Not counted"), "{in_wall:?}");
    assert!(in_air.0 < 0. && in_air.1.contains("Not counted, as nothing of its part is drawn round the wire there: '(held wall/air)'"), "{in_air:?}");
    let (d, _) = of("(held every 300mm) (wire one a/p/+ b/p/+ (pvc-wire 20) (held (at (rot-y 90) (move 200 -15 16))))");
    let text = &d.asserts.iter().find(|a| a.name == "wiring:root/loom/held").unwrap().text;
    assert!(text.contains("Not counted, as it is no part's frame (name the part's own, (held PATH/FRAME))"), "{text}");
}

/// A wire weighs what its make says a metre does. The leads of a part whose mass is published are in that already.
#[test]
fn a_wire_weighs_what_its_make_says() {
    let grams = |part: &str, from: &str, make: &str| {
        let motor = PARTS.split("(body motor ").nth(1).unwrap();
        let src = format!(
            "{PARTS} (body motor2 {part} {motor} (body lug (shape (box-bounds -2 2 -2 2 0 4)) (port l (at (move 0 0 4)) (pins 1) (lead 2)))
             (assembly root (instance m motor2) (instance l lug (at (rot-x -90) (move -3 -60 10))) (instance k lug (at (rot-x 90) (move 20 0 10))) (wiring w (wire x {from} l/l {make})))"
        );
        let mut d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
        let wire = d.assembly("root").unwrap().wirings[0].wires[0].clone();
        let item = d.items("root/w/x").unwrap().remove(0);
        let (rho, _) = materials::mass_density(&mut d, "x", &item.attrs, None).unwrap().expect("it has a weight");
        let drawn = d.g.as_const(rho).unwrap() * std::f64::consts::PI * wire.make.radius.powi(2) * wire.length;
        (drawn, wire.make.weight * wire.length / 1000.)
    };
    for (part, from, make, counted) in
        [("", "k/l", "(pvc-wire 20)", true), ("(attr density 7.8g/cm3)", "m/coil/+", "(supplied)", true), ("(attr mass 300g)", "m/coil/+", "(supplied)", false)]
    {
        let (drawn, says) = grams(part, from, make);
        assert!(says > 0.05 && (drawn - if counted { says } else { 0. }).abs() < 1e-9, "{part} {make}: {drawn} g, {says} g by its make");
    }
    // One that does not lie is drawn as a guess, and that is not weighed.
    let src = format!("{UNIT} (assembly root (instance u unit) (instance v other (at (move 0 90 0))))").replace(
        "(assembly root",
        &format!("(assembly other{} (assembly root", UNIT.split_once("(assembly unit").unwrap().1.replace("(fep-wire 24)", "(fep-wire 24) (length 50)")),
    );
    let mut d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    for (wire, weighs) in [("root/u/loom/one", true), ("root/v/loom/one", false)] {
        let item = d.items(wire).unwrap().remove(0);
        assert_eq!(materials::mass_density(&mut d, "x", &item.attrs, None).unwrap().is_some(), weighs, "{wire}");
    }
}

#[test]
fn a_ferrule_cannot_hide_a_missing_conductor_from_the_terminal() {
    let parts = PARTS.replacen("(seats 2)", "(seats 2) (takes-wire (awg 24 20) (strip 6mm 7mm))", 1);
    for other in ["", "(wire y a/p/+ b/q/b (fep-wire 18))"] {
        let model = format!(
            r#"{parts}
            (body ferrule (shape (box 2 2 2)) (frame mate (at (rot-x 180))) (frame tip (at)) (frame collar (at (move 0 0 6))) (port wire (at (move 0 0 12))))
            (assembly root (instance a box2) (instance b box2 (at (rot-z 180) (move 0 -80 0)))
             (wiring w (wire x a/p/+ b/q/a (vec 0.5 5 2 1 2 "hookup") (end from ferrule)) {other}))"#
        );
        let error = refused(lies(&model)).unwrap();
        assert!(error.contains("a/p/+") && error.contains("does not say its conductor"), "{error}");
    }
}

#[test]
fn a_terminal_lacks_one_depth_even_when_it_has_two_pins() {
    let check = |pin: &str, strip: &str, wire: u32| {
        let parts = PARTS.replacen("(seats 2)", &format!("(seats 2) (takes-wire (awg 24 20) {strip})"), 1);
        let d = lies(&format!(
            "{parts} (body ferrule (shape (box 2 2 2)) (frame mate (at (rot-x 180))) {pin} (port wire (at (move 0 0 12))))
            (assembly root (instance a box2) (instance b box2 (at (rot-z 180) (move 0 -80 0)))
             (wiring w (wire x a/p/+ b/q/a (fep-wire {wire}) (end from ferrule)) (wire y a/p/- b/p/- (fep-wire 20) (end from ferrule))))"
        ))
        .unwrap();
        let c = d.asserts.iter().find(|a| a.name == "wiring:root/fits").unwrap();
        let Claim::Value(v, ..) = c.claim else { panic!() };
        (d.g.real_value(v).map(|x| x.band.lo), c.text.clone())
    };
    let pin = "(frame tip (at)) (frame collar (at (move 0 0 8)))";
    let guide = "(strip 6mm 7mm)";
    let (room, text) = check(pin, guide, 20);
    assert_eq!(room, None);
    assert!(text.contains("8 mm ferrule pin") && text.contains("7 mm long"), "{text}");
    assert!(check(pin, "(strip 6mm (most 7mm))", 20).0.unwrap() < 0.);
    assert_eq!(check("(frame tip (at))", guide, 20).0, None);
    let (room, text) = check(pin, "", 20);
    assert_eq!(room, None);
    assert_eq!(text.matches("Ask the maker").count(), 1);
    assert!(text.contains("a/p/+") && text.contains("a/p/-"), "{text}");
    assert!(check(pin, "", 18).0.unwrap() < 0.);
    let (room, text) = check(pin, "(strip 8mm)", 16);
    assert!(room.unwrap() < 0. && text.contains("root/a/p/+"), "{text}");
    let translated = "(frame tip (at (move 0 0 8.1))) (frame collar (at (move 0 0 16.1)))";
    assert!(check(translated, "(strip (most 8mm))", 20).0.unwrap() >= 0.);
    assert!(check(pin, "(strip 8mm)", 20).0.unwrap() >= 0.);
    assert!(check("(frame tip (at))", "(ferrules no)", 20).0.unwrap() < 0.);
    let (room, text) = check(pin, "(strip 9mm) (ferrules not-advised)", 20);
    assert!(room.unwrap() >= 0. && text.contains("shorter") && text.contains("Warning"), "{text}");
    // The two at once, of a port that takes one of two contacts: its wire goes by one contact whole, its ferrule by the port.
    let choice = |rest: &str| format!("(seats 2) (takes-wire (contact (awg 24 22)) (contact (awg 20 18)) {rest})");
    let pinned = |rest: &str, wire: u32| {
        let parts = PARTS.replacen("(seats 2)", &choice(rest), 1);
        let d = lies(&format!(
            "{parts} (body ferrule (shape (box 2 2 2)) (frame mate (at (rot-x 180))) {pin} (port wire (at (move 0 0 12))))
            (assembly root (instance a box2) (instance b box2 (at (rot-z 180) (move 0 -80 0)))
             (wiring w (wire x a/p/+ b/q/a (fep-wire {wire}) (end from ferrule))))"
        ))
        .unwrap();
        let Claim::Value(v, ..) = d.asserts.iter().find(|a| a.name == "wiring:root/fits").unwrap().claim else { panic!() };
        d.g.real_value(v).map(|x| x.band.lo >= 0.)
    };
    for (rest, wire, fits) in [
        ("(strip 8mm)", 20, Some(true)),
        ("(strip 8mm)", 24, Some(true)),
        ("(strip 8mm)", 16, Some(false)),
        ("(strip 6mm (most 7mm))", 20, Some(false)),
        ("(strip 6mm 7mm)", 20, None),
        ("(ferrules no)", 24, Some(false)),
    ] {
        assert_eq!(pinned(rest, wire), fits, "{rest} {wire}");
    }
}

/// A crimp on a port that forwards a plain frame of an inner part works the same as on the part's own contact:
/// one lug on that underlying contact, shared across wires and aliases, with conflicts and seat counts enforced.
#[test]
fn a_crimp_on_a_forwarded_frame_works_like_its_own_contact() {
    let base = r#"(import "std")
        (body single (shape (box 10 10 2)) (attr material "brass") (frame p (at (move 0 0 1))) (frame a/b (at (move 3 0 1))))
        (body own (shape (box 10 10 2)) (attr material "brass") (port p (at (move 0 0 1)) (pins 1) (seats 1)))
        (body multi (shape (box 10 10 2)) (attr material "brass") (port p (at (move 0 0 1)) (pins 1 2) (pitch 3)))
        (assembly tab (instance pad single) (port p (frame-of pad p)) (port slash (frame-of pad a/b)))
        (assembly tab2 (instance t tab) (port p (frame-of t/pad p)) (port q (frame-of t p)))
        (assembly mid (instance m multi) (frame f (frame-of m p)))
        (assembly mf (instance d mid) (port q (frame-of d f)))
        (body outlet (shape (box 10 10 2)) (attr material "brass") (port p (at (move 0 0 1)) (pins 1) (seats 1)))
        (body lug (shape (subtract (box-bounds -0.9 0.9 -0.9 0.9 -2.5 0.5) (extrude-z (circle-2d 0.3) 0 1))) (attr material "brass") (frame mate (at (rot-x 180))) (port wire (at (move 0 0 0.5)) (pins 1)))
        (body lug2 (shape (subtract (box-bounds -0.9 0.9 -0.9 0.9 -2.5 0.5) (extrude-z (circle-2d 0.3) 0 1))) (attr material "brass") (frame mate (at (rot-x 180))) (port wire (at (move 0 0 0.5)) (pins 1)))"#;

    let run = |a_type: &str, wires: &str| {
        let src = format!("{base} (assembly root (instance a {a_type}) (instance b outlet (at (move -35 0 0))) (instance c outlet (at (move 35 0 0))) (wiring loom {wires}))");
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[])
    };

    // Two wires sharing a 2-way lug on a forwarded frame, compared with the part's own port.
    let two = "(wire w1 a/p b/p/1 (fep-wire 28) (end from lug (ways 2))) (wire w2 a/p c/p/1 (fep-wire 28) (end from lug (ways 2)))";
    let d_fwd = run("tab", two).unwrap_or_else(|e| panic!("{e:?}"));
    let d_own = run("own", two).unwrap_or_else(|e| panic!("{e:?}"));
    let w_fwd = d_fwd.assembly("root").unwrap().wirings[0].clone();
    let w_own = d_own.assembly("root").unwrap().wirings[0].clone();
    assert_eq!(w_fwd.plugs.len(), 1);
    assert_eq!(w_fwd.plugs[0].name, w_own.plugs[0].name);
    assert_eq!(w_fwd.plugs[0].on.iter().map(ToString::to_string).collect::<Vec<_>>(), ["a/pad/p"]);
    assert_eq!(w_fwd.mates.len(), 1);
    assert_eq!(w_fwd.mates[0][0].to_string(), "a/pad/p");
    assert_eq!(claimed(&d_fwd, "wiring:root/seats"), 0.);
    assert_eq!(claimed(&d_own, "wiring:root/seats"), 0.);
    assert!((w_fwd.wires[0].length - w_own.wires[0].length).abs() < 1e-6);

    // Overloaded 1-way lug on a forwarded frame fails seats just like on its own port.
    let one_way = "(wire w1 a/p b/p/1 (fep-wire 28) (end from lug)) (wire w2 a/p c/p/1 (fep-wire 28) (end from lug))";
    let d_over = run("tab", one_way).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(claimed(&d_over, "wiring:root/seats"), -1.);

    // Multi-hop forwarding (both direct `t/pad` and chained `t p`): aliases share one lug on `a/t/pad/p`.
    let aliased = "(wire w1 a/q b/p/1 (fep-wire 28) (end from lug (ways 2))) (wire w2 a/t/p c/p/1 (fep-wire 28) (end from lug (ways 2)))";
    let d_alias = run("tab2", aliased).unwrap_or_else(|e| panic!("{e:?}"));
    let w_alias = d_alias.assembly("root").unwrap().wirings[0].clone();
    assert_eq!(w_alias.plugs.len(), 1);
    assert_eq!(w_alias.plugs[0].on.iter().map(ToString::to_string).collect::<Vec<_>>(), ["a/t/pad/p"]);
    assert_eq!(claimed(&d_alias, "wiring:root/seats"), 0.);

    // Conflicting lug on the same underlying forwarded contact is refused cleanly with file and line.
    let conflict = "(wire w1 a/q b/p/1 (fep-wire 28) (end from lug (ways 2))) (wire w2 a/p c/p/1 (fep-wire 28) (end from lug2 (ways 2)))";
    let err = run("tab2", conflict).err().expect("two lugs on one forwarded contact");
    assert!(err.message.contains("'a/t/pad/p' has lug on it, and this puts lug2 in the same place") && err.line > 0, "{err:?}");

    // Forwarded frame whose name contains '/', and a multi-pin port forwarded through a plain frame.
    let d_slash = run("tab", "(wire w1 a/slash b/p/1 (fep-wire 28) (end from lug))").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(d_slash.assembly("root").unwrap().wirings[0].plugs[0].on[0].to_string(), "a/pad/a/b");
    let d_mf = run("mf", "(wire w1 a/q b/p/1 (fep-wire 28) (end from lug))").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(d_mf.assembly("root").unwrap().wirings[0].plugs[0].on[0].to_string(), "a/d/m/p");
}

/// Check the wire before the router samples its first bend or the reader allocates all its cores.
#[test]
fn a_make_with_numbers_out_of_range_is_refused_cleanly() {
    for (make, want) in [
        ("(wire-make 1e-235 5 1 1 2 \"wire\")", "wire 'w1' has a radius too small"),
        ("(vec 0.5 inf 1 1 inf \"wire\")", "finite"),
        ("(vec 0.5 5 inf 0 0 \"flat\" (vec \"flat\" 2 1))", "finite"),
        ("(vec 0.5 5 1 1 2 \"wire\" (vec \"cores\" 1e20))", "cores"),
    ] {
        let src = format!(
            "(import \"std\")\n\
             (body outlet (shape (box 10 10 2)) (attr material \"brass\") (port p (at (move 0 0 1)) (pins 1)))\n\
             (assembly root (instance a outlet (at (move -20 0 0))) (instance b outlet (at (move 20 0 0)))\n\
               (wiring loom (wire w1 a/p/1 b/p/1 {make})))"
        );
        let err = Doc::load_str_in(&CORE, &src, "bad.ink", Path::new("."), &[]).err().expect(make);
        assert!(err.file == "bad.ink" && err.line == 4 && err.message.contains(want), "{make}: {err:?}");
    }
}

#[test]
fn round_contacts_meet_by_radius_and_depth_even_when_names_agree() {
    let met = |r: f64, depth: f64, pose: &str, order: &str| {
        let src = format!(
            r#"(import "std")
            (body plug (shape (box 8 8 2)) (port p (at) (pins (pin + (ring 1.05)) (pin - (ring 2.75 2)) (pin s (ring 2.75 4)))))
            (body jack (shape (box 8 8 2)) (port p (at) (pins (pin - (ring {r})) (pin + (at (move 0 2.75 {depth}))) (pin s (ring 2.75 -4)))))
            (assembly m (instance a plug) (instance b jack (at (rot-x 180) {pose})) (wiring w (mate {order})))"#
        );
        let d = lies(&src).unwrap_or_else(|e| panic!("{e:?}"));
        let claim = format!("wiring:m/w/mates/{}", order.split_whitespace().next().unwrap());
        let pairs = &d.assembly("m").unwrap().wirings[0].mates;
        (claimed(&d, &claim) > 0., pairs.iter().map(|[a, b]| format!("{} {}", a.at, b.at)).collect::<Vec<_>>())
    };
    for order in ["a/p b/p", "b/p a/p"] {
        let (ok, mut pairs) = met(1.05, -2., "(rot-z 37)", order);
        assert!(ok);
        pairs.sort();
        assert_eq!(pairs, ["p/+ p/-", "p/- p/+", "p/s p/s"]);
        for (r, z, pose) in [(1.25, -2., ""), (1.05, -2.1, ""), (1.05, -2., "(move 0.1 0 0)"), (1.05, -2., "(rot-y 1)"), (1.05, -2., "(move 0 0 5)")] {
            assert!(!met(r, z, pose, order).0);
        }
    }
}

#[test]
fn a_bend_too_large_to_sample_leaves_the_wire_unlaid() {
    let src = r#"(import "std")
        (body tab (shape (box 10 10 2)) (port p (at (move 0 0 1)) (pins 1)))
        (assembly root (instance a tab) (instance b tab (at (move 35 0 0)))
            (wiring loom (wire w1 a/p b/p (vec 0.5 1e25 1 1 2 "wire"))))"#;
    let d = Doc::load_str_in(&CORE, src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(d.asserts.iter().any(|a| a.name == "wiring:root/loom/laid/w1"));
}

#[test]
fn a_ring_has_no_single_wire_end() {
    let src = r#"(import "std")
        (body a (shape (box 6 6 6)) (port p (at) (pins (pin shield (ring 2)))))
        (body b (shape (box 6 6 6)) (port p (at)))
        (assembly m (instance x a) (instance y b (at (move 50 0 0)))
            (wiring w (wire one x/p/shield y/p (pvc-wire 24))))"#;
    assert!(refused(lies(src)).unwrap().contains("give the wire a point terminal"));

    for (housing, contact, want) in [("(ring 2)", "(at)", "give the wire a point terminal"), ("(at)", "(ring 2)", "needs a point terminal")] {
        let named = format!(
            r#"(import "std")
            (body tip (shape (box 2 2 2)) (port wire (at) (pins (pin w {contact})) (takes-wire (awg 24 20))))
            (body a (shape (box 6 6 6)) (port p (at) (pins (pin shield {housing})) (crimp tip)))
            (body b (shape (box 6 6 6)) (port p (at)))
            (assembly m (instance x a) (instance y b (at (move 50 0 0)))
                (wiring w (wire one x/p/shield y/p (pvc-wire 24) (end from tip))))"#
        );
        assert!(refused(lies(&named)).unwrap().contains(want));
    }
}

#[test]
fn a_passed_on_pin_keeps_the_axis_of_its_own_port() {
    let src = r#"(import "std")
        (body plug (shape (box 6 6 6)) (port p (at) (pins (pin + (ring 1.05)) (pin - (ring 2.75 1)))))
        (body jack (shape (box 6 6 6)) (port p (at) (pins (pin c (ring 1.05)) (pin s (at (move 0 2.75 -1))))))
        (assembly socket (instance i jack) (port s (frame-of i p/s)) (port c (frame-of i p/c)))
        (assembly m (instance a plug) (instance b socket (at (rot-x 180) (rot-z 37)))
            (wiring w (mate a/p/- b/s) (mate b/c a/p/+)))"#;
    let d = lies(src).unwrap();
    assert!(claimed(&d, "wiring:m/w/mates/a/p/-") > 0.);
    assert!(claimed(&d, "wiring:m/w/mates/b/c") > 0.);
    assert_eq!(d.assembly("m").unwrap().wirings[0].mates.len(), 2);
}

#[test]
fn an_axial_point_is_not_a_ring() {
    let d = lies(
        r#"(import "std")
        (body plug (shape (box 6 6 6)) (port p (at)))
        (body jack (shape (box 6 6 6)) (port p (at (rot-x 180)) (pins (pin c (ring 1.05)))))
        (assembly m (instance a plug) (instance b jack) (wiring w (mate a/p b/p)))"#,
    )
    .unwrap();
    assert!(claimed(&d, "wiring:m/w/mates/a/p") < 0.);
    let text = &d.asserts.iter().find(|a| a.name == "wiring:m/w/mates/a/p").unwrap().text;
    assert!(text.contains("a/p") && text.contains("is an axial point") && text.contains("2.1 mm") && text.contains("(ring 1.05)"), "{text}");
}

#[test]
fn explicit_mates_occupy_seats_on_both_halves() {
    for (seats, room) in [("", -1.), ("(seats 2)", 0.)] {
        for (inside, outside) in
            [("", "(mate a/p u/j/p) (mate b/p u/out)"), ("", "(mate u/out a/p) (mate u/out b/p)"), ("(instance a plug) (wiring inner (mate a/p j/p))", "(mate u/out b/p)")]
        {
            let src = format!(
                r#"(import "std")
                (body jack (shape (box 4 4 4)) (port p (at) {seats}))
                (body plug (shape (box 4 4 4)) (port p (at (rot-x 180))))
                (assembly unit (instance j jack) (port out (frame-of j p)) {inside})
                (assembly root (instance u unit) (instance a plug) (instance b plug) (wiring w {outside}))"#
            );
            let d = lies(&src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
            assert_eq!(claimed(&d, "wiring:root/seats"), room);
            if room < 0. {
                let text = &d.asserts.iter().find(|a| a.name == "wiring:root/seats").unwrap().text;
                assert!(text.contains("root/u/j/p/p takes 1") && text.contains("/a/p/p") && text.contains("/b/p/p"), "{text}");
            }
        }
    }
}
