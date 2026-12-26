use super::*;

#[test]
fn a_studys_load_reads_the_models_reaction_at_its_worst_moment() {
    let w = Scratch::new("dyn-study-load");
    let mount = concat!(
        "(def held (reaction root/p/bar))\n",
        "(study hold (shape (box 30 30 60)) (elastic (E 2000MPa) (nu 0.35))\n",
        "  (fix base (- z -28))\n",
        "  (load pin (force (nth held 0) (nth held 1) (nth held 2)) (region (- 28 z))))\n",
        "(require stiff (max-displacement hold < 1))\n"
    );
    let file = w.model("mount.ink", &format!("{EFFORT}{mount}"));
    let pull = |d: &Value| d["loads"][0]["total"].as_array().unwrap().iter().map(|x| num(x).powi(2)).sum::<f64>().sqrt();
    let (d, e) = (w.ink(["solve", &file, "--res", "10"]).ok(), w.ink(["effort", &file]).ok());
    let peak = e["reactions"].as_array().unwrap().iter().find(|r| r["path"] == "root/p/bar").unwrap()["peak_force"]["force"].clone();
    let peak = peak.as_array().unwrap().iter().map(|x| num(x).powi(2)).sum::<f64>().sqrt();
    assert!(peak > 1.0 && (pull(&d) - peak).abs() < 0.01 * peak, "{} against {peak}: {}", pull(&d), pretty(&d));
    let said = s(&d["run_with"]);
    assert!(said.starts_with("run with what the model works out at t = ") && said.contains("of t 0 to 2 where it is largest: load 'pin' (N) "), "{said}");
    assert!(said.contains("a larger value between them, and a smaller one in a direction the part bears worse, are not looked at"), "{said}");
    let at = num(&d["solved_at_t_s"]);
    let asked = if at > 1.0 { 0.25 } else { 1.75 };
    let again = w.ink(["solve", &file, "--res", "10", "--t", &asked.to_string()]).ok();
    assert!((0.0..=2.0).contains(&at) && same(&again["solved_at_t_s"], &d["solved_at_t_s"]) && pull(&again) == pull(&d), "{at}: {}", pretty(&again));
    let dense = w.model(
        "dense.ink",
        &format!("{EFFORT}{mount}").replace("(move (box 20 300 10) 0 150 0)) (attr density 2.7g/cm3)", "(move (box 20 300 10) 0 150 0)) (attr density 5.4g/cm3)"),
    );
    let twice = w.ink(["solve", &dense, "--res", "10"]).ok();
    assert!((pull(&twice) - 2.0 * pull(&d)).abs() < 1e-6 * pull(&d), "{} against {}", pull(&twice), pull(&d));
    let r = w.ink(["require", &file, "--name", "stiff"]).ok()["requirements"][0].clone();
    let said = r["warnings"].to_string();
    assert!(said.contains("the least favourable of the ") && said.contains(" moments of the motion read") && !r["value"].is_null(), "{}", pretty(&r));
    let weightless = w.model("weightless.ink", &format!("{EFFORT}{mount}").replace("(gravity 0 0 -9.81m/s2)\n", ""));
    let e = w.ink(["solve", &weightless, "--res", "10"]).err()["error"].clone();
    assert!(s(&e["message"]).contains("gravity"), "{}", pretty(&e));
}

