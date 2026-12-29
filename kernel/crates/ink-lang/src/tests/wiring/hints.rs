//! What a refusal says to write is what a wiring takes.
use super::*;

/// The texts in a source, without its comments and its tests.
fn texts(src: &str) -> Vec<String> {
    let src = src.split("#[cfg(test)]").next().unwrap();
    let mut out = Vec::new();
    for line in src.lines().filter(|l| !l.trim_start().starts_with("//")) {
        let (mut open, mut text, mut chars) = (false, String::new(), line.chars());
        while let Some(c) = chars.next() {
            match c {
                '\\' if open => text.extend(chars.next()),
                '"' if open => out.push(std::mem::take(&mut text)),
                _ if open => text.push(c),
                _ => {}
            }
            open ^= c == '"';
        }
    }
    out
}

/// The lines of `src` from the one that has `from` to the one that has `to`.
fn between(src: &str, from: &str, to: &str) -> String {
    let start = src.find(from).unwrap_or_else(|| panic!("no '{from}'"));
    let end = src[start..].find(to).unwrap_or_else(|| panic!("no '{to}' after '{from}'"));
    src[start..start + end].to_string()
}

/// Each `(word ...)` in a text.
fn forms(text: &str) -> Vec<String> {
    let starts = text.match_indices('(').filter(|(i, _)| text[i + 1..].starts_with(|c: char| c.is_ascii_lowercase()));
    let form = |(i, _): (usize, &str)| {
        let mut deep = 0;
        let end = text[i..].find(|c| {
            deep += i32::from(c == '(') - i32::from(c == ')');
            deep == 0
        })?;
        Some(text[i..=i + end].to_string())
    };
    starts.filter_map(form).collect()
}

