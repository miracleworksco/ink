use super::*;

fn names(v: &Value, word: &str) -> bool {
    v.as_str().is_some_and(|s| s.split(|c: char| !(c.is_alphanumeric() || "_-./:".contains(c))).any(|w| w == word))
}

const HELD_SLAB: &str = "(import \"std\")\n(param r 0.5)\n(study heat (shape (move (box 11 1 1) 4.5 0 0)) (heat (k 0.2W/m/K) (density 1270kg/m3) (capacity 1300J/kg/K))\n  (temperature face (- x 0) 100degC) (transient (duration 600s) (steps 60) (initial 20degC)) (res r))\n";

#[test]
fn a_transient_with_a_held_face_converges_to_the_series_solution_as_the_cells_shrink() {
    let sc = Scratch::new("st-held-slab");
    let slab = sc.model("slab.ink", HELD_SLAB);
    let series = 83.051;
    for r in ["0.5", "0.25", "0.125"] {
        let d = sc.ink(["solve", &slab, "--param", &format!("r={r}"), "--points", "[[10,0,0]]"]).ok();
        let t = n(&records(&d["probes"])[0]["temperature"]);
        assert!(d["solver"]["converged"] == json!(true) && (t - series).abs() / (series - 20.0) < 0.01, "at {r} mm, T(10) {t} against {series}: {}", pretty(&d["solver"]));
    }
}

/// A heated stack held and cooled at 30 C, its faces off the 4 mm grid's planes.
const WARM_STACK: &str = "(import \"std\")
(body plinth (shape (move (box 35 35 6) 0 0 3)) (attr k 0.2))
(body sink (shape (move (box 35 35 9) 0 0 10.5)) (attr k 167))
(assembly root (instance plinth plinth (at)) (instance sink sink (at)))
(study steady (shape (shape-of root)) (heat (k (* 1W/m/K (by-body root k 0.2))))
  (temperature chassis (- z 0.01) 30degC)
  (convection air (- 6.5 z) (coefficient 35W/m2/K) (ambient 30degC))
  (source relay (power 5W) (region (max (- 13 z) (- (abs x) 5) (- (abs y) 5))))
  (res 4))
";

/// `min_temperature` once read every grid node, 19.03 C here at one 2.5 mm outside the part's corner.
#[test]
fn a_heated_part_reads_no_colder_than_what_cools_it() {
    let sc = Scratch::new("st-warm-stack");
    let d = sc.ink(["solve", &sc.model("stack.ink", WARM_STACK)]).ok();
    let (lo, hi) = (n(&d["results"]["min_temperature"]), n(&d["results"]["max_temperature"]["value"]));
    assert!((30.0 - 1e-6..30.5).contains(&lo) && (hi - 71.04).abs() < 0.5, "{lo}..{hi} C");
    // A convection cools a surface: its receipt once gave that area again as a volume held.
    let air = d["reactions"].as_array().unwrap().iter().find(|r| r["name"] == "air").unwrap();
    assert!(n(&air["landed"]["area_mm2"]) > 2000.0 && air["landed"].get("volume_mm3").is_none(), "{}", pretty(air));
    let chassis = d["reactions"].as_array().unwrap().iter().find(|r| r["name"] == "chassis").unwrap();
    assert!(n(&chassis["landed"]["volume_mm3"]) > 0.0 && (n(&air["total"]) + n(&chassis["total"]) + 5.0).abs() < 1e-6, "a held temperature holds material: {}", pretty(chassis));
    // So the volume the grid says is held is the chassis's alone, no area added to it.
    assert_eq!(d["grid"]["clamped_volume_mm3"], chassis["landed"]["volume_mm3"], "{}", pretty(&d["grid"]));
}

#[test]
fn a_held_temperature_is_held_as_it_is_at_each_step() {
    let sc = Scratch::new("st-held-in-time");
    let at = |src: &str| {
        let d = sc.ink(["solve", &sc.model("slab.ink", src), "--points", "[[10,0,0],[1,-0.4,0],[1,0.4,0]]"]).ok();
        assert!(d["solver"]["converged"] == json!(true), "{}", pretty(&d["solver"]));
        records(&d["probes"]).iter().map(|r| n(&r["temperature"])).collect::<Vec<f64>>()
    };
    let switched = |held: &str| HELD_SLAB.replace("(duration 600s) (steps 60)", "(duration 720s) (steps 72)").replace("100degC", held);
    let whole = at(HELD_SLAB)[0];
    let later = at(&switched("(+ 20degC (* 80 (- 1degC 0degC) (select (- t 120s) 0 1)))"))[0];
    assert!((later - whole).abs() < 1e-3 * (whole - 20.0) && (whole - 83.051).abs() / 63.051 < 0.01, "{later} at 720 s against {whole} at 600 s");
    let over = "(* 80 (- 1degC 0degC) (+ 1 y))";
    let whole = at(&HELD_SLAB.replace("100degC", &format!("(+ 20degC {over})")));
    let later = at(&switched(&format!("(+ 20degC (* {over} (select (- t 120s) 0 1)))")));
    assert!(whole[2] > whole[1] + 1.0, "{whole:?}");
    for (a, b) in whole.iter().zip(&later) {
        assert!((a - b).abs() < 1e-3 * (a - 20.0), "{later:?} at 720 s against {whole:?} at 600 s");
    }
    let d = sc
        .ink([
            "solve",
            &sc.model("off.ink", &switched("(+ 20degC (* 80 (- 1degC 0degC) (select (- t 30s) 0 1)))").replace("(duration 720s) (steps 72)", "(duration 100s) (steps 4)")),
        ])
        .ok();
    let history: Vec<(f64, f64)> = d["results"]["transient"]["history"].as_array().unwrap().iter().map(|p| (n(&p[0]), n(&p[1]))).collect();
    let at = history.iter().position(|p| (p.0 - 30.0).abs() < 1e-6).unwrap_or_else(|| panic!("{history:?}"));
    assert!((history[at].1 - 20.0).abs() < 1e-6 && history[at + 1].1 > 50.0, "{history:?}");
    let steady =
        sc.model("steady.ink", &HELD_SLAB.replace("(transient (duration 600s) (steps 60) (initial 20degC))", "").replace("100degC", "(+ 20degC (* (- 1degC 0degC) (/ t 1s)))"));
    for cmd in ["check", "solve"] {
        let d = sc.ink([cmd, &steady]).any();
        assert!(d["ok"] == false && pretty(&d).contains("only a transient study steps through time"), "{cmd}: {}", pretty(&d));
    }
}

