use crate::any_has;
use crate::common::*;
use serde_json::Value;

const DISC: &str = "(import \"std\")\n(param gap 6mm)\n\
     (body disc (shape (cylinder-z 5 3)) (attr magnetic (permanent-magnet (cylinder 5mm 3mm) (remanence 1.45))))\n";

/// B on the axis of a 5 x 3 mm disc of 1.45 T, z from its middle, T.
fn disc_axis(z: f64) -> f64 {
    let end = |s: f64| s / 5f64.hypot(s);
    0.725 * (end(z + 1.5) - end(z - 1.5))
}

fn message(d: &Value) -> String {
    format!("{} {}", d["error"]["message"], d["error"]["hint"])
}

#[test]
fn a_placed_and_turned_magnet_is_read_where_it_is() {
    let s = Scratch::new("magnetics-placed");
    // The disc's axis along x, its middle at (10, 0, 0), and the probe 4 mm along it.
    let m = s.model("m.ink", &format!("{DISC}(assembly root (instance d disc (at (rot-y 90) (move 10 0 0))))\n(magnetics f)\n"));
    let d = s.ink(["magnetics", &m, "--points", "[[14,0,0],[11.5,1,0],[11.5,5,0]]"]).ok();
    let p = &d["probes"];
    assert!((num(&p[0]["b_t"][0]) / disc_axis(4.0) - 1.0).abs() < 1e-12 && num(&p[0]["b_t"][2]).abs() < 1e-15, "{}", pretty(&d));
    assert!((num(&p[0]["magnitude_gauss"]) / (1e4 * disc_axis(4.0)) - 1.0).abs() < 1e-9);
    let slope = (disc_axis(4.001) - disc_axis(3.999)) / 2e-6;
    assert!((num(&p[0]["gradient_t_per_m"][0][0]) / slope - 1.0).abs() < 1e-6 && (num(&p[0]["gradient_g_per_cm"][0][0]) / (100.0 * slope) - 1.0).abs() < 1e-6);
    assert!(has_text(&p[1]["refused"], "on its surface") && has_text(&p[2]["refused"], "sharp edge") && p[1]["source"] == "root/d", "{}", pretty(p));
}

fn has_text(v: &Value, text: &str) -> bool {
    v.as_str().is_some_and(|s| s.contains(text))
}

#[test]
fn claims_are_decided_by_their_bands_and_follow_a_param() {
    let s = Scratch::new("magnetics-claims");
    let m = s.model(
        "m.ink",
        &format!(
            "{DISC}(body die (shape (box 1 1 0.2)) (frame face (at)))\n(assembly root (instance d disc (at)) (instance e disc (at (move 0 0 30)))\n\
             \x20 (instance die die (at (move 0 0 (+ 1.5 gap)))))\n\
             (magnetics f (region (box 1 1 0.2) (frame-of root/die face)))\n\
             (require near (max-flux-density f > 0.1))\n(require even (flux-variation f < 1))\n(require straight (flux-tilt f < 20deg))\n\
             (require pull (magnetic-force f > 0.1N (of root/e)))\n"
        ),
    );
    let of = |d: &Value, name: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap().clone();
    let (far, close) = (s.ink(["require", &m]).run().json(), s.ink(["require", &m, "--param", "gap=1.5"]).run().json());
    assert!(of(&far, "near")["verdict"] == "no" && of(&close, "near")["verdict"] == "yes", "{}\n{}", pretty(&far), pretty(&close));
    let near = of(&far, "near");
    // At the die's lower face, 7.4 mm from one disc and 22.6 from the other.
    let (low, high, axis) = (num(&near["band"]["low"]), num(&near["band"]["high"]), disc_axis(7.4) + disc_axis(22.6));
    assert!((num(&near["value"]) / axis - 1.0).abs() < 1e-12 && low <= axis && axis <= high && high / axis < 1.002, "{}", pretty(&near));
    assert!(of(&far, "even")["verdict"] == "yes" && of(&far, "straight")["verdict"] == "yes" && of(&far, "pull")["of"] == "root/e", "{}", pretty(&far));
}