/// Every form that a refusal of a wire offers is one its author can write there: each is written, as the wiring says it, in
/// a model, and that loads. One that is said and is not here has yet to be tried.
#[test]
fn what_a_refusal_says_to_write_can_be_written() {
    let (route, holds) = (include_str!("../../services/route.rs"), include_str!("../../services/route/holds.rs"));
    let solver = [
        between(route, "fn cramped(", "impl Doc {"),
        between(route, "fn route_tangled(", "fn route_named("),
        between(holds, "fn pack(", "/// A smooth run"),
        between(holds, "fn route_places(", "\n#[cfg(test)]"),
        include_str!("../../services/route/solids.rs").to_string(),
        include_str!("../../services/route/mend.rs").to_string(),
    ];
    let own = [include_str!("../../build/wiring/guided.rs"), include_str!("../../build/wiring/free.rs"), include_str!("../../build/wiring/parted.rs")];
    let anew = |text: String| crate::build::wiring::said_anew(InkError::msg(text)).message;
    let said = solver.iter().flat_map(|s| texts(s)).map(anew).chain(own.iter().flat_map(|s| texts(s)));
    let mut said: Vec<String> = said.flat_map(|t| forms(&t)).collect();
    said.sort();
    said.dedup();
    assert!(said.len() > 10, "{said:?}");

    // Each as it is said, what is written for it, and a model it is in.
    let two = |more: &str, clauses: &str| format!("{PARTS} (assembly root {TWO} (wiring w (wire x a/p/+ b/p/+ (fep-wire 24) {more}) {clauses}))");
    let step = |written: &str| two(written, "");
    let clause = |written: &str| two("(spare 5)", &format!("(wire y a/p/- b/p/- (fep-wire 24) (spare 5)) {written}"));
    let port = |written: &str| {
        format!(
            "(import \"std\") (body it (shape (box-bounds -5 5 -5 5 -5 0)) (port p (at) {written})) (assembly root (instance a it) (instance b it (at (rot-y 180) (move 0 0 60))) (wiring w (wire x a/p b/p (fep-wire 24))))"
        )
    };
    let hold = |written: &str| {
        format!(
            "{PARTS} (body rest (shape (box-bounds -10 10 -2 0 -4 4)) (hold on (at) (grip 6) {written})) (assembly root {TWO} (instance r rest (at (rot-x 90) (rot-z 90) (move 0 0 4))) (wiring w (wire x a/p/+ b/p/+ (fep-wire 24) r)))"
        )
    };
    let cable = |written: &str| {
        let (made, strip) = if written.starts_with("(vec") { (written, "(strip to 45)") } else { ("(vec \"core\" (fep-wire 24))", written) };
        let make = format!("(concat (vec 1.8 12 14 60 200 \"2 x 24\") (vec (vec \"cores\" \"r\" \"k\") {made}))");
        let (from, to) = if strip.starts_with("(strip from") { (["b/p/+", "c/p/-"], ["a/p/+", "a/p/-"]) } else { (["a/p/+", "a/p/-"], ["b/p/+", "c/p/-"]) };
        format!(
            "{PARTS} (assembly root {TWO} (instance c box2 (at (move 20 30 0))) (wiring w (clearance 0.2) (wire x {make} (cores (r {} {}) (k {} {})) {strip})))",
            from[0], to[0], from[1], to[1]
        )
    };
    let chain = |written: &str| {
        let [make, clamp, within] =
            [("(vec \"moving", "(vec \"moving-bend\" 20)"), ("(fit", ""), ("(within", "")].map(|(is, or)| if written.starts_with(is) { written } else { or });
        crate::tests::guided::in_chain(
            &format!("(cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180))) {clamp}"),
            &format!(
                "(wiring w (wire x low/p/a high/p/a (concat (wire-make 1.5 12 10 100 200) (vec {make})) chain) (wire y low/p/b high/p/b (wire-make 1.5 12 10 100 200 (vec \"moving-bend\" 20)) chain) {within})"
            ),
        )
    };
    let joint = |written: &str| {
        format!("(import \"std\") (param u 100 (limits 80 120)) (body it (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
            (assembly root (instance a it (at (rot-y 90))) (instance b it (at (rot-y -90)) (slide x u) {written}) (wiring w (clearance 0.1) (wire x a/p b/p (fep-wire 24) (length 130))))")
    };
    let ended = |written: &str| {
        format!(
            "{PARTS} (assembly root (instance s socket (at (rot-z 180))) (instance b box2 (at (move 0 -70 0) (rot-z 180) (move 0 -20 0))) (wiring w (wire x s/s/+ b/p/+ (fep-wire 24) {written})))"
        )
    };
    let tied = |written: &str| {
        format!(
            "{PARTS} (assembly root {TWO} (instance t0 mount (axes (origin 25 -15 0) (x 0 1 0) (z 1 0 0))) (wiring w (wire x a/p b/p (concat (vec 1.8 12 14 60 200 \"2 x 24\") (vec (vec \"cores\" \"r\" \"k\") (vec \"core\" (fep-wire 24)))) t0 {written})))"
        )
    };
    let clipped = |wire: &str| {
        format!(
            r#"(import "std") (param turn 0 (limits -30 30))
            (def cable (wire-make 1.5 6 10 200 200 (vec "cores" "sig" "v" "g")))
            (body plug (shape (box-bounds -4 4 -2 2 -4 0)) (port p (at) (pins 1 2 3) (pitch 2) (lead 4)))
            (body post (shape (box-bounds -3 3 4 7 -10 10)) (hold clip (at) (grip 6)))
            (assembly swing (instance arm post (at (move 40 0 -10))) (instance servo plug (at (rot-x 180) (move 40 0 60))))
            (assembly root (instance board plug (at (rot-x 180))) (instance leg swing (at) (turn z turn) (limits -30 30))
              (wiring loom {wire}))"#
        )
    };
    let cores = "(cores (sig board/p/1 leg/servo/p/1) (v board/p/2 leg/servo/p/2) (g board/p/3 leg/servo/p/3))";
    let lead = |pins: &str| format!("(wire lead cable {pins} (stretch 90mm) leg/arm/clip)");
    let tried: [(&str, &str, &dyn Fn(&str) -> String); 29] = [
        ("(wire NAME MAKE (cores (CORE FROM TO) ...) ...)", &lead(cores), &clipped),
        ("(cores (CORE FROM TO) ...)", cores, &|pins| clipped(&lead(pins))),
        ("(spare MM)", "(spare 5)", &step),
        ("(length MM)", "(length 160)", &step),
        ("(stretch MM)", "(stretch 160)", &step),
        ("(stretch {l}mm)", "(stretch 160mm)", &step),
        ("(held FRAME)", "(held (at (rot-y 90) (move 0 0 10)))", &step),
        ("(tied MM WIRE ...)", "(tied 50 x y)", &clause),
        ("(lead MM)", "(lead 5)", &port),
        ("(lead {mm}mm)", "(lead 5.5mm)", &port),
        ("(end from|to PART)", "(end from plug)", &ended),
        ("(face MM)", "(face 5)", &hold),
        ("(wide MM)", "(wide 5)", &hold),
        ("(strip {end} MM)", "(strip to 45)", &cable),
        ("(strip {end} 40mm)", "(strip to 40mm)", &cable),
        ("(strip from MM)", "(strip from 45)", &cable),
        ("(strip to MM)", "(strip to 45)", &cable),
        ("(strip {end} FRAME)", "(strip to (at (rot-x 90) (move 35 -20 10)))", &cable),
        ("(strip {end} HOLD)", "(strip to t0)", &tied),
        ("(spare {spare})", "(strip to (at (rot-x 90) (move 35 -20 10))) (spare 5)", &cable),
        ("(vec \"core\" MAKE)", "(vec \"core\" (fep-wire 24))", &cable),
        ("(vec \"core\" \"2\" MAKE)", "(vec \"core\" \"r\" (fep-wire 24)) (vec \"core\" \"k\" (fep-wire 24))", &cable),
        ("(vec \"moving-bend\" MM)", "(vec \"moving-bend\" 20)", &chain),
        ("(fit MM)", "(fit 5)", &chain),
        ("(within CHAIN (rows (WIRE ...) ...))", "(within chain (rows (x y)))", &chain),
        ("(rows (WIRE ...) ...)", "(within chain (rows (x) (y)))", &chain),
        ("(within CHAIN (seat WIRE X Y) ...)", "(within chain (seat x -5 0) (seat y 5 0))", &chain),
        ("(seat WIRE X Y)", "(within chain (seat x -5 0) (seat y 5 0))", &chain),
        ("(limits LOW HIGH)", "(limits 80 120)", &joint),
    ];
    let mut wrong = Vec::new();
    for (form, written, model) in tried {
        let src = model(written);
        assert!(src.contains(written), "{form} is not in its model");
        if !said.iter().any(|s| s == form) {
            wrong.push(format!("{form} is said nowhere"));
        }
        if let Err(no) = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]) {
            wrong.push(format!("{form}: {} | {}", no.message, no.hint.unwrap_or_default()));
        }
    }
    // A clause by its name alone, what a part of a chain has in it, a word that std's own wires take and no wiring reaches, and no forms.
    let named = ["(wiring ...)", "(port ...)", "(tied ...)", "(cable-chain ...)", "(drive NAME (cable-chain ...))", "(rows ROW ...)"];
    let other = [
        "(attr cable-chain (data width MM inside MM outside MM cable MM))",
        "(data width MM inside MM outside MM cable MM)",
        "(vec KIND FRAME SHAPE)",
        "(igus, Tsubaki)",
        "(short at {})",
        "(too tight at {})",
    ];
    let left = said.iter().map(String::as_str).filter(|s| !tried.iter().any(|t| t.0 == *s) && !named.contains(s) && !other.contains(s));
    wrong.extend(left.map(|s| format!("{s} is said, and not tried")));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Of an end that stands just off the part behind it, the pin is named, whichever way round the wire is laid, and that the