/// A 60 s pulse in 600 s at 480 steps: the answer's history once ended at 596.25 s and stepped over the 60 s peak.
#[test]
fn a_transients_history_shows_its_peak_its_end_and_when_its_loads_are_read() {
    let sc = Scratch::new("st-history");
    let src = "(import \"std\")\n(study pulse (shape (move (box 20 2 2) 10 0 0)) (heat (k 0.2W/m/K) (density 1270kg/m3) (capacity 1300J/kg/K))\n  \
               (temperature wall (- x 0.5) 20degC) (source torch (power (* 0.02W (select (- t 60s) 1 0))) (region (- 19 x)))\n  \
               (transient (duration 600s) (steps 480) (initial 20degC)) (res 1))\n";
    let file = sc.model("pulse.ink", src);
    let d = sc.ink(["solve", &file]).ok();
    let tr = &d["results"]["transient"];
    let history: Vec<(f64, f64)> = tr["history"].as_array().unwrap().iter().map(|p| (n(&p[0]), n(&p[1]))).collect();
    let peak = (n(&tr["peak"]["time_s"]), n(&tr["peak"]["value"]));
    assert!(peak.0 == 60.0 && history.contains(&peak), "the peak {peak:?} in {history:?}");
    assert!(history[0].0 == 0.0 && history.last().unwrap().0 == 600.0 && history.len() < 80, "{history:?}");
    // The torch is off by the end, when the loads' totals are read: the answer says that moment.
    let setup = sc.ink(["solve", &file, "--setup"]).ok();
    for d in [&d, &setup] {
        assert_eq!((&d["loads"][0]["total"], &d["loads_at_time_s"]), (&json!(0.0), &json!(600.0)));
    }
}

#[test]
fn a_held_temperatures_switch_is_read_on_its_side() {
    let sc = Scratch::new("st-held-switch");
    let slab = |shape: &str, at: &str, held: &str, transient: &str| {
        let src = format!(
            "(import \"std\")\n(study heat (shape {shape}) (heat (k 0.2W/m/K) (density 1270kg/m3) (capacity 1300J/kg/K))\n  (temperature face {at} {held}) (transient {transient} (initial 20degC)) (res 0.5))\n"
        );
        let d = sc.ink(["solve", &sc.model("slab.ink", &src), "--points", "[[0.5,0,0],[19.75,0,0]]"]).ok();
        (records(&d["probes"]).iter().map(|r| n(&r["temperature"])).collect::<Vec<f64>>(), n(&d["results"]["transient"]["peak"]["value"]))
    };
    let bar = "(move (box 11 1 1) 4.5 0 0)";
    let switch = |at: &str| format!("(+ 20degC (* 80 (- 1degC 0degC) (select (- t {at}) 0 1)))");
    let (t, peak) = slab(bar, "(- x 0)", &switch("10s"), "(duration 10s) (steps 4)");
    assert!((t[0] - 20.0).abs() < 1e-6 && (peak - 20.0).abs() < 1e-6, "{t:?} {peak}");
    let pulse = "(+ 20degC (* 80 (- 1degC 0degC) (- (select (- t 2s) 0 1) (select (- t 2.0000000001s) 0 1))))";
    let (_, peak) = slab(bar, "(- x 0)", pulse, "(duration 1000000s) (steps 100)");
    assert!((peak - 100.0).abs() < 1e-6, "{peak}");
    let (t, _) = slab("(move (box 20 1 1) 10 0 0)", "(- 19.5 x)", "(+ 20degC (* 80 (- 1degC 0degC) (select (- (/ t 1s) x) 0 1)))", "(duration 10s) (steps 4)");
    assert!((t[1] - 20.0).abs() < 1e-6, "{t:?}");
}

fn ranged_heater(power: &str) -> String {
    format!(
        r#"(import "std")
(param gain 1 (tol -0.9 99))
(study ramp (shape (box 8 8 8))
  (heat (k 10W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))
  (convection air -1 (coefficient 1W/m2/K) (ambient 0))
  (source input (power {power}) (region -1))
  (transient (duration 1s) (steps 4) (initial 0)) (res 1))"#
    )
}

fn check_ranged_heater(power: &str) {
    let sc = Scratch::new("ranged-heater");
    let heater = sc.model("heater.ink", &format!("{}\n(require below-ten (max-temperature ramp < 10degC))", ranged_heater(power)));
    let hot = sc.ink(["require", &heater, "--param", "gain=100:100"]).any();
    let a = &hot["requirements"][0];
    assert!(a["status"] == "fails" && (97.0..99.0).contains(&n(&a["value"])), "{}", pretty(a));
    let ranged = sc.ink(["require", &heater]).any();
    let a = &ranged["requirements"][0];
    assert!(
        a["status"] == "unknown" && names(&a["unavailable"], "gain") && a["param_spans"]["gain"] == ranged["param_spans"]["gain"] && a.get("one_moment").is_none(),
        "{}",
        pretty(&ranged)
    );
}