#[test]
fn a_study_loaded_from_the_model_answers_for_its_worst_moment_not_its_largest_load() {
    let w = Scratch::new("dyn-study-weak");
    let beam = concat!(
        "(import \"std\")\n(gravity 0 0 0)\n(t-span 0 1s)\n(body joint (shape (box 4 4 4)) (attr material \"steel\"))\n",
        "(assembly root (instance lever joint (at) (turn z 0)))\n",
        "(load wind root/lever (force 0 (* -10N (sin (* 90deg/s t))) (* -20N (cos (* 90deg/s t)))))\n",
        "(def wind (reaction root/lever))\n",
        "(study beam (shape (move (box 40 4 20) 20 0 0)) (elastic (material aluminum-6061)) (fix wall (- x 0.25))\n",
        "  (load tip (force 0 (nth wind 1) (nth wind 2)) (region (- 39.5 x))) (res 1))\n",
        "(require stiff (max-displacement beam < LIMIT))\n",
    );
    let asked = |limit: &str| w.ink(["require", &w.model(&format!("beam-{limit}.ink"), &beam.replace("LIMIT", limit))]).any()["requirements"][0].clone();
    let r = asked("0.02mm");
    assert_eq!(r["setup"], "tip: force (0, 10, 0) N", "{}", pretty(&r));
    assert!(verdict(&r) == "fails estimate", "{}", pretty(&r));
    let said = r["warnings"].to_string();
    assert!(said.contains("the least favourable of the 18 moments of the motion read") && said.contains("a weighted sum of those at 2 of them"), "{said}");
    assert!((0.025..0.031).contains(&num(&r["value"])) && model_band(&r).is_some_and(|w| w > 0.0 && w < 1e-9), "{}", pretty(&r));
    assert!(verdict(&asked("0.05mm")) == "holds estimate");
    let alone = w.ink(["require", &w.model("beam-alone.ink", &beam.replace("LIMIT", "0.02mm")), "--t-span", "0.99:1"]).any()["requirements"][0].clone();
    assert!((num(&alone["value"]) - num(&r["value"])).abs() < 0.01 * num(&r["value"]), "{} against {}", pretty(&alone), pretty(&r));
}

#[test]
fn a_motion_answers_no_better_than_any_part_of_it() {
    let w = Scratch::new("dyn-study-parts");
    let head = concat!(
        "(import \"std\")\n(gravity 0 0 0)\n(t-span 0 1s)\n(body joint (shape (box 4 4 4)) (attr material \"steel\"))\n",
        "(assembly root (instance lever joint (at) (turn z 0)))\n",
    );
    let ask = |name: &str, body: &str, span: Option<&str>| {
        let file = w.model(name, &format!("{head}{body}"));
        let mut args = vec!["require", file.as_str()];
        args.extend(span.iter().flat_map(|s| ["--t-span", s]));
        w.ink(args).any()["requirements"][0].clone()
    };
    let rank = |r: &Value| ["fails estimate", "unknown", "holds estimate"].iter().position(|v| *v == verdict(r)).unwrap_or_else(|| panic!("{}", pretty(r)));
    let pressed = concat!(
        "(load wind root/lever (force 0 (* 10N (sin (* 180deg/s t))) 0))\n(def wind (reaction root/lever))\n",
        "(study bar (shape (move (box 100 10 10) 50 0 0)) (elastic (material aluminum-6061)) (fix wall (- x 0.25))\n",
        "  (load tip (force 0 (nth wind 1) 0) (region (- 99.5 x)))\n",
        "  (load p (pressure (* 1MPa PRESSED)) (region (max (- 4.5 y) (- 90 x)))) (res 1))\n",
        "(require stiff (max-displacement bar < 0.3mm))\n",
    );
    let follows = pressed.replace("PRESSED", "(* (sin (* 360deg/s t)) (sin (* 360deg/s t)))");
    let (whole, part) = (ask("pressed.ink", &follows, None), ask("pressed.ink", &follows, Some("0.24:0.26")));
    assert!(verdict(&whole) == "unknown" && s(&whole["unavailable"]).contains("it reads more than the model's loads change"), "{}", pretty(&whole));
    assert!(rank(&whole) <= rank(&part), "{} against {}", pretty(&whole), pretty(&part));
    assert!(verdict(&ask("pressed-still.ink", &pressed.replace("PRESSED", "0.01"), None)) == "holds estimate");
    let column = concat!(
        "(load wind root/lever (force (* PUSH (sin (* 90deg/s t))) (* 1N (cos (* 90deg/s t))) 0))\n(def wind (reaction root/lever))\n",
        "(study col (shape (move (box 200 4 4) 100 0 0)) (elastic (material aluminum-6061)) (fix wall (- x 1))\n",
        "  (load tip (force (nth wind 0) (nth wind 1) 0) (region (- 199 x))) (res 0.5))\n",
        "(require stiff (max-displacement col < 3mm))\n",
    );
    let pushed = column.replace("PUSH", "150N");
    let (whole, part) = (ask("column.ink", &pushed, None), ask("column.ink", &pushed, Some("0.99:1")));
    assert!(verdict(&whole) == "unknown" && whole["undecided"].to_string().contains("a buckle"), "{}", pretty(&whole));
    assert!(verdict(&part) == "unknown" && rank(&whole) <= rank(&part), "{} against {}", pretty(&whole), pretty(&part));
    assert!(verdict(&ask("column-light.ink", &column.replace("PUSH", "1.5N"), None)) == "holds estimate");
    let bar = concat!(
        "(load wind root/lever (force (* -5180N (max 0 (- 0 (cos (* 180deg/s t))))) (* 100N (max 0 (cos (* 180deg/s t)))) 0))\n(def wind (reaction root/lever))\n",
        "(study bar (shape (move (box 100 10 10) 50 0 0)) (elastic (material aluminum-6061)) (fix wall (- x 0.25))\n",
        "  (load tip (force (nth wind 0) (nth wind 1) 0) (region (- 99.5 x))) (res 2))\n",
        "(require strong (max-stress bar < LIMIT))\n",
    );
    let tight = bar.replace("LIMIT", "72MPa");
    let (whole, part) = (ask("bar.ink", &tight, None), ask("bar.ink", &tight, Some("0.6:1")));
    assert!(
        verdict(&whole) == "unknown" && whole["undecided"].to_string().contains("the support margin") && whole["undecided"].to_string().contains("70.97"),
        "{}",
        pretty(&whole)
    );
    assert!(verdict(&part) == "unknown" && rank(&whole) <= rank(&part), "{} against {}", pretty(&whole), pretty(&part));
    assert!(verdict(&ask("bar-roomy.ink", &bar.replace("LIMIT", "90MPa"), None)) == "holds estimate");
}