#[test]
fn a_region_too_near_a_magnet_is_unknown_not_decided() {
    let s = Scratch::new("magnetics-near");
    let m = s.model(
        "m.ink",
        &format!("{DISC}(assembly root (instance d disc (at)))\n(magnetics f (region (box 12 12 0.4) (at (move 0 0 3))))\n(require weak (max-flux-density f < 5))\n"),
    );
    let d = s.ink(["require", &m]).run().json();
    let r = &d["requirements"][0];
    assert!(r["verdict"] == "not settled" && has_text(&r["unavailable"], "root/d comes within the ball about the region"), "{}", pretty(&d));
    let d = s.ink(["magnetics", &m]).ok();
    assert!(d["region"]["magnitude_t"]["largest"]["bounds"].is_null() && any_has(&d["warnings"], "nothing bounds"), "{}", pretty(&d));
}

#[test]
fn a_model_that_cannot_be_is_refused_and_says_how_to_fix_it() {
    let s = Scratch::new("magnetics-refused");
    let form = "(magnetics f)\n";
    let two = |at: &str| format!("{DISC}(assembly root (instance a disc (at)) (instance b disc {at}))\n{form}");
    let one = |attr: &str| format!("(import \"std\")\n(body b (shape (box 1 1 1)) (attr magnetic {attr}))\n(assembly root (instance b b (at)))\n{form}");
    for (name, src, want) in [
        ("overlap", two("(at (move 0 0 2.5))"), "share space"),
        ("mirror", two("(at (move 0 0 9) (mirror-x))"), "right-handed"),
        ("none", format!("(import \"std\")\n(body b (shape (box 1 1 1)))\n(assembly root (instance b b (at)))\n{form}"), "is a magnet or a coil"),
        ("unit", one("(current-coil (loop 5mm) (turns 10) (current 3mm))"), "plain number of amperes"),
        ("missing", one("(current-coil (loop 5mm) (current 3))"), "needs (turns N)"),
        ("shape", one("(permanent-magnet (sphere 5mm) (remanence 1))"), "(cylinder R L [BORE-R])"),
        ("size", one("(current-coil (loop 0mm) (turns 10) (current 3))"), "above 0"),
        ("layers", one("(current-coil (solenoid 5 6 9 1.5) (turns 10) (current 3))"), "at least 1 layer"),
        ("other", one("5"), "no magnet or coil"),
    ] {
        let d = s.ink(["magnetics", &s.model(&format!("{name}.ink"), &src)]).run().json();
        assert!(d["ok"] == false && message(&d).contains(want), "{name}: {}", pretty(&d));
    }
}

#[test]
fn a_magnet_its_body_does_not_draw_and_an_open_path_are_warned_of() {
    let s = Scratch::new("magnetics-warned");
    let m = s.model(
        "m.ink",
        "(import \"std\")\n(body thick (shape (cylinder-z 5 4)) (attr magnetic (permanent-magnet (cylinder 5mm 3mm) (remanence 1.45))))\n\
         (body rounded (shape (rounded-box 10 10 5 0.3)) (attr magnetic (permanent-magnet (block 10 10 5) (remanence 1 0 0))))\n\
         (body lead (shape (box 1 1 1)) (attr magnetic (vec (current-coil (path (vec 0 0 0) (vec 0 9 0)) (turns 1) (current 2)) (current-coil (loop 4) (turns 5) (current 1) (at (move 0 0 3))))))\n\
         (assembly root (instance a thick (at)) (instance b rounded (at (move 20 0 0))) (instance c lead (at (move 0 30 0))))\n(magnetics f)\n",
    );
    let d = s.ink(["magnetics", &m]).ok();
    let w = &d["warnings"];
    assert!(w.as_array().unwrap().len() == 2 && any_has(w, "root/a: its body is not the magnet") && any_has(w, "root/c:1: its path's ends are 9.0000 mm apart"), "{}", pretty(&d));
    assert!(d["sources"][3]["path"] == "root/c:2" && d["sources"][3]["at"] == serde_json::json!([0.0, 30.0, 3.0]), "{}", pretty(&d));
}

#[test]
fn a_slice_is_drawn_and_a_pictures_options_need_one() {
    let s = Scratch::new("magnetics-slice");
    let m = s.model("m.ink", &format!("{DISC}(assembly root (instance d disc (at)))\n(magnetics f (region (sphere 1mm) (at (move 0 0 6))))\n"));
    let png = s.path("f.png");
    let d = s.ink(["magnetics", &m, "--out", &png, "--plane", "yz", "--through", "1mm", "--span", "20mm", "--size", "256"]).ok();
    let bytes = std::fs::read(&png).unwrap();
    assert!(bytes.starts_with(b"\x89PNG") && bytes.len() > 10_000 && d["slice"]["centre"] == serde_json::json!([1.0, 0.0, 6.0]) && d["slice"]["span_mm"] == 20.0, "{}", pretty(&d));
    assert!(message(&s.ink(["magnetics", &m, "--span", "9"]).run().json()).contains("give --out"));
}