/// part is behind it; and as far as it says to move that end, it lies.
#[test]
fn an_end_too_near_the_part_behind_it_is_moved_as_far_as_is_said() {
    let model = |off: f64, wire: &str| {
        let src = format!(
            "(import \"std\") (body housing (shape (box-bounds -4 4 -1.3 1.3 0 14))) (assembly held (instance housing housing) (port back (at (move 0 0 {})) (pins a b) (pitch 4) (lead 1)))
             (body far (shape (box-bounds -8 8 -8 8 0 10)) (port p (at (rot-x 180)) (pins a b) (pitch 4) (lead 2)))
             (assembly root (instance h held) (instance f far (at (move 20 0 80))) (wiring w (clearance 0.2) {wire}))",
            14.0 + off
        );
        refused(lies(&src))
    };
    let cable = "(concat (vec 1.8 12 14 60 200) (vec (vec \"cores\" \"r\" \"k\") (vec \"core\" (fep-wire 24))))";
    for wire in ["(wire x h/back/a f/p/a (fep-wire 24))".to_string(), format!("(wire x {cable} (cores (r f/p/a h/back/a) (k f/p/b h/back/b)) (strip from 25) (strip to 25))")] {
        let said = model(0.3, &wire).expect("it is too near");
        assert!(said.contains("no way out at its end at h/back/a: the part") && said.contains("h/housing' is right behind it"), "{said}");
        let more = said.split("move that end ").nth(1).unwrap_or_else(|| panic!("{said}")).split(' ').next().unwrap();
        assert_eq!(model(0.3 + more.parse::<f64>().unwrap(), &wire), None);
    }
}

