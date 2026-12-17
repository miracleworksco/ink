use super::*;

#[test]
fn the_units_cases_come_out_as_expected() {
    static CORE: Registry = Registry::new(&[]);
    let names = include_str!("../units_cases/names.ink");
    let mut got = String::new();
    for case in include_str!("../units_cases/cases.txt").lines().filter(|l| !l.trim().is_empty()) {
        let answer = match Doc::load_str_in(&CORE, &format!("{names} (def v {case})"), "t", Path::new("."), &[]) {
            Err(e) => format!("ERROR {}", e.message.split(':').next().unwrap_or_default()),
            Ok(d) => match d.def("v").cloned() {
                Some(Value::Field(n, said)) => {
                    let unit = said.as_ref().map_or("-", |s| if std::ptr::eq(s.unit, &units::DIFFERENCE) { "K difference" } else { s.unit.quantity.unit() });
                    let show = |x: f64| format!("{:.6}", x).trim_end_matches('0').trim_end_matches('.').to_string();
                    let read = said.as_ref().and_then(|s| s.read()).filter(|(_, times)| *times != 1.0);
                    let read =
                        read.map_or(String::new(), |(q, times)| format!(", read as {} {}", d.g.as_const(n).map_or("not constant".to_string(), |x| show(x * times)), q.unit()));
                    format!("{} {unit}{read}", d.g.as_const(n).map_or("not constant".to_string(), show))
                }
                _ => "not a number".to_string(),
            },
        };
        got += &format!("{case}  =>  {answer}\n");
    }
    if got != include_str!("../units_cases/expected.txt") {
        panic!("the units cases differ from units_cases/expected.txt; they are now:\n{got}");
    }
}

#[test]
fn a_product_is_one_value_however_it_is_grouped() {
    static CORE: Registry = Registry::new(&[]);
    const FACTORS: [&str; 14] = ["90deg", "2rad", "60rpm", "3rad/s", "2mm", "1in", "1.5N*m", "4N", "0.5s", "2kg", "3m/s2", "2MPa", "3", "(/ 1 2mm)"];
    fn groupings(items: &[&str], by: &str, defs: bool, n: &mut usize) -> Vec<(String, String)> {
        if let [one] = items {
            return vec![(one.to_string(), String::new())];
        }
        let mut all = Vec::new();
        for cut in 1..items.len() {
            for (a, da) in groupings(&items[..cut], by, defs, n) {
                for (b, db) in groupings(&items[cut..], by, defs, n) {
                    let product = format!("({by} {a} {b})");
                    if defs {
                        *n += 1;
                        all.push((format!("g{n}"), format!("{da}{db}(def g{n} {product})\n")));
                    } else {
                        all.push((product, String::new()));
                    }
                }
            }
        }
        all
    }
    fn orders(items: &mut Vec<usize>, k: usize, all: &mut Vec<Vec<usize>>) {
        if k == items.len() {
            return all.push(items.clone());
        }
        for i in k..items.len() {
            items.swap(k, i);
            orders(items, k + 1, all);
            items.swap(k, i);
        }
    }
    let (mut written, mut sets) = (0, 0);
    for a in 0..14 {
        for b in a + 1..14 {
            for c in b + 1..14 {
                for d in c + 1..14 {
                    let (mut all, mut src, mut n) = (Vec::new(), String::from("(fn mul (p q) (* p q))\n"), 0);
                    orders(&mut vec![a, b, c, d], 0, &mut all);
                    let mut names = Vec::new();
                    for order in &all {
                        let items: Vec<&str> = order.iter().map(|i| FACTORS[*i]).collect();
                        let flat = items.join(" ");
                        let mut ways = vec![(format!("(* {flat})"), String::new())];
                        ways.extend(["fold * 1", "reduce *", "apply *"].map(|by| (format!("({by} (vec {flat}))"), String::new())));
                        ways.extend(groupings(&items, "*", false, &mut n));
                        ways.extend(groupings(&items, "mul", false, &mut n));
                        ways.extend(groupings(&items, "*", true, &mut n));
                        for (value, defs) in ways {
                            names.push((format!("v{}", names.len()), value.clone()));
                            src += &format!("{defs}(def v{} {value})\n", names.len() - 1);
                        }
                    }
                    let doc = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{}: {}", e.line, e.message));
                    let of = |name: &str| {
                        let Some(Value::Field(f, said)) = doc.def(name).cloned() else { panic!("{name}") };
                        let said = said.map(|s| (s.unit.quantity, s.dims().map(|d| d.0), s.read().map(|r| r.0)));
                        (doc.g.as_const(f).unwrap(), said)
                    };
                    let first = of("v0");
                    for (name, value) in &names {
                        let got = of(name);
                        assert!((got.0 - first.0).abs() <= 1e-12 * first.0.abs() && got.1 == first.1, "{value} is {got:?}, but {} is {first:?}", names[0].1);
                    }
                    written += names.len();
                    sets += 1;
                }
            }
        }
    }
    assert_eq!((sets, written), (1001, 1001 * 24 * 19));
}