#[test]
fn a_heat_sources_speed_reads_its_own_clock() {
    let sc = Scratch::new("heater-speed-clock");
    let src = r#"(import "std")
(t-span 0 2s)
(def travel (select (- (/ t 1s) 1.5) 0 10))
(def demand (max 1 (diff travel t)))
(study ramp (shape (box 8 8 8))
  (heat (k 10W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))
  (convection air -1 (coefficient 1W/m2/K) (ambient 0))
  (source input (power (* 1W demand)) (region -1))
  (transient (duration 1s) (steps 4) (initial 0)) (res 1))
(require cool (max-temperature ramp < 10degC))
(require speed (value demand < 10))
"#;
    let model = sc.model("heater.ink", src);
    let d = sc.ink(["require", &model]).any();
    assert_eq!(statuses(&d)["cool"], "holds estimate", "{}", pretty(&d));
    assert!(d["requirements"][0].get("motion").is_none());
    assert_eq!(d["requirements"][1]["status"], "unknown", "{}", pretty(&d));
    let model = sc.model("earlier.ink", &src.replace("1.5", "0.5"));
    let d = sc.ink(["require", &model]).any();
    assert_eq!(d["requirements"][0]["status"], "unknown", "{}", pretty(&d));
    assert!(d["requirements"][0]["unavailable"].as_str().is_some_and(|u| !u.is_empty()), "{}", pretty(&d));
}

#[test]
fn ranged_heater_ramping_from_zero() {
    check_ranged_heater("(* 1W (/ t 1s) gain)");
}

#[test]
fn ranged_heater_switching_on_after_a_delay() {
    check_ranged_heater("(* 1W (select (- (/ t 1s) 0.125) 0 (select (- (/ t 1s) 0.375) (* 2 gain) 0)))");
}

#[test]
fn a_moving_probe_of_a_ranged_heater_cannot_use_its_nominal_temperature_field() {
    let sc = Scratch::new("ranged-heater-probe");
    let heater = sc.model(
        "probe.ink",
        &format!("{}\n(t-span 0 1s)\n(def temp (study-field ramp temperature))\n(require cool (value (warp temp t 0 0) < 10))", ranged_heater("(* 1W (/ t 1s) gain)")),
    );
    let error = sc.ink(["require", &heater]).err();
    assert!(names(&error["error"]["message"], "gain"), "{}", pretty(&error));
}

fn heat_pulse(limit: &str, transient: &str) -> String {
    format!(
        "(import \"std\")\n(def part (box 20 10 2))\n(study hot (shape part) (heat (k 200W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))\n \
         (convection air -1 (coefficient 1W/m2/K) (ambient 20degC))\n (source chip (power (* 1W (* 20 (max 0 (- 1 (* 2 (abs (- (/ t 1s) 2.5)))))))) (region -1))\n \
         {transient} (res 1))\n(require cool (max-temperature hot < {limit}degC))\n(require hot-enough (max-temperature hot > {limit}degC))\n"
    )
}

#[test]
fn a_peak_its_step_counts_do_not_converge_on_is_not_decided() {
    let sc = Scratch::new("st-heat-spread");
    let bar = |steps: usize| {
        sc.model(
            &format!("bar-{steps}.ink"),
            &format!(
                "(import \"std\")\n(def part (move (box 100 10 2) 50 0 0))\n(study hot (shape part) (heat (k 200W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))\n \
                 (convection air -1 (coefficient 1W/m2/K) (ambient 20degC))\n \
                 (source chip (power (* 1W (* 20 (max 0 (- 1 (* 20 (abs (- (/ t 1s) 0.05)))))))) (region (- (abs (- x 2)) 2)))\n \
                 (transient (duration 10s) (steps {steps}) (initial 20degC)) (res 1))\n(require cool (max-temperature hot < 27degC))\n"
            ),
        )
    };
    let d = sc.ink(["require", &bar(10)]).any();
    let a = &d["requirements"][0];
    assert!(
        a["status"] == "unknown" && has(&a["hint"], "(steps n)") && has(&a["band"]["basis"], "no error in time can be read from them (three step counts moving apart)"),
        "{}",
        pretty(a)
    );
    let d = sc.ink(["require", &bar(640)]).any();
    assert_eq!(statuses(&d)["cool"], "fails estimate", "{}", pretty(&d));
}