/// One body of size 1 and two sources on it, placed `dz` apart up, with claims.
fn pair(a: &str, b: &str, dz: &str, rest: &str) -> String {
    format!(
        "(import \"std\")\n(body a (shape (box 1 1 1)) (attr magnetic {a}))\n(body b (shape (box 1 1 1)) (attr magnetic {b}))\n\
         (assembly root (instance a a (at)) (instance b b (at (move 0 0 {dz}))))\n{rest}\n"
    )
}

#[test]
fn a_force_claim_holds_only_within_a_bound() {
    let s = Scratch::new("magnetics-force-bounds");
    let verdicts = |name: &str, src: &str| -> Vec<Value> { s.ink(["require", &s.model(name, src)]).run().json()["requirements"].as_array().unwrap().clone() };
    // Two 1 m loops 0.1 mm apart, 10 A each: 1.25664 N.
    let ring = "(current-coil (loop 1000) (turns 1) (current 10))";
    let r = verdicts(
        "close.ink",
        &pair(ring, ring, "0.1", "(magnetics f)\n(require low (magnetic-force f < 1.1N (of root/b)))\n(require right (magnetic-force f < 1.2567N (of root/b)))"),
    );
    assert!(r[0]["verdict"] == "no" && r[1]["verdict"] == "yes" && (num(&r[0]["value"]) / 1.256637 - 1.0).abs() < 1e-5, "{r:?}");
    // A small path beside the middle of a long one's side: 0.018181 N on each.
    let path = |x: f64, a: f64, b: f64| format!("(current-coil (path (vec -{x} {a} 0) (vec {x} {a} 0) (vec {x} {b} 0) (vec -{x} {b} 0) (vec -{x} {a} 0)) (turns 1) (current 100))");
    let r = verdicts("spot.ink", &pair(&path(50.0, -50.0, 0.0), &path(0.5, 0.1, 1.1), "0", "(magnetics f)\n(require low (magnetic-force f < 0.01N (of root/a)))"));
    assert!(r[0]["verdict"] == "no" && (num(&r[0]["value"]) / 0.018181 - 1.0).abs() < 1e-4, "{r:?}");
    // Touching magnets: the field at their met edges has no bound, so neither has the estimate.
    let disc = "(permanent-magnet (cylinder 5mm 3mm) (remanence 1.45))";
    let claims = "(magnetics f)\n(require held (magnetic-force f > 1N (of root/b)))\n(require weak (magnetic-force f < 1N (of root/b)))";
    let r = verdicts("touch.ink", &pair(disc, disc, "3", claims));
    assert!(r.iter().all(|c| c["verdict"] == "not settled" && has_text(&c["unavailable"], "gap")), "{r:?}");
    let r = verdicts("gap.ink", &pair(disc, disc, "3.05", claims));
    assert!(r[0]["verdict"] == "yes" && r[1]["verdict"] == "no", "{r:?}");
}

#[test]
fn a_region_past_a_doubles_reach_is_not_settled() {
    let s = Scratch::new("magnetics-far");
    let m = s.model(
        "m.ink",
        "(import \"std\")\n(body a (shape (box 1 1 1)) (attr magnetic (current-coil (loop 10) (turns 1) (current 1))))\n\
         (assembly root (instance a a (at (move 1e16 1e16 1e16))))\n(magnetics f (region (sphere 0.1) (at (move 1e16 1e16 1.000000000000001e16))))\n\
         (require low (max-flux-density f < 22.3e-6))\n",
    );
    let d = s.ink(["require", &m]).run().json();
    assert!(d["requirements"][0]["verdict"] == "not settled", "{}", pretty(&d));
}

#[test]
fn magnets_sharing_a_thin_wall_are_refused() {
    let s = Scratch::new("magnetics-thin");
    let ring = "(permanent-magnet (cylinder 10mm 3mm 9.9mm) (remanence 1.45))";
    let d = s.ink(["magnetics", &s.model("m.ink", &pair(ring, ring, "0", "(magnetics f)"))]).run().json();
    assert!(message(&d).contains("share space"), "{}", pretty(&d));
    let (magnet, coil) = ("(permanent-magnet (cylinder 10mm 20mm) (remanence 1))", "(current-coil (loop 1mm) (turns 1) (current 100) (at (rot-y 90)))");
    let d = s.ink(["magnetics", &s.model("wire.ink", &pair(coil, magnet, "0", "(magnetics f)"))]).run().json();
    assert!(message(&d).contains("root/a and root/b share space"), "{}", pretty(&d));
}