#[test]
fn a_value_carries_the_unit_it_was_said_in() {
    static CORE: Registry = Registry::new(&[]);
    let fns = "(fn twice (p) (+ p p)) (fn choose (v) (if 1 v 1psi)) (fn other (v) (if 0 v 1psi)) (fn pass (f v) (f v)) (fn id (v) v)";
    let ids: String = (1..=17).map(|i| format!("(fn id{i} (v) ({} v))", if i == 1 { "id".into() } else { format!("id{}", i - 1) })).collect();
    let load = |mass: &str| {
        let src = format!("{fns} {ids} (param pp 50psi) (def r (ranged 1psi 2psi)) (body b (shape (- (max (abs x) (abs y) (abs z)) 1)) (attr mass {mass}))");
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).err().map(|e| e.message)
    };
    let nested = |x: &str| (0..23).fold(x.to_string(), |a, _| format!("(twice {a})"));
    for mass in [
        "(let ((p 50psi)) p)".to_string(),
        nested("1psi"),
        "(other 5g)".into(),
        "(pass id 1psi)".into(),
        "(let ((g id)) (g 1psi))".into(),
        "(id17 1psi)".into(),
        "(nth (map id (vec 1psi)) 0)".into(),
        "(reduce + (vec 1psi 2psi))".into(),
        "(- (max pp 0) 1psi)".into(),
        "r".into(),
        "(* 2 1psi)".into(),
    ] {
        let e = load(&mass).unwrap_or_else(|| panic!("{mass}: accepted"));
        assert!(e.starts_with("attr mass takes a mass") && e.contains("psi (t:1)"), "{mass}: {e}");
    }
    for mass in ["(choose 5g)", "(* 2g/mm3 4mm3)", "(/ (* 2g 3mm) 1mm)", "(* 2 (/ 6g 3))", &nested("1g")] {
        assert_eq!(load(mass), None, "{mass}");
    }
    let e = load("(* 2s 1N)").unwrap();
    assert!(e.starts_with("attr mass takes a mass (g), but the value worked out at t:1 is g mm/s, not a mass"), "{e}");
    for (mass, is) in
        [("(* 2mm 1psi)", "a stiffness"), ("(/ 10N 2mm2)", "a pressure or stress"), ("(* 10kg 9.81m/s2)", "a force"), ("(square 2mm)", "an area"), ("(pow 2mm 3)", "a volume")]
    {
        let e = load(mass).unwrap_or_else(|| panic!("{mass}: accepted"));
        assert!(e.starts_with("attr mass takes a mass") && e.contains(&format!("{is} worked out at t:1")), "{mass}: {e}");
    }
    let number = |value: &str| {
        let d = Doc::load_str_in(&CORE, &format!("(def v {value})"), "t", Path::new("."), &[]).unwrap_or_else(|e| panic!("{value}: {}", e.message));
        let Some(Value::Field(n, said)) = d.def("v").cloned() else { panic!() };
        (d.g.as_const(n).unwrap(), said.map(|s| s.unit.name))
    };
    assert_eq!(number("(* 10kg 9.81m/s2)").1, Some("N"));
    assert!((number("(* 10kg 9.81m/s2)").0 - 98.1).abs() < 1e-9);
    assert_eq!([number("(/ 2in 4mm)"), number("(* 3000rpm 2s)"), number("(/ 360 60rpm)")], [(12.7, None), (36000.0, Some("deg")), (1.0, Some("?"))]);
    assert_eq!(
        [number("(/ 360deg 60rpm)"), number("(+ 90deg 0rad)"), number("(* (/ 124200deg 1397mm) 1397mm/s)")],
        [(1.0, Some("s")), (90.0, Some("deg")), (124200.0, Some("deg/s"))]
    );
    assert!((number("(sin 30deg)").0 - 0.5).abs() < 1e-12 && (number("(cos 1rad)").0 - 1f64.cos()).abs() < 1e-12 && number("(sin 30)").0 == 30f64.sin());
    let read = |value: &str, is: f64, unit: &str| {
        let d = Doc::load_str_in(&CORE, &format!("(def v {value})"), "t", Path::new("."), &[]).unwrap();
        let Some(Value::Field(n, Some(said))) = d.def("v").cloned() else { panic!("{value}") };
        let (q, times) = said.read().unwrap_or_else(|| panic!("{value}: no quantity"));
        let x = d.g.as_const(n).unwrap() * times;
        assert!(said.unit.quantity == Quantity::Other && (x - is).abs() <= 1e-9 * is.abs() && q.unit() == unit, "{value}: {x} {}", q.unit());
    };
    read("(* 1N*m 60rpm)", std::f64::consts::TAU, "W");
    read("(* 2mm 60rpm)", 2.0 * std::f64::consts::TAU, "mm/s");
    read("(* 2mm 90deg)", std::f64::consts::PI, "mm");
    read("(/ 1kW 60rpm)", 1e6 / std::f64::consts::TAU, "N*mm");
    read("(* (/ 1rad 1mm) (* 2mm2 1rad/s))", 2.0, "mm/s");
    let slot = |limits: &str| {
        let src = format!("(body b (shape (- x 1))) (assembly root (instance a b (at) {limits}))");
        Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).map(|d| {
            let bounds = d.assemblies[0].instances[0].joint.as_ref().unwrap().speed_limits.unwrap();
            (d.g.as_const(bounds.0).unwrap(), d.g.as_const(bounds.1).unwrap())
        })
    };
    let arc = slot("(slide z 0mm) (speed-limits (* -2mm 60rpm) (* (* 2mm 2) 30rpm))").unwrap();
    assert!((arc.0 + 2.0 * std::f64::consts::TAU).abs() < 1e-9 && (arc.1 - 2.0 * std::f64::consts::TAU).abs() < 1e-9, "{arc:?}");
    assert_eq!(slot("(turn z 0deg) (speed-limits (* (* 2mm 60rpm) (/ -1 2mm)) (* 2mm 60rpm (/ 1 2mm)))").unwrap(), (-360.0, 360.0));
    let no = slot("(turn z 0deg) (speed-limits 0Hz 1Hz)").unwrap_err();
    assert!(no.message.contains("a speed over a radius is radians a second, (* VALUE 1rad); a count of turns a second, (* VALUE 360deg)"), "{}", no.message);
    assert_eq!(slot("(turn z 0deg) (speed-limits 0deg/s (* 360deg 1Hz))").unwrap(), (0.0, 360.0));
    let no = slot("(turn z 0deg) (speed-limits 0deg/s (* 60rpm 90deg))").unwrap_err();
    assert!(no.message.contains("with another power of angle"), "{}", no.message);
    assert_eq!(number("(sqrt (/ (/ 1N*m 1rad) 1kg*m2))").1, Some("?"));
    assert_eq!([number("(rad->deg 1rad)"), number("(rad->deg 1)"), number("(deg->rad 180deg)"), number("(deg->rad 180)")].map(|n| n.1), [None; 4]);
    for (value, is) in
        [("(rad->deg 1rad)", 180.0 / std::f64::consts::PI), ("(rad->deg 1)", 180.0 / std::f64::consts::PI), ("(rad->deg 90deg)", 90.0), ("(deg->rad 180deg)", std::f64::consts::PI)]
    {
        assert!((number(value).0 - is).abs() < 1e-12, "{value}");
    }
    assert!((number("(deg->rad 180)").0 - std::f64::consts::PI).abs() < 1e-12 && (number("(deg->rad 2rad)").0 - 2.0).abs() < 1e-12);
    assert_eq!([number("(* (pow 2N 2) 1N)").1, number("(+ (* 2N 3s) 1)").1, number("(* (floor (* 2N 3mm)) 1N)").1, number("(* (exp 2N) 1mm)").1], [Some("?"); 4]);
    assert_eq!([number("(* (/ (* 2N 3s) 1s) 1mm)"), number("(/ (* 2N 3s) (* 2N 3s))"), number("(* 1m (/ 1 1mm))")], [(6.0, Some("N*mm")), (1.0, None), (1000.0, None)]);
    assert_eq!([number("(* (/ 6 3) 5lbf)").1, number("(/ 5lbf (+ 1 1))").1, number("(sqrt 4mm2)").1, number("(sqrt 4mm)").1], [Some("lbf"), Some("lbf"), Some("mm"), Some("?")]);
    for point in ["300K", "20degC", "68degF"] {
        let e = Doc::load_str_in(&CORE, &format!("(def v (* 2 {point}))"), "t", Path::new("."), &[]).err().unwrap();
        assert!(e.message.starts_with(&format!("a temperature is a point on its scale, not an amount: {point} (t:1) cannot be multiplied")), "{}", e.message);
    }
    assert_eq!([number("(* 2 (- 300K 290K))").0, number("(* 2 (- 30degC 20degC))").0, number("(* 9 (- 100degF 50degF))").0], [20.0, 20.0, 250.0]);
    let e = load("(+ 1g 1psi)").unwrap();
    assert!(e.starts_with("'+' takes values of one quantity, but 1g (t:1) is a mass and 1psi (t:1) is a pressure"), "{e}");
}