/// A bare wire on a pin has that pin in its way: moving the part it ends on mends nothing, and what goes on the pin does.
#[test]
fn what_is_in_the_way_of_the_part_it_ends_on_is_not_to_be_moved() {
    let model = |from: &str, to: &str, own: &str, beside: &str| {
        let board = "(body board (shape (min (box 20 60 1.6) (move (box 2.5 2.5 2.5) 0 0 -2) (move (box 0.64 0.64 6) 0 0 -6)))";
        let src = format!(
            "(import \"std\") {board} (port j (at (rot-x 180) (move 0 0 -3.25)) (pins 1)))
             (body cap (shape (subtract (box-bounds -2 2 -2 2 0 10) (box-bounds -0.5 0.5 -0.5 0.5 -1 7))) (frame mate (at)) (port wires (at (move 0 0 10)) (pins 1)))
             (body pad (shape (box 5 5 2)) (port lug (at (move 0 0 1))))
             (assembly root (instance esp board) (instance pad pad (at (move 30 15 -40))) {beside} (wiring leads (wire test {from} {to} (fep-wire 28) {own})))"
        );
        refused(lies(&src))
    };
    let said = model("esp/j", "pad/lug", "", "").expect("the pin is in its way");
    assert!(said.contains("belongs to the part the wire ends on") && said.contains("(end from|to PART)") && !said.contains("move that part"), "{said}");
    assert_eq!(model("esp/j", "pad/lug", "(end from cap)", ""), None);
    // What is another's is to be moved.
    let said = model("pad/lug", "far/lug", "", "(instance far pad (at (move 90 15 -40))) (instance lid pad (at (move 30 15 -37)))").expect("the lid is in its way");
    assert!(said.contains("'root/lid'") && said.contains("move that part") && !said.contains("the part the wire ends on"), "{said}");
}

#[test]
fn the_suggested_plug_takes_the_wire_clear_of_its_header() {
    let dir = Scratch::new("plug-hint");
    std::fs::write(
        dir.join("plug.ink"),
        r#"(import "std")
        (body part (shape (box-bounds -5 5 -3 3 0 7))
          (port mate (at (rot-x 180)) (pins a b) (pitch 6))
          (port wires (at (move 0 0 7)) (pins a b) (pitch 6) (lead 2)))"#,
    )
    .unwrap();
    let model = |imports: &str, attr: &str, ends: &str, clause: &str| {
        let src = format!(
            r#"{imports} {FITTED}
            (body post (shape (box-bounds -9 9 -5 5 -4 4)) {attr} (port s (at) (pins a b) (pitch 6)))
            (assembly root (instance h post) (instance t top) (wiring w (wire x {ends} (fep-wire 24) {clause})))"#
        );
        let d = Doc::load_str_in(&CORE, &src, "t", &dir, &[]).unwrap_or_else(|e| panic!("{}: {src}", e.message));
        d.asserts.iter().filter(|a| a.name.contains("/laid/")).map(|a| a.text.clone()).collect::<Vec<_>>().join(" ")
    };
    let attr = r#"(attr plug-for-s (vec "plug.ink" "ph"))"#;
    let ends = "t/p/a h/s/a";
    let unknown = model("", "", ends, "");
    assert!(unknown.contains("no mating plug is listed") && !unknown.contains("(end to"), "{unknown}");
    let said = model("", attr, ends, "");
    let words = forms(&said);
    let import = words.iter().find(|s| s.starts_with("(import ")).unwrap_or_else(|| panic!("{said}"));
    let end = words.iter().find(|s| s.starts_with("(end ")).unwrap_or_else(|| panic!("{said}"));
    assert_eq!(end, "(end to ph.part)");
    assert_eq!(model(import, attr, ends, end), "");
    let alias = import.replace("as ph", "as other");
    let reverse = model(&alias, attr, "h/s/a t/p/a", "");
    assert!(reverse.contains("(end from other.part)") && !reverse.contains("(import "), "{reverse}");
}

/// A wire that is short only where Ink seated it in a chain is told so, and one proven too short that it is.
#[test]
fn a_wire_short_where_ink_seated_it_is_not_called_too_short() {
    let said = |long: f64| {
        let src = crate::tests::guided::in_chain(
            "(cable-chain link 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180)))",
            &format!("(wiring w (wire x low/p/b high/p/b (wire-make 1 8 10 100 200) chain (length {long})))"),
        );
        let d = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
        d.asserts.iter().find(|a| a.name.ends_with("/laid/x")).unwrap_or_else(|| panic!("{long} mm lies")).text.clone()
    };
    let open = said(535.);
    assert!(open.contains(" mm short in the place Ink chose for it in 'chain', and may fit nearer the inside of the bend: it has "), "{open}");
    assert!(!open.contains("too short") && open.contains("(within CHAIN (seat WIRE X Y) ...)"), "{open}");
    let proven = said(500.);
    assert!(proven.contains("too short: it has ") && !proven.contains("Ink chose"), "{proven}");
}