#[test]
fn what_else_loads_a_study_is_held_once_at_every_moment() {
    let w = Scratch::new("dyn-study-besides");
    let beam = concat!(
        "(import \"std\")\n(gravity 0 0 0)\n(t-span 0 1s)\n(body joint (shape (box 4 4 4)) (attr material \"steel\"))\n",
        "(assembly root (instance lever joint (at) (turn z 0)))\n",
        "(load wind root/lever (force 0 (* -50N (sin (* 180deg/s t))) 0))\n",
        "(def wind (reaction root/lever))\n",
        "(study beam (shape (move (box 40 4 20) 20 0 0)) (elastic (material aluminum-6061)) (fix wall (- x 0.25))\n",
        "  (load tip (force 0 (nth wind 1) (nth wind 2)) (region (- 39.5 x)))\n",
        "  (load dead (force 0 DEAD 0) (region (- 39.5 x))) (res 1))\n",
        "(require stiff (max-displacement beam < 0.02mm))\n",
    );
    let [with, against] = ["1N", "-1N"].map(|dead| {
        let r = w.ink(["require", &w.model(&format!("beam{dead}.ink"), &beam.replace("DEAD", dead))]).any()["requirements"][0].clone();
        assert!(verdict(&r) == "fails estimate" && model_band(&r).is_some_and(|w| w > 0.0 && w < 1e-9), "{dead}: {}", pretty(&r));
        num(&r["value"])
    });
    assert!((0.13..0.15).contains(&with) && (against / with - 49.0 / 51.0).abs() < 0.005, "{with} and {against}");
}

fn model_band(r: &Value) -> Option<f64> {
    r["band"]["half_widths"]["what the model gives"].as_f64()
}

const BANDED_BEAM: &str = concat!(
    "(import \"std\")\n(gravity 0 0 0)\n(t-span 0 1s)\n(body joint (shape (box 4 4 4)) (attr material \"steel\"))\n",
    "(assembly root (instance lever joint (at) (turn z 0)))\n",
    "LOADS\n(def wind (reaction root/lever))\n",
    "(study beam (shape (move (box 40 4 20) 20 0 0)) (elastic (material aluminum-6061)) (fix wall (- x 0.25))\n",
    "  (load tip (force 0 TIP 0) (region (- 39.5 x))) (res 1))\n",
    "(require stiff (max-displacement beam < LIMIT))\n",
);