#[test]
fn a_temperature_hint_loads_as_written() {
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]);
    let refused = |src: &str| load(src).err().unwrap_or_else(|| panic!("{src}: accepted"));
    let sum = "(param hot 20degC) (def k 3) (def v (+ hot k))";
    let e = refused(sum);
    for (form, replaces) in [("(+ 0degC k)", "k))"), ("(/ (- X 0degC) (- 1degC 0degC))", "hot k")] {
        assert!(e.message.contains(form), "{}", e.message);
        let followed = match replaces {
            "k))" => sum.replace("k))", &format!("{form}))")),
            _ => sum.replace("hot k", &format!("{} k", form.replace('X', "hot"))),
        };
        assert!(load(&followed).is_ok(), "{followed}: {:?}", load(&followed).err());
    }
    let case = "(def k 3) (param hot 20degC (cases 20degC (* 2 k)))";
    let e = refused(case);
    assert!(e.message.ends_with("or of the value worked out: (+ 0degC (* 2 k))"), "{}", e.message);
    assert!(load(&case.replace("(* 2 k)", "(+ 0degC (* 2 k))")).is_ok());
    let e = refused("(body a (shape (box 1 1 1)) (attr T 5)) (def f (by-body a T 20degC))");
    let form = "(+ 0degC (by-body a T 20))";
    assert!(e.message.ends_with(form), "{}", e.message);
    assert!(load(&format!("(body a (shape (box 1 1 1)) (attr T 5)) (def f {form})")).is_ok());
    let at = |src: &str| {
        let d = load(&format!("(def v {src})")).unwrap_or_else(|e| panic!("{src}: {e:?}"));
        let v = d.defs.iter().find(|(n, _)| n == "v").map(|(_, v)| v.clone()).unwrap();
        let Value::Field(f, _) = v else { panic!("{src}") };
        d.load_eval(f)
    };
    for (scaled, u, point, step) in [
        ("(* 80 1degC)", "degC", 160.0, 1.0),
        ("(* 1degC k)", "degC", 160.0, 1.0),
        ("(* 2 68degF)", "degF", (160.0 - 32.0) * 5.0 / 9.0, 5.0 / 9.0),
        ("(/ 300K 2)", "K", 160.0 - 273.15, 1.0),
    ] {
        let e = refused(&format!("(def k 3) (def v {scaled})"));
        let hint = e.hint.unwrap_or_default();
        let worked = if u == "degF" { "(+ 0degF (* (* 80 2) (- 1degF 0degF)))".to_string() } else { format!("(+ 0{u} (* 80 2))") };
        for (form, is) in [(worked, point), (format!("(* 80 (- 1{u} 0{u}))"), 80.0 * step)] {
            assert!(hint.contains(&form), "{scaled}: {hint}");
            assert!((at(&form) - is).abs() < 1e-9, "{form}: {} is not {is}", at(&form));
        }
    }
    let diff = "(def k 3) (def v (+ (- 30degC 20degC) k))";
    let e = refused(diff);
    for form in ["(* k (- 1degC 0degC))", "(/ X (- 1degC 0degC))"] {
        assert!(e.message.contains(form), "{}", e.message);
    }
    let followed = load(&diff.replace("20degC) k)", "20degC) (* k (- 1degC 0degC)))")).unwrap();
    assert!(followed.defs.iter().any(|(n, v)| n == "v" && matches!(v, Value::Field(_, Some(s)) if s.unit.quantity == crate::units::Quantity::Temperature && !s.is_point())));
    assert!((at("(+ (- 30degC 20degC) (* 3 (- 1degC 0degC)))") - 13.0).abs() < 1e-9);
    let e = refused("(def v (+ (- 30degC 20degC) 3))");
    assert!(e.message.ends_with("say it is a difference too: (* 3 (- 1degC 0degC))"), "{}", e.message);
}