#[test]
fn a_heater_pulse_inside_a_time_step_puts_its_heat_in_and_its_steps_are_checked() {
    let sc = Scratch::new("st-heat-pulse");
    let one = |name: &str, text: &str| sc.ink(["require", &sc.model(name, text)]).any();
    let d = one("pulse.ink", &heat_pulse("35", "(transient (duration 600s) (initial 20degC))"));
    let st = statuses(&d);
    assert!(st["cool"] == "fails estimate" && st["hot-enough"] == "holds estimate", "{}", pretty(&d));
    let a = &d["requirements"][0];
    let (x, band) = (n(&a["value"]), &a["band"]);
    assert!((44.5..45.1).contains(&x) && n(&band["low"]) < 44.97 && n(&band["high"]) > 44.97 && band["dominant"] == "time steps", "{}", pretty(a));
    assert!(!d.to_string().contains("one moment") && a.get("one_moment").is_none(), "{}", pretty(&d));
    let d = one("spanned.ink", &format!("(t-span 0 600s)\n{}", heat_pulse("35", "(transient (duration 600s) (initial 20degC))")));
    assert!(statuses(&d)["cool"] == "fails estimate" && d["requirements"][0].get("motion").is_none(), "{}", pretty(&d));
    for (limit, tr) in [("44.7", "(transient (duration 600s) (initial 20degC))"), ("35", "(transient (duration 600s) (steps 1) (initial 20degC))")] {
        let d = one("near.ink", &heat_pulse(limit, tr));
        let a = &d["requirements"][0];
        assert!(a["status"] == "unknown" && has(&a["hint"], "(steps n)") && has(&a["undecided"], "time steps"), "{limit}, {tr}: {}", pretty(a));
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_transient_peak_is_placed_where_and_when_it_is() {
    let sc = Scratch::new("st-peak-place");
    let m = sc.model(
        "two.ink",
        "(import \"std\")\n(def part (min (move (box 2 2 2) -3 0 0) (move (box 2 2 2) 3 0 0)))\n(study hot (shape part) (heat (k 200W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))\n \
         (convection air -1 (coefficient 1000W/m2/K) (ambient 20degC))\n (source early (power (* 1W (select (- (/ t 1s) 1) 2 0))) (region x))\n (source late (power (* 1W (select (- 9 (/ t 1s)) 1 0))) (region (neg x)))\n \
         (transient (duration 10s) (steps 100) (initial 20degC)))\n(require cool (max-temperature hot < 90degC))\n",
    );
    let r = sc.ink(["solve", &m, "--study", "hot"]).ok()["results"].clone();
    let (mt, peak) = (&r["max_temperature"], &r["transient"]["peak"]);
    assert!(n(&mt["at"][0]) < -2.0 && n(&mt["time_s"]) <= 1.0 && mt["at"] == peak["at"] && n(&mt["value"]) > 90.0, "{}", pretty(&r));
    let a = sc.ink(["require", &m]).any()["requirements"][0].clone();
    assert!(
        a["status"] == "fails"
            && a["accuracy"].is_null()
            && has(&a["estimate"], "three grids, one difference within what the solves resolve")
            && n(&a["grid_error"]) < 0.05
            && n(&a["at"][0]) < -2.0,
        "{}",
        pretty(&a)
    );
    let lump = 20.0 + 2.0 / 0.024 * (1.0 - (-3f64).exp());
    assert!(n(&a["band"]["low"]) > 90.0 && n(&a["band"]["low"]) < lump && lump < n(&a["band"]["high"]) && a["band"]["dominant"] == "time steps", "{}", pretty(&a));
}

#[test]
fn whole_part_transient_keeps_the_insulated_heated_cube() {
    let sc = Scratch::new("st-insulated-cube");
    let cubes = sc.model(
        "cubes.ink",
        r#"(import "std")
(def cubes (min (move (box 8 8 8) -8 0 0) (move (box 8 8 8) 8 0 0)))
(study heat-up (shape cubes) (heat (k 10W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))
  (temperature cold x 0) (source both (power 10.24W) (region -1))
  (transient (duration 1s) (steps 4) (initial 0)) (res 1))
(require cool (max-temperature heat-up < 5degC))"#,
    );
    let a = first(&fresh(&sc, ["require", &cubes]).any());
    assert_eq!(a["status"], "fails", "{}", pretty(&a));
    assert!((n(&a["value"]) - 10.0).abs() < 1e-4 && n(&a["at"][0]) > 0.0 && n(&a["band"]["low"]) > 5.0, "{}", pretty(&a));
    let s = fresh(&sc, ["solve", &cubes]).ok();
    assert_eq!(s["grid"]["dropped_floating_cells"], 0);
    assert!((n(&s["results"]["transient"]["peak"]["value"]) - 10.0).abs() < 1e-4);
}

#[test]
fn whole_part_transient_needs_heat_capacity_on_each_insulated_piece() {
    let sc = Scratch::new("st-massless-cube");
    let cubes = sc.model(
        "cubes.ink",
        r#"(import "std")
(def cubes (min (move (box 8 8 8) -8 0 0) (move (box 8 8 8) 8 0 0)))
(study hot (shape cubes) (heat (k 10W/m/K) (density (select x 1000kg/m3 0)) (capacity 1000J/kg/K))
  (temperature cold x 0) (source both (power 10.24W) (region -1))
  (transient (duration 1s) (steps 4) (initial 0)) (res 1))
(require cool (max-temperature hot < 5degC))"#,
    );
    let r = fresh(&sc, ["require", &cubes]).any();
    let a = first(&r);
    assert!(r["all_yes"] == false && a["status"] == "unknown" && has(&a["unavailable"], "insulated piece has no positive heat capacity"), "{}", pretty(&r));
    let e = fresh(&sc, ["solve", &cubes]).err();
    assert!(has(&e["error"]["message"], "insulated piece has no positive heat capacity"), "{}", pretty(&e));
}

#[test]
fn whole_part_transient_distinguishes_a_gap_from_a_missed_web() {
    let sc = Scratch::new("st-web");
    let src = r#"(import "std")
(def blocks (min (move (box 4 4 4) -3 0 0) (move (box 4 4 4) 3 0 0)))
(def body (min blocks (move (box 3 1 0.001) 0 0 0.015625)))
(study s (shape body) (heat (k 100000W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))
  (temperature sink (+ x 2) 0) (source heater (power 0.05W) (region (- 1 x)))
  (transient (duration 100s) (steps 4) (initial 0)) (res 1))
(require hot (max-temperature s > 60degC))"#;
    let web = sc.model("web.ink", src);
    let web_missed = |a: &Value| has(&a["unavailable"], "web") && has(&a["unavailable"], "missed");
    let a = first(&fresh(&sc, ["require", &web]).any());
    assert_eq!(a["status"], "unknown");
    assert!(web_missed(&a), "{}", pretty(&a));
    let film = src.replace("(source heater", "(convection film (max (- 1 x) (- 1.99 z)) (coefficient 0.1W/m2/K) (ambient 0)) (source heater");
    let steady = film.replace("(transient (duration 100s) (steps 4) (initial 0))", "");
    for (name, body) in [("film", film), ("steady", steady), ("temperature", src.replace("(source heater", "(temperature heater-end (- 4 x) 78degC) (source heater"))] {
        let f = sc.model(&format!("{name}.ink"), &body);
        let a = first(&fresh(&sc, ["require", &f]).any());
        assert_eq!(a["status"], "unknown", "{name}: {a}");
        assert!(web_missed(&a), "{name}: {a}");
    }
    let shapes = src.split("(study").next().unwrap();
    for (name, additional, claim) in [("elastic", "(load pull (force 1N 0 0) (region (- 3 x)))", "(max-displacement s < 1)"), ("modal", "(modes 1)", "(min-frequency s > 1Hz)")] {
        let study =
            format!("{shapes}(study s (shape body) (elastic (E 10000MPa) (nu 0) (density 1000kg/m3)) (fix ends (- 4 (abs x))) {additional} (res 1)) (require limit {claim})");
        let f = sc.model(&format!("{name}.ink"), &study);
        let a = first(&fresh(&sc, ["require", &f]).any());
        assert_eq!(a["status"], "unknown", "{name}: {a}");
        assert!(web_missed(&a), "{name}: {a}");
    }
    let split = sc.model("split.ink", &src.replace("(shape body)", "(shape blocks)").replace("(region (- 1 x))", "(region (- 3 x))"));
    let a = first(&fresh(&sc, ["require", &split]).any());
    assert_eq!(a["status"], "holds", "{}", pretty(&a));
    assert!(n(&a["value"]) >= 78.12);
    let sol = fresh(&sc, ["solve", &split]).ok();
    assert!(any_has(&sol["warnings"], "solved as insulated"));
}

#[test]
fn whole_part_clearance_around_a_heated_pin_is_real() {
    let sc = Scratch::new("st-pin-clearance");
    let f = sc.model(
        "pin.ink",
        r#"(import "std")
(def body (min (cylinder-z 2 6) (subtract (box 18 18 6) (cylinder-z 5 12))))
(study s (shape body) (heat (k 10W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))
 (temperature sink (- 7 x) 0) (source hot (power 0.1W) (region (- (len2 x y) 2.5)))
 (transient (duration 1s) (steps 2) (initial 0)) (res 0.5))
(require warm (max-temperature s > 0.5degC))"#,
    );
    let a = first(&fresh(&sc, ["require", &f]).any());
    assert!(a["status"] == "holds" && has(&a["estimate"], "three grids, one difference within what the solves resolve"), "{a}");
    assert!((n(&a["value"]) - 100.0 / (24.0 * std::f64::consts::PI)).abs() <= n(&a["grid_error"]), "{a}");
    let f = sc.model("pin-finer.ink", &std::fs::read_to_string(&f).unwrap().replace("(res 0.5)", "(res 0.25)"));
    let a = first(&fresh(&sc, ["require", &f]).any());
    assert_eq!(a["status"], "holds", "{a}");
    assert!((n(&a["value"]) - 100.0 / (24.0 * std::f64::consts::PI)).abs() < 0.01, "{a}");
}

#[test]
fn whole_part_a_web_can_leave_the_pieces_box_and_come_back() {
    let sc = Scratch::new("st-detour");
    let f = sc.model(
        "detour.ink",
        r#"(import "std")
(def blocks (min (move (box 4 4 4) -3 0 0) (move (box 4 4 4) 3 0 0)))
(def wire (min (move (box 0.001 7 1) -3.015625 3 0) (move (box 0.001 7 1) 3.015625 3 0) (move (box 6.1 0.001 1) 0 6.015625 0)))
(def body (min blocks wire))
(study s (shape body) (heat (k 100000W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))
  (temperature sink (+ x 2) 0) (source heater (power 0.05W) (region (- 1 x)))
  (transient (duration 100s) (steps 4) (initial 0)) (res 1))
(require hot (max-temperature s > 60degC))"#,
    );
    let a = first(&fresh(&sc, ["require", &f]).any());
    assert_eq!(a["status"], "unknown", "{a}");
    assert!(has(&a["unavailable"], "web the cells missed"), "{a}");
}

#[test]
fn a_held_temperature_varies_over_its_face() {
    // ANSYS VM108: exact T(10 ft) = 40 degF (4.4444 degC).
    let f = format!("{ROOT}/benchmarks/standard/ansys-vm108.ink");
    let d = Ink::new(["solve", &f, "--study", "s", "--points", "[[3048,0,0]]"]).run().json();
    let t = d["probes"]["rows"][0][1].as_f64().unwrap_or_else(|| panic!("{}", pretty(&d)));
    assert!((t - 4.444444).abs() < 0.0025, "{t}");
}

#[test]
fn a_temperature_rise_on_a_hot_part_is_not_settled_by_its_kelvins() {
    let sc = Scratch::new("st-patch-hot");
    let f = sc.model(
        "patch-hot.ink",
        r#"(import "std")
(def block (move (box 16 16 8) 0 0 4))
(def part (max block (- x) (- y)))
(study s (shape part) (heat (k 200W/m/K))
  (temperature base (- z 0.5) 1000degC)
  (source tip (power 0.01W) (region (max (- x 0.1) (- y 0.1) (- 7.9 z))))
  (res 1))
(require t (max-temperature s < 1000.3degC))"#,
    );
    let d = sc.ink(["require", &f]).any();
    let a = &d["requirements"][0];
    assert!(a["status"] == "unknown" && has(&a["undecided"], "three grids moving apart"), "{}", pretty(a));
}

#[test]
fn whole_part_steady_claims_say_what_the_solve_dropped() {
    let sc = Scratch::new("st-floating-cube");
    let cubes = sc.model(
        "cubes.ink",
        r#"(import "std")
(def cubes (min (move (box 8 8 8) -8 0 0) (move (box 8 8 8) 8 0 0)))
(study hot (shape cubes) (heat (k 10W/m/K)) (temperature cold x 0)
  (source both (power 10.24W) (region -1)) (res 1))
(require cool (max-temperature hot < 5degC))
(require warm (max-temperature hot > 5degC))
(require sampled (subset (probe 8 0 0) (- (study-field hot temperature) 5)))"#,
    );
    let s = fresh(&sc, ["solve", &cubes]).ok();
    let why = s["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).find(|w| w.contains("was dropped")).unwrap();
    assert!(why.contains("512") && why.contains("not connected to any fix"), "{why}");
    for a in fresh(&sc, ["require", &cubes]).ok()["requirements"].as_array().unwrap() {
        assert_eq!(a["status"], "unknown", "{}", pretty(a));
        assert!(has(&a["unavailable"], why) || has(&a["undecided"], why), "{}", pretty(a));
    }
}

#[test]
fn a_heat_interface_turned_off_the_planes_holds_no_bound_its_bar_breaks() {
    let d = ink(["require", &fixture("stress-reads/heat-turned.ink")]);
    let a = by(&d["requirements"], "name");
    for x in a.values() {
        assert!(x["status"] == "unknown" && has(&x["undecided"], "not flat along the cells"), "{}", pretty(x));
    }
    // The bare solve gives the same temperature with no claim to refuse: it says so itself.
    let d = ink(["solve", &fixture("stress-reads/heat-turned.ink")]);
    assert!(any_has(&d["warnings"], "not flat along the cells"), "{}", pretty(&d["warnings"]));
}

fn heat_bands(turn: f64, w: f64, bands: &[f64], body: Option<&str>) -> String {
    let (c, s) = (turn.to_radians().cos(), turn.to_radians().sin());
    let low: Vec<String> = bands.iter().map(|b| format!("(max (- {b} u) (- u {}))", b + 1.0)).collect();
    let box_ = format!("(max (neg u) (- u 20) (- (abs v) {w}) (- (abs z) 1))");
    format!(
        "(def u (+ 10 (* {c} (- x 10)) (* {s} y)))
(def v (- (* {c} y) (* {s} (- x 10))))
(study hot (shape {}) (heat (k (* 1W/m/K (select (min {} 1e9) 0.2 2.2))))
 (temperature cold (- u 0.01) 20degC)
 (source chip (power 1W) (region (- 19 u))) (res 0.2))
",
        body.unwrap_or(&box_),
        low.join(" ")
    )
}

#[test]
fn a_heat_interface_turned_under_a_degree_off_the_planes_holds_no_bound_its_bar_breaks() {
    let s = Scratch::new("heat-turned-a-degree");
    for (name, turn, w, bands, claim) in
        [("four-quarter", 0.25, 1.0, &[4.1, 6.1, 8.1, 10.1][..], "< 6750"), ("four-one", 1.0, 1.0, &[4.1, 6.1, 8.1, 10.1][..], "< 6750"), ("thin", 1.0, 0.3, &[9.5][..], "< 11150")]
    {
        let src = format!("{}(require under (max-temperature hot {claim}degC))\n", heat_bands(turn, w, bands, None));
        let d = s.ink(["require", &s.model(&format!("{name}.ink"), &src)]).any();
        let x = &d["requirements"][0];
        assert!(x["status"] == "unknown" && has(&x["undecided"], "not flat along the cells"), "{name}: {}", pretty(x));
    }
}

#[test]
fn a_heat_interface_flat_along_the_cells_in_a_turned_frame_is_decided() {
    let s = Scratch::new("heat-flat-turned-frames");
    let rod = "(max (neg u) (- u 20) (- (sqrt (+ (* v v) (* z z))) 1))";
    for turn in [90.0, 180.0, 270.0] {
        for (name, body, claim) in [("bar", None, "< 6900"), ("rod", Some(rod), "< 9000")] {
            let src = format!("{}(require under (max-temperature hot {claim}degC))\n", heat_bands(turn, 1.0, &[4.1, 6.1, 8.1, 10.1], body));
            let d = s.ink(["require", &s.model(&format!("{name}-{turn}.ink"), &src)]).any();
            let x = &d["requirements"][0];
            assert!(x["status"] == "holds", "{name} turned {turn}: {}", pretty(x));
            assert!(!x.to_string().contains("an interface between materials"), "{name} turned {turn}: {}", pretty(x));
        }
    }
    let src = "(def part (max (neg x) (- x 20) (- (sqrt (+ (* y y) (* z z))) 1)))
(study s (shape part) (elastic (E (* 1MPa (select (max (- 9.5 x) (- x 10.5)) 2000 200000))) (nu 0) (yield 250MPa))
 (fix a (- x 0.001) (move 0 0 0))
 (fix b (- 19.999 x) (move 0.01 0 0)) (res 0.25))
(require far (max-stress s < 100MPa (excluding support-margin)))
";
    let d = s.ink(["require", &s.model("pulled-rod.ink", src)]).any();
    assert!(d["requirements"][0]["status"] == "holds", "{}", pretty(&d["requirements"][0]));
}

#[test]
fn heat_checks_the_material_input_in_the_claims_scope() {
    let s = Scratch::new("transport-units");
    let heat = "(study h (shape (box 8 4 4)) (heat (k prop)) (temperature wall (+ x 3) 20degC) (source heater (power 0.01W) (region (- 3 x))) (res 1))";
    let m = s.model("bad.ink", &format!("(import \"std\") (param prop 1000000000W/m/K) {heat}"));
    let d = s.ink(["check", &m]).err();
    message_has(&d["error"]["message"], &["prop=1000000000", "W/m/K", "0.00001..100000"]);
    let form = heat.replace("(k prop)", "(k 10W/m/K) (capacity prop)");
    for value in ["0", "0.0005", "4184000"] {
        let m = s.model("capacity.ink", &format!("(import \"std\") (param prop {value}J/kg/K) {form}"));
        let d = s.ink(["check", &m]).err();
        message_has(&d["error"]["message"], &[&format!("prop={value}"), "0.001..20000", "J/kg/K"]);
    }
    let m = s.model("capacity.ink", &format!("(import \"std\") (param prop 4184J/kg/K) {form}"));
    s.ink(["check", &m]).ok();
    let m = s.model(
        "capacity-band.ink",
        &format!(
            "(import \"std\") (param prop 4184J/kg/K) {} (require temp (max-temperature h < 100degC)) (require width (value 8 < 7))",
            heat.replace("(k prop)", "(k 10W/m/K) (capacity prop)")
        ),
    );
    let d = s.ink(["require", &m, "--param", "prop=4000:40000"]).err();
    message_has(&d["error"]["message"], &["prop"]);
    let m = s.model("transient.ink", &std::fs::read_to_string(fixture("stress-reads/transient-heat.ink")).unwrap().replace("(capacity 500J/kg/K)", "(capacity 500000J/kg/K)"));
    message_has(&s.ink(["require", &m]).err()["error"]["message"], &["500000", "0.001..20000"]);
    let m = s.model("band.ink", &format!("(import \"std\") (param prop 0.1W/m/K) {heat} (require temp (max-temperature h < 100degC)) (require width (value 8 < 7))"));
    let d = s.ink(["require", &m, "--param", "prop=1W/m/K:1000000W/m/K"]).any();
    assert_eq!(d["requirements"][0]["status"], "unknown");
    message_has(&d["requirements"][0]["unavailable"], &["prop=1..1000000", "0.00001..100000", "W/m/K"]);
    assert_eq!(d["requirements"][1]["status"], "fails");
}

#[test]
fn a_study_loaded_from_the_model_is_read_at_the_models_steps_not_at_even_ones() {
    let sc = Scratch::new("study-alias");
    let src = r#"(import "std")
(gravity 0 0 0)
(t-span 0 1s)
(body joint (shape (box 4 4 4)) (attr material "steel"))
(assembly root (instance lever joint (at) (turn z 0)))
(load wind root/lever (force 0 (* 100N (sin (* 23040deg/s t))) 0))
(def wind (reaction root/lever))
(study bar (shape (move (box 100 10 10) 50 0 0)) (elastic (material aluminum-6061)) (fix wall (- x 0.25))
  (load tip (force 0 (nth wind 1) 0) (region (- 99.5 x))) (res 2))
(require stiff (max-displacement bar < 0.3mm))
"#;
    let d = sc.ink(["require", &sc.model("alias.ink", src)]).any();
    let a = &d["requirements"][0];
    assert!(verdict(a) == "fails estimate" && (0.5..0.65).contains(&a["value"].as_f64().unwrap_or(0.0)), "{}", pretty(&d));
    let d = sc.ink(["require", &sc.model("faster.ink", &src.replace("23040deg/s", "2304000deg/s"))]).any();
    let a = &d["requirements"][0];
    assert!(verdict(a) == "unknown" && pretty(a).contains("not settled between the moments read"), "{}", pretty(&d));
    assert!(d["all_yes"] == false, "{}", pretty(&d));
}

#[test]
fn an_estimates_condition_is_shown_over_the_clock_it_is_read_on() {
    let sc = Scratch::new("study-estimate-clock");
    let src = r#"(import "std")
(study heater (shape (box 8 8 2))
  (heat (k 20W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))
  (convection air -1 (coefficient 10W/m2/K) (ambient 20degC))
  (source heat (power (estimate-when (* 1W (+ 1 (/ t 1s))) (< t LIMIT) "startup only")) (region -1))
  (transient (duration 1s) (steps 2) (initial 20degC)) (res 2))
(require warm (max-temperature heater < 500degC))
"#;
    let model = sc.model("heater.ink", &src.replace("LIMIT", ".25s"));
    for t in ["0", "0.1", "0.5"] {
        let d = sc.ink(["require", &model, "--t", t]).any();
        assert!(statuses(&d)["warm"] == "unknown" && pretty(&d).contains("startup only"), "t {t}: {}", pretty(&d));
    }
    let model = sc.model("whole.ink", &src.replace("LIMIT", "2s"));
    let d = sc.ink(["require", &model, "--t", "0.5"]).any();
    assert_eq!(statuses(&d)["warm"], "holds estimate", "{}", pretty(&d));
}

#[test]
fn a_transient_refuses_a_power_with_no_value_at_a_moment_it_reads() {
    let sc = Scratch::new("study-nan-power");
    let src = r#"(import "std")
(study heater (shape (box 8 8 2))
  (heat (k 20W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))
  (convection air -1 (coefficient 10W/m2/K) (ambient 20degC))
  (source heat (power (* 1W (+ 1 (pow (- 0.5 (/ t 1s)) 0.5)))) (region -1))
  (transient (duration 1s) (steps 2) (initial 20degC)) (res 2))
(require warm (max-temperature heater < 500degC))
"#;
    let d = sc.ink(["require", &sc.model("heater.ink", src)]).any();
    let said = d.to_string();
    assert!(said.contains("source 'heat'") && said.contains("a negative base to a power that is not a whole number at t = 0.75"), "{}", pretty(&d));
}

#[test]
fn a_pulse_ending_between_steps_is_not_read_low() {
    let sc = Scratch::new("st-pulse-between-steps");
    let f = sc.model(
        "pulse.ink",
        r#"(import "std")
(def cube (move (box 7.3 7.3 7.3) 1.19 -2.03 0.77))
(study s (shape cube) (heat (k 400W/m/K) (density 8960kg/m3) (capacity 385J/kg/K))
  (convection air (face cube) (coefficient 3000W/m2/K) (ambient 20degC))
  (source heater (power (* 5W (select (- t 3.3s) 1 0))) (region -1))
  (transient (duration 10s) (steps 23) (initial 20degC))
  (res 0.7))
(require q (max-temperature s < 24.68degC))"#,
    );
    let a = first(&sc.ink(["require", &f]).any());
    assert_ne!(a["status"], "holds", "{}", pretty(&a));
}

#[test]
fn single_grid_film_area() {
    let sc = Scratch::new("film-edge");
    let file = sc.model(
        "plate.ink",
        r#"(import "std")
(def side (- (abs x) 1.4))
(def top (- z 1))
(def metal (max side (- (abs y) 1) top (neg z) (* 0.7071067811865475 (+ side top 0.1))))
(study steady (shape metal) (heat (k 167W/m/K))
  (source pad (power 0.00308W) (region (move (box 2 2 1) 0 0 0.5)))
  (convection air (- 0.01 z) (coefficient 6W/m2/K) (ambient 30.5degC))
  (res 0.3333333333333333))
(require cool (max-temperature steady < 65degC))"#,
    );
    let solve = |pitch: &str| {
        let d = sc.ink(["solve", &file, "--res", pitch]).ok();
        let area = n(&d["reactions"][0]["landed"]["area_mm2"]);
        let peak = n(&d["results"]["max_temperature"]["value"]);
        assert_eq!(d["solver"]["converged"], true);
        assert_eq!(d["surface_measures"][0]["shortfall_mm2"], 0.0);
        assert_eq!(d["surface_measures"][0]["excess_mm2"], 0.0);
        let rise = |a: f64| 0.00308 / (6e-6 * a);
        let change = rise(0.99 * area) - rise(area);
        let w = &d["warnings"];
        assert!(any_has(w, "convection 'air': single grid") && any_has(w, &format!("{area:.2} mm2")) && any_has(w, &format!("{change:.4} K")), "{w}");
        (area, peak)
    };
    // Top and four walls above z=0.01, less two strips replaced by bevels
    // and four triangular corners cut from the ends.
    let exact = 2.8 * 2.0 + 2.0 * (2.8 + 2.0) * 0.99 - 2.0 * 2.0 * 0.1 * (2.0 - 2.0_f64.sqrt()) - 4.0 * 0.1 * 0.1 / 2.0;
    // The bevel is narrower than a mesh cell on the first four. All of the power leaves by this area: 65.07 C.
    for pitch in ["0.5", "0.3333333333333333", "0.3125", "0.25", "0.1"] {
        let (area, peak) = solve(pitch);
        assert!((area / exact - 1.0).abs() < 5e-4 && (peak - 65.07).abs() < 0.02, "{pitch} mm: {area} vs {exact}, {peak} C");
    }
    let claim = &sc.ink(["require", &file]).any()["requirements"][0];
    assert!(claim["status"] == "unknown" && has(&claim["estimate"], "three grids converging faster than their elements can"), "{claim}");
    assert!((n(&claim["value"]) - 65.07).abs() < 0.02 && n(&claim["grid_error"]) > 0.07, "{claim}");
}

/// A diode's carrier, bored, under a film of `coefficient` W/m2/K.
fn carrier(coefficient: &str) -> String {
    format!(
        r#"(import "std")
(study diode (shape (subtract (box 40.64 40.64 8.89) (cylinder-z 3 12))) (heat (k 167W/m/K))
  (source flange (power 1W) (region (cylinder-z 5 5)))
  (convection ambient -1 (coefficient {coefficient}W/m2/K) (ambient 25degC)) (res 1))"#
    )
}

/// On 2 mm cells the bore just grazes a sample's face, which gave its cell a negative stiffness and stopped the solve.
#[test]
fn a_face_that_grazes_a_sample_solves_as_on_any_other_grid() {
    let sc = Scratch::new("st-grazed");
    let f = sc.model("carrier.ink", &carrier("10"));
    let hottest = |res: &str| n(&fresh(&sc, ["solve", &f, "--res", res]).ok()["results"]["max_temperature"]["value"]);
    let (grazed, other) = (hottest("2"), hottest("1.5"));
    assert!((grazed - other).abs() < 0.03, "{grazed} C against {other} C");
}

#[test]
fn a_solve_that_does_not_converge_is_an_error() {
    let sc = Scratch::new("st-not-converged");
    // So little heat is shed that rounding hides it: nothing sets the carrier's temperature.
    let f = sc.model("carrier.ink", &carrier("1e-12"));
    let r = fresh(&sc, ["solve", &f, "--res", "2"]).run();
    let d = r.json();
    assert!(r.code == Some(1) && d["ok"] == false && d.get("results").is_none(), "{:?}: {}", r.code, pretty(&d));
    message_has(&d["error"]["message"], &["study 'diode' failed on cells of 2 mm", "did not reach its tolerance", "relative residual"]);
    message_has(&d["error"]["hint"], &["--res MM", "--setup"]);
    let plain = fresh(&sc, ["solve", &f, "--res", "2", "--plain"]).run();
    assert!(plain.code == Some(1) && plain.stdout.contains("did not reach its tolerance"), "{}", plain.stdout);
}