#[test]
fn a_moment_of_the_same_load_known_less_well_is_its_own() {
    let w = Scratch::new("dyn-study-same-load");
    let pair = "(* 1e12N (max 0 (- (/ t 1s) 0.5)))";
    let loads = format!("(load wind root/lever (force 0 -10N 0))\n(load up root/lever (force 0 {pair} 0))\n(load down root/lever (force 0 (neg {pair}) 0))");
    let asked = |loads: &str, name: &str| {
        let src = BANDED_BEAM.replace("LOADS", loads).replace("TIP", "(nth wind 1)").replace("LIMIT", "0.05mm");
        w.ink(["require", &w.model(name, &src)]).any()["requirements"][0].clone()
    };
    let steady = asked("(load wind root/lever (force 0 -10N 0))", "steady.ink");
    assert!(verdict(&steady) == "holds estimate" && (0.025..0.031).contains(&num(&steady["value"])), "{}", pretty(&steady));
    let r = asked(&loads, "paired.ink");
    assert!(r["status"] == "unknown" && model_band(&r).is_some_and(|w| w > 0.01), "{}", pretty(&r));
}

#[test]
fn a_study_load_no_sum_of_the_models_values_is_not_read_one_value_at_a_time() {
    let w = Scratch::new("dyn-study-product");
    let pair = "(load up root/lever (force 1e10N 0 0))\n(load down root/lever (force -1e10N 0 0))";
    let asked = |tip: &str, pair: &str, name: &str| {
        let loads = format!("(load wind root/lever (force 10N 10N 0))\n{pair}");
        let src = BANDED_BEAM.replace("LOADS", &loads).replace("TIP", tip).replace("LIMIT", "2mm");
        w.ink(["require", &w.model(name, &src)]).any()["requirements"][0].clone()
    };
    let product = "(+ 1N (/ (* (nth wind 0) (nth wind 1)) 1N))";
    for (with, name) in [("", "alone.ink"), (pair, "paired.ink")] {
        let r = asked(product, with, name);
        assert!(r["status"] == "unknown" && s(&r["unavailable"]).contains("how far that moves the answer is not found"), "{}", pretty(&r));
    }
    let sum = asked("(+ (nth wind 0) (nth wind 1))", pair, "sum.ink");
    assert!(sum["status"] == "holds" && model_band(&sum).is_some_and(|w| w > 0.05), "{}", pretty(&sum));
}

#[test]
fn a_band_on_what_the_model_gives_is_carried_into_a_study_loaded_with_it() {
    let sc = Scratch::new("study-carries-band");
    let src = r#"(import "std")
(gravity 0 0 -9.81m/s2)
(t-span 0 1s)
(body wheel (shape (rotate-z (box 400 300 200) 17)) (attr density 7.85g/cm3))
(assembly (spinner (a 0)) (instance w wheel (at (rot-x 90)) (turn z a) (effort-limits -1e9N*mm 1e9N*mm)))
(assembly root (instance s (spinner (* 360 100 (/ t 1s)))))
(def r (reaction root/s/w (at)))
(study post (shape (box 40 40 100)) (elastic (material steel)) (fix base (- z -48))
  (load top (force (nth r 0) (nth r 1) (neg (nth r 2))) (region (- 48 z))) (res 2.5))
(require room (max-displacement post < 1mm))
(require tight (max-displacement post < 0.005mm))
"#;
    let d = sc.ink(["require", &sc.model("spin.ink", src)]).any();
    let got = statuses(&d);
    assert!(got["room"] == "holds estimate" && got["tight"] == "holds estimate", "{}", pretty(&d));
    let tight = d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "tight").unwrap();
    assert!(pretty(tight).contains("reaction:root/s/w.fz within"), "{}", pretty(tight));
}