#[test]
fn a_sum_keeps_a_unit_with_a_zero_of_its_own() {
    for dev in ["(+ 1degC 33.8degF)", "(+ 33.8degF 1degC)", "(+ 1degC 1K)"] {
        let src = format!("(param temp 20degC (tol -1degC {dev}))");
        let e = Doc::load_str_in(&CORE, &src, "t", Path::new("."), &[]).err().unwrap_or_else(|| panic!("{dev}: accepted"));
        assert!(e.message.starts_with("a tolerance's deviation is a change"), "{dev}: {}", e.message);
    }
    let e = Doc::load_str_in(&CORE, "(param temp 20degC (tol -1degC (+ 1 1K)))", "t", Path::new("."), &[]).err().unwrap();
    assert!(e.message.starts_with("'+' takes values of one quantity, but 1K (t:1) is a temperature and 1 is a bare number"), "{}", e.message);
    let e = Doc::load_str_in(&CORE, "(param dim 1mm (tol -1g 1g))", "t", Path::new("."), &[]).err().unwrap();
    assert!(e.message.starts_with("a tolerance's deviation takes a length"), "{}", e.message);
    assert!(Doc::load_str_in(&CORE, "(param dim 1mm (tol (- 0.1 1um) (+ 0.1 1um)))", "t", Path::new("."), &[]).is_ok());
}

