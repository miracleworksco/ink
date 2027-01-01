//! Material the cells' samples miss beside a face they see: a layer on the face, however the union
//! that joins it is written and however the face turns or curves, and a tie across a slot,
//! however fine and however it turns. Each is told, or held by the cells: never settled as the
//! part without it.
//!
//! Each full sweep includes every case and control in its everyday subset, so the slow
//! build leaves out those subset tests.
//!
//! The layers here are real material (their fields below 0). A region where a field is 0, as
//! `(sqrt (max 0 f))` leaves inside f, is air (`ink_core::sign`); the sliver walk still tells
//! those it reads (ink-ext/tests/sim/).

use ink::lang::Doc;
use ink::sim;
use ink_ext as ink;
use std::path::Path;

#[path = "cli/roots.rs"]
mod roots;
use roots::ROOT;

struct Read {
    value: f64,
    /// What the cells hold, less what they drop as slivers.
    volume: f64,
    why: Vec<String>,
}

fn read(src: &str, res: f64) -> Read {
    let doc: Doc = ink::load_str(&format!("(import \"std\")\n{src}"), "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let mut doc = doc;
    let sol = sim::run_study(&mut doc, &ctx, "s", Some(res), 1e-6).unwrap_or_else(|e| panic!("{e:?}\n{src}")).0;
    let r = &sol.report;
    let mut why: Vec<String> = r.incomplete.iter().map(|e| e.reason(r)).collect();
    why.extend(r.thin_left.map(|t| format!("thin left {t:?}")));
    why.extend(r.material_left.map(|t| format!("material left {t:?}")));
    Read { value: sol.max_nodal().map_or(f64::NAN, |m| m.value), volume: r.volume - r.sliver_volume, why }
}

fn study(shape: &str, fix: &str, tip: &str) -> String {
    format!("(study s (shape {shape}) (elastic (E 200000MPa) (nu 0.3)) (fix root {fix}) (load tip (force 0 0 -0.01N) (region {tip})) (res 0.25))")
}

fn turned(f: &str, rz: f64, rx: f64) -> String {
    if rz == 0.0 && rx == 0.0 { f.to_string() } else { format!("(move (rotate-x (rotate-z {f} {rz}) {rx}) 0.3 1.7 1.3)") }
}

/// A part, or a part with a layer: its name, shape, fix, load region, and the volume the layer
/// adds to the nearest part before it that adds none.
type Case = (String, String, String, String, f64);

/// Four solves at a time, each on a thread of its own: a solve inside a rayon job is stolen into
/// by the others, and overflows its stack.
fn each<T: Sync, R: Send>(xs: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: Vec<std::sync::Mutex<Option<R>>> = xs.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|sc| {
        for _ in 0..4 {
            let work = || {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(x) = xs.get(i) else { break };
                    *out[i].lock().unwrap() = Some(f(x));
                }
            };
            std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(sc, work).unwrap();
        }
    });
    out.into_iter().map(|m| m.into_inner().unwrap().unwrap()).collect()
}

/// Every bare part settled, and every layer told or held: none settled as the part without it.
fn check(cases: Vec<Case>) {
    let got = each(&cases, |c| read(&study(&c.1, &c.2, &c.3), 0.25));
    let (mut bare, mut wrong) = (f64::NAN, Vec::new());
    for (c, g) in cases.iter().zip(&got) {
        if c.4 == 0.0 {
            bare = g.volume;
            if !g.why.is_empty() {
                wrong.push(format!("refused, {}: {:?}: {}", c.0, g.why, c.1));
            }
        } else if g.why.is_empty() && g.volume < bare + 0.5 * c.4 {
            wrong.push(format!("settled as the bare part, {}: holds {} of {bare} + {}: {}", c.0, g.volume, c.4, c.1));
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), cases.len(), wrong.join("\n"));
}

fn steep(b: &str) -> String {
    format!("(* 1000 {b})")
}