#[test]
fn no_field_has_no_evenness_and_no_tilt() {
    let s = Scratch::new("magnetics-none");
    let coil = "(current-coil (loop 10) (turns 1) (current 0))";
    let m = s.model("m.ink", &pair(coil, coil, "5", "(magnetics f (region (sphere 1mm) (at)))\n(require even (flux-variation f < 0.1))\n(require straight (flux-tilt f < 1deg))\n(require weak (max-flux-density f < 1e-9))"));
    let d = s.ink(["magnetics", &m]).ok();
    let r = &d["region"];
    assert!(
        r["variation"]["fraction"].is_null() && r["variation"]["ppm"].is_null() && r["tilt_deg"]["deg"].is_null() && has_text(&r["tilt_deg"]["undefined"], "zero"),
        "{}",
        pretty(r)
    );
    assert!(r["magnitude_t"]["largest"]["t"] == 0.0);
    let d = s.ink(["require", &m]).run().json();
    let v: Vec<&Value> = d["requirements"].as_array().unwrap().iter().map(|r| &r["verdict"]).collect();
    assert!(v[0] == "not settled" && v[1] == "not settled" && v[2] == "yes", "{}", pretty(&d));
}

#[test]
fn a_malformed_source_is_refused_not_a_crash() {
    let s = Scratch::new("magnetics-malformed");
    let mark = "\"ink:magnetic-source\"";
    for (i, attr) in [
        format!("(vec {mark} \"loop\" 5)"),
        format!("(vec {mark} \"path\" 0 0 0 1 1 1 2 3 4)"),
        format!("(vec {mark} \"cylinder\")"),
        format!("(vec {mark} \"loop\" 5 \"ten\" 1)"),
        format!("(vec {mark} \"loop\" (+ 5 x) 10 1)"),
        format!("(vec {mark} \"sphere\" 5)"),
        format!("(vec {mark})"),
        "(vec (vec))".into(),
        "\"N52\"".into(),
        "(data radius 5)".into(),
    ]
    .iter()
    .enumerate()
    {
        let m = s.model(&format!("m{i}.ink"), &pair(attr, attr, "9", "(magnetics f)"));
        let r = s.ink(["magnetics", &m]).run();
        let d: Value = serde_json::from_str(&r.stdout).unwrap_or_else(|_| panic!("{attr}: {}{}", r.stdout, r.stderr));
        assert!(d["ok"] == false && message(&d).contains("no magnet or coil") && !r.stderr.contains("panicked"), "{attr}: {}", pretty(&d));
    }
}

#[test]
fn a_field_claim_rests_on_its_sources_and_not_on_another_bodys_mass() {
    let s = Scratch::new("magnetics-mass");
    let model = |name: &str, mass: &str| {
        s.model(
            name,
            &format!(
                "{DISC}(body spare (shape (box 2 2 2)))\n(assembly mount {mass} (instance p spare))\n\
                 (assembly root (instance d disc) (instance other mount (at (move 30 0 0))))\n\
                 (magnetics f (region (sphere 1mm) (at (move 0 0 20))))\n(require enough (min-flux-density f > .001))\n"
            ),
        )
    };
    let claim = |m: &str| s.ink(["require", m]).run().json()["requirements"][0].clone();
    let alone = claim(&model("alone.ink", ""));
    assert!(alone["verdict"] == "yes" && alone["value"].is_f64(), "{}", pretty(&alone));
    // 0.02 g is a density that can be, and 1 g one that cannot: neither body is a magnet.
    for (name, mass) in [("valid.ink", "(attr mass .02g)"), ("invalid.ink", "(attr mass 1g)")] {
        let m = model(name, mass);
        let r = claim(&m);
        assert!(r["verdict"] == "yes" && r["value"] == alone["value"] && r["band"] == alone["band"] && r.get("solved_inputs").is_none(), "{name}: {}", pretty(&r));
        assert!(s.ink(["magnetics", &m]).ok().get("solved_inputs").is_none(), "{name}");
    }
}