#[test]
fn a_bare_number_where_another_quantity_is_read_is_refused_naming_its_unit() {
    let load = |src: &str| Doc::load_str_in(&CORE, &format!("(import \"std\")\n{src}"), "t", Path::new("."), &[]).err().map(|e| e.message);
    let ball = |attr: &str| format!("(param m 3)\n(body b (shape (sphere 1)) {attr})");
    for (src, says) in [
        (ball("(attr mass 5)"), "attr mass takes a mass, and 5 is a bare number: say its unit (5g, if it is in g)"),
        (ball("(attr density 0.0027)"), "attr density takes a density, and 0.0027 is a bare number: say its unit (0.0027g/mm3, if it is in g/mm3)"),
        (ball("(attr mass (* 2 m))"), "attr mass takes a mass, and (* 2 m) is a bare number: say it where its number is written (5g), or of the value worked out: (* 1g (* 2 m))"),
        ("(t-span 0 2)".into(), "t-span takes a time, and 2 is a bare number: say its unit (2s, if it is in s)"),
        (
            "(body b (shape (- x 1)))\n(assembly a (instance i b (at) (turn z 10deg) (limits -1s 1s)))".into(),
            "limits takes an angle (deg, or a number with its unit: deg rad), but s is a time, written -1s (t:3)",
        ),
        (
            "(t-span 0 1s)\n(def late (- t 300))".into(),
            "'-' takes values of one quantity, but a time worked out at t:3 is a time and 300 is a bare number: say its unit (300s, if it is in s)",
        ),
        (
            "(param p 2MPa)\n(def q (+ p (* 2 0.1)))".into(),
            "'+' takes values of one quantity, but 2MPa (t:2) is a pressure or stress and (* 2 0.1) is a bare number: it says no unit, so it is a length in mm or a pure number. If it is a pressure or stress, say so: (* 1MPa (* 2 0.1)); if the other is meant as a plain number, take its unit out: (/ X 1MPa)",
        ),
        (
            "(param p 2MPa)\n(body b (shape (sphere 1)))\n(require r (value p < 5))".into(),
            "a value claim takes values of one quantity, but 2MPa (t:2) is a pressure or stress and 5 is a bare number: say its unit (5MPa, if it is in MPa)",
        ),
        (
            "(param p 2MPa)\n(body b (shape (sphere 1)))\n(require r (value p < 5N))".into(),
            "'value' takes values of one quantity, but 2MPa (t:2) is a pressure or stress and 5N (t:4) is a force",
        ),
        (
            ball("(attr mass (exp 1g))"),
            "attr mass takes a mass (g), but the value worked out at t:3 lost its unit in a function that takes a pure number: divide what goes in by its unit first ((/ x 1mm), (/ t 1s))",
        ),
        ("(param hot 20degC (tol -1 1degC))".into(), "param hot is written 20degC; give tol bound -1 a unit"),
        (
            "(def f (vec 1N 2N 2N))\n(body b (shape (sphere 1)))\n(require r (value (len f) < 10N))".into(),
            "a value claim takes values of one quantity, but 10N (t:4) is a force and (len f) is a bare number: len counts a list's items, a pure number; a vector's size, which keeps its unit, is std's (norm V), or (len3 X Y Z)",
        ),
    ] {
        assert_eq!(load(&src).as_deref(), Some(says), "{src}");
    }
    let e = load(&ball("(attr mass (* 1g (/ m 2s)))")).unwrap();
    assert!(e.starts_with("attr mass takes a mass (g), but the value worked out at t:3 is g/s, not a mass"), "{e}");
    for src in [
        ball("(attr mass 5g)"),
        ball("(attr mass 0)"),
        "(def r 5)\n(def rate (+ 0deg/s r))\n(body b (shape (sphere 1)) (attr mass (+ 0g (* 2 r))))".into(),
        "(t-span 0 1s)\n(def late (max 0 (- t 0.3s)))".into(),
        ball("(attr mass (* 1g 2 m))"),
        ball("") + "(require small (volume (shape-of b) < 5))",
        ball("") + "(require small (volume (shape-of b) < (* m m m)))",
        "(t-span 0 2s)".into(),
        "(body b (shape (rotate-z (box 1 2 3) 30)))".into(),
    ] {
        assert_eq!(load(&src), None, "{src}");
    }
}