/// Bars 8 long and 0.5 deep, their under face 0.0131 above a sample plane, a layer under it.
fn narrow_bars(widths: &[f64], thick: &[f64], turns: &[(f64, f64)]) -> Vec<Case> {
    let mut out = Vec::new();
    for &(rz, rx) in turns {
        for &w in widths {
            let y = 0.125 + w / 2.0;
            let bar = format!("(move (box 8 {w} 0.5) 4 {y} 0.2631)");
            let (fix, tip) = (turned("(- x 0.1)", rz, rx), turned("(- 7.9 x)", rz, rx));
            out.push((format!("bar {w} wide turned {rz}, {rx}"), turned(&bar, rz, rx), fix.clone(), tip.clone(), 0.0));
            for &t in thick {
                let slab = format!("(move (box 7.8 {w} {t}) 4 {y} {})", 0.0131 - t / 2.0);
                for (form, skin) in [("plain", slab.clone()), ("steep", steep(&slab))] {
                    out.push((
                        format!("{form} layer {t} under a bar {w} wide turned {rz}, {rx}"),
                        turned(&format!("(min {bar} {skin})"), rz, rx),
                        fix.clone(),
                        tip.clone(),
                        7.8 * w * t,
                    ));
                }
            }
        }
    }
    out
}

/// The narrowest bar and the thinner layer, flat and turned about each axis; the slow set every width, thickness
/// and turn.
#[cfg(not(feature = "slow"))]
#[test]
fn a_layer_under_a_narrow_bar_is_told_flat_or_turned() {
    check(narrow_bars(&[0.125], &[0.002], &[(0.0, 0.0), (30.0, 0.0), (0.0, 30.0)]));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_layer_under_a_narrow_bar_is_told_at_every_width_thickness_and_turn() {
    check(narrow_bars(&[0.125, 0.25, 0.375, 0.5], &[0.002, 0.004, 0.0075], &[(0.0, 0.0), (30.0, 0.0), (0.0, 30.0), (20.0, 20.0)]));
}

/// The same under a bar with rounded edges, the layer as wide as its flat.
fn rounded_bars(widths: &[f64], thick: &[f64], turns: &[(f64, f64)]) -> Vec<Case> {
    let mut out = Vec::new();
    for &(rz, rx) in turns {
        for &w in widths {
            let y = 0.125 + w / 2.0;
            let bar = format!("(move (rounded-box 8 {w} 0.5 0.05) 4 {y} 0.2631)");
            let (fix, tip) = (turned("(- x 0.1)", rz, rx), turned("(- 7.9 x)", rz, rx));
            out.push((format!("rounded bar {w} wide turned {rz}, {rx}"), turned(&bar, rz, rx), fix.clone(), tip.clone(), 0.0));
            for &t in thick {
                let skin = steep(&format!("(move (box 7.8 {} {t}) 4 {y} {})", w - 0.1, 0.0131 - t / 2.0));
                out.push((
                    format!("layer {t} under a rounded bar {w} wide turned {rz}, {rx}"),
                    turned(&format!("(min {bar} {skin})"), rz, rx),
                    fix.clone(),
                    tip.clone(),
                    7.8 * (w - 0.1) * t,
                ));
            }
        }
    }
    out
}

#[cfg(not(feature = "slow"))]
#[test]
fn a_layer_under_a_bar_with_rounded_edges_is_told() {
    check(rounded_bars(&[0.25], &[0.002], &[(0.0, 0.0), (30.0, 0.0)]));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_layer_under_a_bar_with_rounded_edges_is_told_at_every_width_thickness_and_turn() {
    check(rounded_bars(&[0.25, 0.5, 2.0], &[0.002, 0.004, 0.0075], &[(0.0, 0.0), (30.0, 0.0), (0.0, 30.0)]));
}

/// Strips narrower than a sample under a bar whose face lies 0.03 into its cells: 0.005 x 0.004
/// and 0.005 x 0.0075 mm, and 0.01 x 0.004 and 0.02 x 0.03 mm.
#[test]
fn a_strip_narrower_than_a_sample_is_told_wherever_it_lies_on_the_face() {
    let bar = "(move (box 8 0.25 0.5) 4 0.25 0.28)";
    let mut cases = vec![("the bar".to_string(), bar.to_string(), "(- x 0.1)".to_string(), "(- 7.9 x)".to_string(), 0.0)];
    for (w, t) in [(0.005, 0.004), (0.005, 0.0075), (0.01, 0.004), (0.02, 0.03)] {
        for y in [0.125 + w / 2.0 + 0.004, 0.2, 0.25, 0.375 - w / 2.0 - 0.004] {
            let strip = steep(&format!("(move (box 7.8 {w} {t}) 4 {y} {})", 0.03 - t / 2.0));
            cases.push((format!("strip {w} x {t} at y = {y}"), format!("(min {bar} {strip})"), "(- x 0.1)".to_string(), "(- 7.9 x)".to_string(), 7.8 * w * t));
        }
    }
    check(cases);
}

/// A skin level across one sample's column of a bar's under face, lapping a flange two samples
/// thick in the next: a layer where it lies, whatever stands beside it and however the three are
/// joined. And two strips either side of a sample's middle, which the middle of both lies between.
#[test]
fn a_layer_level_beside_a_flange_and_strips_about_a_samples_middle_are_told() {
    let bar = "(move (box 8 0.5 0.5) 4 0.375 0.2631)";
    let flange = "(move (box 0.125 0.5 0.125) 2.125 0.375 -0.0494)";
    let ends = || ("(- x 0.1)".to_string(), "(- 7.9 x)".to_string());
    let mut cases = vec![("the bar and its flange".to_string(), format!("(min {bar} {flange})"), ends().0, ends().1, 0.0)];
    for t in [0.0625 / 128.0, 0.002] {
        let skin = steep(&format!("(move (box 0.0725 0.5 {t}) 2.03625 0.375 {})", 0.0131 - t / 2.0));
        for (how, shape) in [("in one union", format!("(min {bar} {skin} {flange})")), ("joined to the flange first", format!("(min {bar} (min {skin} {flange}))"))] {
            cases.push((format!("skin {t} beside the flange, {how}"), shape, ends().0, ends().1, 0.0625 * 0.5 * t));
        }
    }
    cases.push(("the bar".to_string(), bar.to_string(), ends().0, ends().1, 0.0));
    // About y = 0.34375, a sample's middle: each 0.0125 wide, 0.0019 thick, 0.009 to 0.022 off it.
    for t in [0.0019, 0.004] {
        let strips = steep(&format!("(max (- (abs (- (abs (- y 0.34375)) 0.0155)) 0.00625) (- (abs (- x 4)) 3.9) (- (abs (- z {})) {}))", 0.0131 - t / 2.0, t / 2.0));
        cases.push((format!("strips {t} either side of a sample's middle"), format!("(min {bar} {strips})"), ends().0, ends().1, 2.0 * 7.8 * 0.0125 * t));
    }
    check(cases);
}

/// A fillet only a blend makes: of the bar and a field over it everywhere, which comes within the
/// blend's width of the bar's along a line a 16th of a sample wide, an 8th of a sample off the
/// samples' middles. The blend's weight is 0 at every point the samples there read.
/// Everyday the ridge an 8th of a sample past the middle; the slow set that one and its mirror an 8th short of
/// the next.
fn fillets(ridges: &[f64]) {
    let bar = "(move (box 8 0.5 0.5) 4 0.375 0.2631)";
    let s = 0.0625;
    let (fix, tip) = ("(- x 0.1)".to_string(), "(- 7.9 x)".to_string());
    let mut cases = vec![("the bar".to_string(), bar.to_string(), fix.clone(), tip.clone(), 0.0)];
    for &y in ridges {
        let over = format!("(+ {bar} {} (* {} (square (- y {y}))))", 14.0 * s, 512.0 / s);
        // A strip a 240th of a sample in section on each of the bar's two faces across y, 7.9 long.
        cases.push((format!("a blend's ridge at y = {y}"), format!("(smooth-union {bar} {over} {})", 16.0 * s), fix.clone(), tip.clone(), 2.0 * 7.9 * s * s / 240.0));
    }
    check(cases);
}

#[cfg(not(feature = "slow"))]
#[test]
fn a_fillet_a_blend_alone_makes_is_told() {
    fillets(&[0.34375 + 0.0625 / 8.0]);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_fillet_a_blend_alone_makes_is_told_either_side_of_a_samples_middle() {
    fillets(&[0.34375 + 0.0625 / 8.0, 0.40625 - 0.0625 / 8.0]);
}

/// A layer under a bar 4 x 0.5 x 0.5, joined otherwise than by one hard union at the field's root.
fn unions(thick: &[f64]) -> Vec<Case> {
    let mut out = Vec::new();
    let (fix, tip) = ("(- x 0.1)".to_string(), "(- 3.9 x)".to_string());
    let (bar, about) = ("(move (box 4 0.5 0.5) 2 0.25 0.25)", "(move (box 5 1 1) 2 0.25 0.2)");
    let mut add = |name: String, shape: String, extra: f64| out.push((name, shape, fix.clone(), tip.clone(), extra));
    for &t in thick {
        let v = 3.8 * 0.4 * t;
        let slab = format!("(move (box 3.8 0.4 {t}) 2 0.25 {})", -t / 2.0);
        let forms = [("plain", slab.clone()), ("steep", steep(&slab))];
        add("the bar".into(), bar.to_string(), 0.0);
        for (form, skin) in &forms {
            for k in [0.0005, 0.005, 0.05] {
                add(format!("a smooth union over {k}, {form} layer {t}"), format!("(smooth-union {bar} {skin} {k})"), v);
            }
            add(format!("the complement of an intersection, {form} layer {t}"), format!("(neg (max (neg {bar}) (neg {skin})))"), v);
            add(format!("a union grown, {form} layer {t}"), format!("(- (min {bar} {skin}) 0.00001)"), v);
            // The scale is above 0 only near the part: clipped to a box about it, as a shape must be bounded.
            add(format!("a union scaled by a field, {form} layer {t}"), format!("(max (* (+ 2 (* 0.1 x)) (min {bar} {skin})) {about})"), v);
            add(format!("a layer scaled by a field, {form} {t}"), format!("(min {bar} (max (* (+ 2 (* 0.1 x)) {skin}) {about}))"), v);
            add(
                format!("a union of unions, {form} layer {t}"),
                format!("(min (min {bar} (move (box 0.3 0.5 0.7) 0.15 0.25 0.35)) (min (move (box 0.3 0.5 0.7) 3.85 0.25 0.35) {skin}))"),
                v,
            );
        }
        add(format!("a select's layer {t}"), format!("(select (max (- (abs (- x 2)) 1.9) (- (abs (- y 0.25)) 0.2) z (- {} z)) -1 {bar})", -t), v);
        add(
            format!("a slab cut smoothly to a layer {t}"),
            format!("(min {bar} (smooth-subtract (move (box 3.8 0.4 0.2) 2 0.25 -0.1) (move (box 9 3 0.2) 2 0.25 {}) 0.0001))", -0.1 - t),
            v,
        );
        add(
            format!("a layer between the levels of a square, {t}"),
            format!("(min {bar} (max (- (abs (- x 2)) 1.9) (- (abs (- y 0.25)) 0.2) (- (square (+ z {})) {})))", t / 2.0, t * t / 4.0),
            v,
        );
        add(format!("a layer as the product of its faces, {t}"), format!("(min {bar} (max (- (abs (- x 2)) 1.9) (- (abs (- y 0.25)) 0.2) (* 1000 (* z (+ z {t})))))"), v);
        add(
            format!("a lens of two spheres, {t}"),
            format!("(min {bar} (max (move (sphere 400) 2 0.25 {}) (move (sphere 400) 2 0.25 -400) (- (abs (- x 2)) 1.9) (- (abs (- y 0.25)) 0.2)))", 400.0 - t),
            v,
        );
        add("the bar clipped".into(), format!("(max {bar} (- x 3.95) (- (abs (- y 0.25)) 0.24))"), 0.0);
        for (form, skin) in &forms {
            add(format!("a union in a clip, {form} layer {t}"), format!("(max (min {bar} {skin}) (- x 3.95) (- (abs (- y 0.25)) 0.24))"), v);
        }
    }
    out
}

#[cfg(not(feature = "slow"))]
#[test]
fn a_layer_is_told_however_the_union_that_joins_it_is_written() {
    check(unions(&[0.0075]));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_layer_is_told_however_its_union_is_written_at_every_thickness() {
    check(unions(&[0.002, 0.0075, 0.02]));
}

/// A layer on the lower third of a round bar, its outer face a level of another field than the
/// bar's, and one lining a round groove down to half a sample in radius: of `thick`, in grooves of `radii`.
fn curved(thick: &[f64], radii: &[f64]) {
    let (fix, tip) = ("(- x 0.1)".to_string(), "(- 3.9 x)".to_string());
    let rod = "(move (cylinder-x 0.5 4) 2 0 0.5)";
    let mut cases = vec![("a round bar".to_string(), rod.to_string(), fix.clone(), tip.clone(), 0.0)];
    for &t in thick {
        let v = 3.8 * 0.5 * 2.32 * t;
        let sleeve = format!("(max (move (cylinder-x {} 3.8) 2 0 0.5) (- z 0.3))", 0.5 + t);
        for (name, layer) in [
            ("sleeve", sleeve.clone()),
            ("steep sleeve", steep(&sleeve)),
            ("rod of the bar's radius a hair lower", format!("(max (move (cylinder-x 0.5 3.8) 2 0 {}) (- z 0.3))", 0.5 - t)),
            ("sleeve clipped smoothly", format!("(smooth-intersect (move (cylinder-x {} 3.8) 2 0 0.5) (- z 0.3) 0.01)", 0.5 + t)),
        ] {
            cases.push((format!("{name} {t} on a round bar"), format!("(min {rod} {layer})"), fix.clone(), tip.clone(), v));
        }
    }
    for &r in radii {
        let block = format!("(max (move (box 4 2 1) 2 0 -0.5) (neg (cylinder-x {r} 9)))");
        cases.push((format!("a block grooved at radius {r}"), block.clone(), fix.clone(), tip.clone(), 0.0));
        for &t in thick {
            let liner = steep(&format!("(max (move (cylinder-x {r} 3.8) 2 0 0) (neg (cylinder-x {} 9)) z)", r - t));
            cases.push((format!("liner {t} in a groove of radius {r}"), format!("(min {block} {liner})"), fix.clone(), tip.clone(), 3.8 * std::f64::consts::PI * r * t));
        }
    }
    check(cases);
}

/// The thinnest layer, in the widest groove and the one half a sample in radius.
#[cfg(not(feature = "slow"))]
#[test]
fn a_layer_on_a_curved_face_is_told() {
    curved(&[0.0005], &[0.5, 0.03125]);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_layer_on_a_curved_face_is_told_at_every_thickness_and_radius() {
    curved(&[0.0005, 0.002, 0.0075], &[0.5, 0.25, 0.125, 0.0625, 0.03125]);
}

/// The union under a term the field's sign passes through, or keeps rising through: a rising
/// function, a cube, a sum with another field, a mix of two shapes.
#[test]
fn a_layer_is_told_whatever_term_its_union_lies_under() {
    let (fix, tip) = ("(- x 0.1)".to_string(), "(- 3.9 x)".to_string());
    let (bar, about) = ("(move (box 4 0.5 0.5) 2 0.25 0.25)", "(move (box 5 1 1) 2 0.25 0.2)");
    let mut cases: Vec<Case> = vec![("the bar".into(), bar.to_string(), fix.clone(), tip.clone(), 0.0)];
    for t in [0.002, 0.0075] {
        let u = format!("(min {bar} {})", steep(&format!("(move (box 3.8 0.4 {t}) 2 0.25 {})", -t / 2.0)));
        for (name, shape) in [
            ("its exponential less 1", format!("(- (exp {u}) 1)")),
            ("its arctangent", format!("(atan2 {u} 1)")),
            ("its cube", format!("(* {u} {u} {u})")),
            ("its sum with a small field", format!("(+ {u} (* 0.000001 (sin x)))")),
            ("its mix with itself moved", format!("(mix {u} (move {u} 0.0001 0 0) 0.5)")),
            ("its mix with itself along x", format!("(mix {u} {u} (clamp (/ x 4) 0 1))")),
        ] {
            cases.push((format!("a union under {name}, layer {t}"), format!("(max {shape} {about})"), fix.clone(), tip.clone(), 3.8 * 0.4 * t));
        }
    }
    check(cases);
}

/// Layers a row of sample centres lies in: those centres read the layer, not the bar.
fn centred(widths: &[f64], faces: &[f64], thick: &[f64], turns: &[(f64, f64)]) -> Vec<Case> {
    let mut out = Vec::new();
    for &(rz, rx) in turns {
        for &w in widths {
            for &face in faces {
                let bar = format!("(move (box 4 {w} 0.5) 2 {} {})", 0.125 + w / 2.0, face + 0.25);
                let (fix, tip) = (turned("(- x 0.1)", rz, rx), turned("(- 3.9 x)", rz, rx));
                out.push((format!("bar {w} wide, its face at {face}, turned {rz}, {rx}"), turned(&bar, rz, rx), fix.clone(), tip.clone(), 0.0));
                for &t in thick {
                    let slab = format!("(move (box 3.8 {w} {t}) 2 {} {})", 0.125 + w / 2.0, face - t / 2.0);
                    for (form, skin) in [("plain", slab.clone()), ("steep", steep(&slab))] {
                        out.push((
                            format!("{form} layer {t} under a bar {w} wide, face at {face}, turned {rz}, {rx}"),
                            turned(&format!("(min {bar} {skin})"), rz, rx),
                            fix.clone(),
                            tip.clone(),
                            3.8 * w * t,
                        ));
                    }
                }
            }
        }
    }
    out
}

#[cfg(not(feature = "slow"))]
#[test]
fn a_layer_the_sample_centres_lie_in_is_told() {
    check(centred(&[0.25], &[0.034, 0.097], &[0.004], &[(0.0, 0.0), (30.0, 0.0)]));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_layer_the_sample_centres_lie_in_is_told_at_every_face_thickness_and_turn() {
    check(centred(&[0.25, 0.5], &[0.034, 0.0325, 0.097], &[0.002, 0.004, 0.0075], &[(0.0, 0.0), (30.0, 0.0), (0.0, 30.0)]));
}

/// The fork of ink-ext/tests/sim/missed_material.rs: two tines 10 x 4 x 2 on a root, a slot 0.25 wide between
/// them, on 1 mm cells.
fn fork(tie: Option<&str>) -> String {
    let (tied, with) = tie.map_or((String::new(), ""), |t| (format!("(def tie {t})\n"), " tie"));
    format!(
        "(def root (move (box 4 8.25 2) -2 0 0))
(def a (move (box 10 4 2) 5 2.125 0))
(def b (move (box 10 4 2) 5 -2.125 0))
{tied}(study s (shape (min root a b{with})) (elastic (E 200000MPa) (nu 0.3)) (fix wall (- x -3.5)) (load tip (force 0 1N 0) (region (max (- 9.5 x) (- 0 y)))) (res 1))"
    )
}

/// Ties across the slot, by name: none settled as the fork untied.
fn ties(cases: Vec<(String, String)>) {
    let untied = read(&fork(None), 1.0);
    assert!(untied.why.is_empty(), "the fork untied: {:?}", untied.why);
    let got = each(&cases, |c| read(&fork(Some(&c.1)), 1.0));
    let settled = |g: &&Read| g.why.is_empty() && g.value > 0.95 * untied.value;
    let wrong: Vec<String> = cases.iter().zip(&got).filter(|(_, g)| settled(g)).map(|(c, g)| format!("{}: reads {} as untied {}", c.0, g.value, untied.value)).collect();
    assert!(wrong.is_empty(), "{} of {} settled as the fork untied:\n{}", wrong.len(), cases.len(), wrong.join("\n"));
}

fn plain_and_steep(name: String, tie: String) -> [(String, String); 2] {
    [(format!("steep {name}"), steep(&tie)), (name, tie)]
}

/// Rods of square section across the slot, turned about x.
fn rods(sides: &[f64], turns: &[f64], at: &[(f64, f64)]) {
    let mut cases = Vec::new();
    for &side in sides {
        for &turn in turns {
            for &(x, z) in at {
                let rod = format!("(move (rotate-x (box {side} 0.45 {side}) {turn}) {x} 0 {z})");
                cases.extend(plain_and_steep(format!("rod {side} square turned {turn} at x = {x}, z = {z}"), rod.clone()));
                cases.push((format!("rod {side} square held at 0, turned {turn} at x = {x}, z = {z}"), format!("(sqrt (max 0 {rod}))")));
            }
        }
    }
    ties(cases);
}

/// A foil on one tine face stopping short of the other adds thin real material, but does NOT tie
/// the slot: the bounds of a sliver no sample touches overlap both tines, yet following its
/// material (`slivers::Follow`) finds only the tine it is attached to. The study must not refuse
/// the part as "places apart".
#[test]
fn a_one_sided_foil_in_a_slot_is_not_falsely_refused_as_a_tie() {
    // Attached to tine a's face at y = 0.125, extending down into the 0.25 mm slot, stopping 0.1 mm
    // short of tine b at y = -0.125: y in [-0.025, 0.125], 0.15 mm long, 0.002 mm thick at z = 0.3.
    let short_from_a = "(move (box 2 0.15 0.002) 9 0.05 0.3)";
    // The mirror: from tine b's face, stopping 0.1 mm short of tine a.
    let short_from_b = "(move (box 2 0.15 0.002) 9 -0.05 0.3)";
    // Half across the slot from tine a (0.125 mm long).
    let half_from_a = "(move (box 2 0.125 0.002) 9 0.0625 0.3)";
    // Steep variants: field scaled by 1000 so its slope through zero is sharp.
    for (name, foil) in [
        ("foil 0.002 from a, 0.1 short", short_from_a),
        ("foil 0.002 from b, 0.1 short", short_from_b),
        ("foil 0.002 from a, half across", half_from_a),
        ("steep foil 0.002 from a, 0.1 short", &steep(short_from_a)),
    ] {
        let r = read(&fork(Some(foil)), 1.0);
        let places: Vec<_> = r.why.iter().filter(|w| w.contains("places apart")).collect();
        assert!(places.is_empty(), "{name}: falsely refused as tie: {:?}", places);
    }
}

/// A wire a billionth of a sample in radius across the slot, along (1, 2, 3): by its squared
/// distance, which has no slope on its axis, and off every line a probe from a point of it reads
/// along. No probe leading on from it does not end it.
#[test]
fn a_wire_no_probe_leads_on_from_is_not_settled() {
    let (d, rho) = ([1.0f64, 2.0, 3.0].map(|v| v / 14f64.sqrt()), 0.25e-9f64);
    let wire = |x0: f64, z0: f64| {
        let r = [format!("(- x {x0})"), "y".to_string(), format!("(- z {z0})")];
        // Within 0.3 of the slot's middle: its ends in the tines.
        format!(
            "(max (- (abs {}) 1) (- (abs y) 0.3) (- (abs {}) 1) (- (- (+ (square {}) (square {}) (square {})) (square (+ (* {} {}) (* {} {}) (* {} {})))) {}))",
            r[0],
            r[2],
            r[0],
            r[1],
            r[2],
            d[0],
            r[0],
            d[1],
            r[1],
            d[2],
            r[2],
            rho * rho
        )
    };
    ties(vec![("a wire along (1, 2, 3) through (9, 0, 0.3)".to_string(), wire(9.0, 0.3)), ("a wire along (1, 2, 3) through (8.87, 0, 0.0751)".to_string(), wire(8.87, 0.0751))]);
}

#[cfg(not(feature = "slow"))]
#[test]
fn a_rod_across_a_slot_is_told_however_it_turns() {
    rods(&[0.001], &[0.0, 20.0, 45.0], &[(9.0, 0.3)]);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_rod_across_a_slot_is_told_at_every_size_turn_and_place() {
    rods(&[0.001, 0.002, 0.004, 0.008], &[0.0, 5.0, 10.0, 20.0, 30.0, 45.0], &[(9.0, 0.3), (9.03, 0.075), (8.87, 0.55)]);
}

/// Ties finer than any point the walk reads (a 2048th of a 1 mm cell is 0.0005 mm): foils flat,
/// turned and curved, rods, and wires straight and bent, off the lines the walk's points lie on;
/// the foils at each of `heights`, the rods and wires at each of `turns`.
fn finer(thick: &[f64], heights: &[f64], turns: &[f64]) -> Vec<(String, String)> {
    let mut cases = Vec::new();
    for &t in thick {
        for &z in heights {
            cases.extend(plain_and_steep(format!("foil {t} at z = {z}"), format!("(move (box 2 0.45 {t}) 9 0 {z})")));
            cases.extend(plain_and_steep(format!("foil {t} turned 3 at z = {z}"), format!("(move (rotate-x (box 2 0.45 {t}) 3) 9 0 {z})")));
        }
        for &turn in turns {
            cases.extend(plain_and_steep(format!("rod {t} square turned {turn}"), format!("(move (rotate-x (box {t} 0.45 {t}) {turn}) 9.0003 0 0.3003)")));
            cases.extend(plain_and_steep(format!("wire {t} turned {turn}"), format!("(move (rotate-x (cylinder-y {} 0.45) {turn}) 9.0003 0 0.3003)", t / 2.0)));
        }
        cases.extend(plain_and_steep(format!("bent wire {t}"), format!("(tube (vec (vec 9.0003 -0.22 0.3003) (vec 9.0003 0 0.33) (vec 9.0003 0.22 0.3003)) {})", t / 2.0)));
        let curved = format!("(max (- (abs (- (len2 y (+ z 4.7)) 5)) {}) (- (abs (- x 9)) 1) (- (abs y) 0.225) (- -1 z))", t / 2.0);
        cases.extend(plain_and_steep(format!("foil {t} curved at radius 5"), curved));
    }
    cases
}

#[cfg(not(feature = "slow"))]
#[test]
fn a_tie_finer_than_the_walks_finest_readings_is_told() {
    ties(finer(&[0.0001], &[0.30017], &[20.0]));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_tie_finer_than_the_walks_finest_readings_is_told_at_every_thickness() {
    ties(finer(&[0.0005, 0.0003, 0.0001, 0.00003], &[0.3, 0.30017, 0.0751], &[0.0, 20.0]));
}