#[test]
fn a_for_keeps_its_values_units() {
    let load = |list: &str| Doc::load_str_in(&CORE, &format!("(for q {list} (body b (shape (- x 1)) (attr mass q)))"), "t", Path::new("."), &[]).err().map(|e| e.message);
    for list in ["(vec 50psi)", "(vec (+ 50psi 1psi))", "(let ((p 50psi)) (vec p))"] {
        let e = load(list).unwrap_or_else(|| panic!("{list}: accepted"));
        assert!(e.starts_with("attr mass takes a mass") && e.contains("written 50psi (t:1)"), "{list}: {e}");
    }
    assert_eq!(load("(vec 5g)"), None);
}

#[test]
fn a_param_given_in_a_unit_is_said_in_it() {
    let dir = Scratch::new("param-units");
    let load = |default: &str, given: &str| {
        let f = dir.join("m.ink");
        std::fs::write(&f, format!("(param m {default})\n(body b (shape (- x 1)) (attr mass m))")).unwrap();
        let a = crate::command::Args::parse(&["eval".into(), f.display().to_string(), "--param".into(), format!("m={given}")]);
        crate::command::param_args(&a).and_then(|p| Doc::load_file_in(&CORE, &f, &p.values)).err().map(|e| e.message)
    };
    let says = |default: &str, given: &str, text: &str| {
        let e = load(default, given).unwrap_or_else(|| panic!("{default} {given}: accepted"));
        assert!(e.contains(text), "{default} {given}: {e}");
    };
    says("5g", "50psi", "--param m: m is a mass, written 5g (");
    says("5g", "50psi", "m.ink:1), but psi is a pressure");
    says("5", "50psi", "attr mass takes a mass");
    says("5", "50psi", "written 50psi (--param m)");
    says("5", "1psi:2psi", "attr mass takes a mass");
    says("5", "1g:2psi", "--param m: a range's ends are one quantity, but g is a mass and psi is a pressure");
    says("5g", "50", "param m is written 5g; give m=50 a unit");
    says("5g", "1mg:2", "give both ends of the range a unit");
    for given in ["50g", "1g:2g", "1mg:2g"] {
        assert_eq!(load("5g", given), None, "{given}");
    }
}

#[test]
fn a_given_unit_travels_with_its_value() {
    let dir = Scratch::new("given-travels");
    let run = |name: &str, src: &str, given: &str| {
        let f = dir.join(name);
        std::fs::write(&f, src).unwrap();
        let a = crate::command::Args::parse(&["eval".into(), f.display().to_string(), "--param".into(), given.into()]);
        crate::command::param_args(&a).and_then(|p| crate::view::ModelView::load_in(&CORE, &f, &p.values, 0.0))
    };
    let size = "(body b (shape (- (max (abs x) (abs y) (abs z)) (ranged 1mm 5mm))))";
    let e = run("size.ink", size, "b 0=500psi").err().expect("a pressure as a length");
    assert!(e.message.contains("--param b 0: b 0 is a length, written 1mm") && e.message.contains("but psi is a pressure"), "{}", e.message);
    assert!(run("size.ink", size, "b 0=0.1in").is_ok());
    let opt = "(param m 0)\n(def v (if (> m 1) m 2mm3))\n(body b (shape (- (max (abs x) (abs y) (abs z)) 0.5)))\n(require a (volume (shape-of b) < v))";
    let v = run("opt.ink", opt, "m=50psi").unwrap_or_else(|e| panic!("{e:?}"));
    let e = v.reload(&[("m".into(), 3.0.into())]).err().expect("a pressure as a volume");
    assert!(e.message.starts_with("volume takes a volume") && e.message.contains("(--param m)"), "{}", e.message);
    assert!(run("opt.ink", opt, "m=50").unwrap().reload(&[("m".into(), 3.0.into())]).is_ok());
    let eps = "(param eps 1) (for v (vec eps) (require a (value 1 > 0) (accuracy v)))";
    for given in ["eps=1degC:274.15K", "eps=274.15K:1degC"] {
        let e = run("eps.ink", eps, given).err().unwrap_or_else(|| panic!("{given}: accepted"));
        assert!(e.message.starts_with("an accuracy is a change, and K reads a point on its scale"), "{given}: {}", e.message);
    }
}
