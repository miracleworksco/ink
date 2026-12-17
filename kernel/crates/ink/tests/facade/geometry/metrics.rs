use super::*;

#[test]
fn packages_bring_their_own_metrics() {
    use ink::lang::{Claim, Form, Measured, Outcome, Package, Reader, Registry, RunOpts};
    use ink::sexp::Sexp;
    use std::sync::Arc;
    struct Gauge;
    struct GaugeForm(String, u32);
    struct Reading(f64);
    impl Package for Gauge {
        fn name(&self) -> &'static str {
            "gauge"
        }
        fn forms(&self) -> &'static [&'static str] {
            &["gauge"]
        }
        fn metrics(&self) -> &'static [(&'static str, &'static str)] {
            &[("reading", "the value a gauge reads")]
        }
        fn read(&self, r: &mut Reader, form: &Sexp, _head: &str, args: &[Sexp]) -> Result<Arc<dyn Form>, ink::InkError> {
            let [name, e] = args else { return Err(r.err(form, "usage: (gauge name expr)")) };
            Ok(Arc::new(GaugeForm(r.name(name)?, r.field(e)?)))
        }
    }
    impl Form for GaugeForm {
        fn name(&self) -> &str {
            &self.0
        }
        fn metrics(&self) -> Vec<&'static str> {
            vec!["reading"]
        }
        fn run(&self, doc: &mut Doc, ctx: &Ctx, _opts: &RunOpts) -> Result<Box<dyn Outcome>, ink::InkError> {
            Ok(Box::new(Reading(doc.scalar(self.1, ctx))))
        }
    }
    impl Outcome for Reading {
        fn field(&self, _: &str) -> Option<ink::grid::GridData> {
            None
        }
        fn metric(&self, m: &str) -> Option<Measured> {
            (m == "reading").then(|| Measured { value: Ok(self.0), unbounded: None, ..Measured::none(String::new()) })
        }
        fn failure(&self) -> Option<String> {
            (self.0 < 0.0).then(|| "the gauge reads below its range".into())
        }
    }
    static GAUGES: Registry = Registry::new(&[&Gauge]);
    let src = "(param p 3)\n(gauge g (* 2 p))\n(require low (reading g < 10))";
    let mut d = Doc::load_str_in(&GAUGES, src, "test", Path::new(ROOT), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let Claim::Metric { metric, value, .. } = &d.asserts[0].claim else { panic!("not a metric claim") };
    assert_eq!((metric.package, metric.form.as_str(), metric.metric, *value), ("gauge", "g", "reading", 10.0));
    let (f, ctx) = (d.ext_form(Some("gauge"), "g").unwrap().form.clone(), d.ctx(&[], 0.0).unwrap());
    assert_eq!(f.run(&mut d, &ctx, &RunOpts::default()).unwrap().metric("reading").map(|m| m.value), Some(Ok(6.0)));
    let e = Doc::load_str_in(&GAUGES, "(param p 3)\n(gauge g (* 2 p))\n(require low (reading g < 10 (of needle)))", "test", Path::new(ROOT), &[]).err().unwrap();
    assert!(e.message.contains("'reading' of gauge 'g' is of the whole gauge, and takes no (of ...)") && e.line == 3, "{e:?}");
    let out = f.run(&mut d, &ctx, &RunOpts::default()).unwrap();
    assert!(out.metric_of("reading", Some("needle")).is_none() && out.metric_of("reading", None).is_some_and(|m| m.value == Ok(6.0)));
    let broken = Doc::load_str_in(&GAUGES, "(param p -1)\n(gauge g (* 2 p))\n(require low (reading g < 10))", "test", Path::new(ROOT), &[]).unwrap();
    let mut v = default_view(broken);
    let c = ink::claims::run_asserts(&mut v, None, false, ink::claims::ClaimOptions::default()).unwrap().asserts.remove(0).check;
    assert!(
        c.status == ink::claims::Status::Unknown
            && matches!(&c.evidence, ink::claims::Evidence::Metric { measured, .. } if measured.value.as_ref().is_err_and(|w| w.contains("below its range"))),
        "{c:?}"
    );
    let dir = crate::common::Scratch::new("gauge");
    std::fs::write(dir.join("gauges.ink"), "(param p 3)\n(gauge g (* 2 p))\n").unwrap();
    let main = "(import \"gauges.ink\" as m)\n(require low (reading m.g < 10))";
    let d2 = Doc::load_str_in(&GAUGES, main, "test", &dir, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(matches!(&d2.asserts[0].claim, Claim::Metric { metric, .. } if metric.form == "m.g"));
    let e = ink::load_str(src, "test", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("unknown top-level form 'gauge'"), "{e:?}");
}

#[test]
fn a_package_metric_may_be_asked_of_one_part() {
    use ink::claims::{ClaimOptions, Evidence, Status, run_asserts};
    use ink::lang::{Claim, Excluded, Form, Measured, Outcome, Package, Reader, Registry, RunOpts};
    use ink::sexp::Sexp;
    use std::sync::Arc;
    struct Tunnel;
    struct TunnelForm(String, u32);
    struct Drags(f64);
    impl Package for Tunnel {
        fn name(&self) -> &'static str {
            "tunnel"
        }
        fn forms(&self) -> &'static [&'static str] {
            &["tunnel"]
        }
        fn metrics(&self) -> &'static [(&'static str, &'static str)] {
            &[("drag", "the drag on what the tunnel holds"), ("lift", "the lift on what the tunnel holds"), ("flow-in", "the flow into a port")]
        }
        fn exclusions(&self) -> &'static [(&'static str, &'static str)] {
            &[("walls", "the drag on the tunnel's walls")]
        }
        fn read(&self, r: &mut Reader, form: &Sexp, _head: &str, args: &[Sexp]) -> Result<Arc<dyn Form>, ink::InkError> {
            let [name, e] = args else { return Err(r.err(form, "usage: (tunnel name expr)")) };
            Ok(Arc::new(TunnelForm(r.name(name)?, r.field(e)?)))
        }
    }
    impl Form for TunnelForm {
        fn name(&self) -> &str {
            &self.0
        }
        fn metrics(&self) -> Vec<&'static str> {
            vec!["drag", "lift", "flow-in"]
        }
        fn metric_parts(&self, metric: &str) -> Vec<String> {
            match metric {
                "drag" => vec!["car".into(), "wing".into()],
                "flow-in" => vec!["inlet".into(), "outlet".into()],
                _ => Vec::new(),
            }
        }
        fn metric_whole(&self, metric: &str) -> bool {
            metric != "flow-in"
        }
        fn run(&self, doc: &mut Doc, ctx: &Ctx, _opts: &RunOpts) -> Result<Box<dyn Outcome>, ink::InkError> {
            Ok(Box::new(Drags(doc.scalar(self.1, ctx))))
        }
        fn worst_reads(&self) -> Vec<(String, Vec<u32>)> {
            vec![("speed".into(), vec![self.1])]
        }
        fn linear_in_worst(&self, metric: &str) -> Option<bool> {
            (metric == "drag").then_some(false)
        }
        fn of_sums(&self, outcomes: &[&dyn Outcome], weights: &[Vec<f64>], metric: &str) -> Option<Vec<Measured>> {
            let p: Vec<f64> = outcomes.iter().map(|o| o.as_any()?.downcast_ref::<Drags>().map(|d| d.0)).collect::<Option<_>>()?;
            weights.iter().map(|w| Drags(w.iter().zip(&p).map(|(w, p)| w * p).sum()).metric(metric)).collect()
        }
    }
    impl Outcome for Drags {
        fn as_any(&self) -> Option<&dyn std::any::Any> {
            Some(self)
        }
        fn metric(&self, m: &str) -> Option<Measured> {
            self.metric_of(m, None)
        }
        fn metric_of(&self, m: &str, of: Option<&str>) -> Option<Measured> {
            let x = match (m, of) {
                ("drag", None) => 3.0 * self.0,
                ("drag", Some("car")) => self.0,
                ("drag", Some("wing")) => 2.0 * self.0,
                ("lift", None) => 0.5,
                ("flow-in", Some("inlet")) => 4.0,
                _ => return None,
            };
            let walls = Excluded {
                possible: false,
                key: "walls",
                value: x + 1.0,
                at: None,
                what: "the drag on the tunnel's walls".into(),
                decide: "count the walls".into(),
                singular: false,
            };
            Some(Measured { value: Ok(x), excluded: if m == "drag" { vec![walls] } else { Vec::new() }, unbounded: None, ..Measured::none(String::new()) })
        }
    }
    static TUNNELS: Registry = Registry::new(&[&Tunnel]);
    let load = |claims: &str| Doc::load_str_in(&TUNNELS, &format!("(param p 3)\n(tunnel t p)\n{claims}"), "test", Path::new(ROOT), &[]);
    let d = load(
        "(require car (drag t < 3.5 (of car) (excluding walls)))
         (require car-first (drag t < 3.5 (excluding walls) (of car)))
         (require wing (drag t < 3.5 (of wing) (excluding walls)))
         (require car-walls (drag t < 3.5 (of car)))
         (require whole (drag t < 9.5 (excluding walls)))
         (require lift (lift t < 1))",
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let of = |k: usize| match &d.asserts[k].claim {
        Claim::Metric { metric, excluding, .. } => (metric.of.clone(), excluding.clone()),
        _ => panic!("claim {k} is not a metric claim"),
    };
    let car = (Some("car".to_string()), vec!["walls"]);
    assert_eq!((of(0), of(1), of(2).0, of(3), of(4), of(5)), (car.clone(), car, Some("wing".into()), (Some("car".into()), vec![]), (None, vec!["walls"]), (None, vec![])));
    let mut v = default_view(d);
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let got = |name: &str| r.asserts.iter().find(|a| a.name == name).unwrap_or_else(|| panic!("no {name}"));
    let value = |name: &str| match &got(name).check.evidence {
        Evidence::Metric { measured, of, .. } => (measured.value.clone().unwrap(), of.clone()),
        e => panic!("{name}: {e:?}"),
    };
    assert_eq!(value("car"), (3.0, Some("car".into())));
    assert_eq!(value("wing"), (6.0, Some("wing".into())));
    assert_eq!(value("whole"), (9.0, None));
    let status = |name: &str| got(name).check.status;
    assert_eq!(
        ["car", "car-first", "wing", "car-walls", "whole", "lift"].map(status),
        [Status::Holds, Status::Holds, Status::Fails, Status::Unknown, Status::Holds, Status::Holds]
    );
    let Evidence::Metric { undecided: Some((_, how)), .. } = &got("car-walls").check.evidence else { panic!("{:?}", got("car-walls")) };
    assert!(how.contains("(drag t ... (of car) (excluding walls))"), "{how}");
    assert_eq!(got("wing").claim, "(drag t < 3.5 (of wing) (excluding walls))");
    let row = |name: &str| ink::lang::answer::check_json(&got(name).check, &[]);
    let (car, wing, whole) = (row("car"), row("wing"), row("whole"));
    assert_eq!((car["of"].as_str(), wing["of"].as_str(), whole.get("of"), car["tunnel"].as_str()), (Some("car"), Some("wing"), None, Some("t")));
    let error = |claim: &str| load(claim).err().unwrap_or_else(|| panic!("{claim} loaded"));
    let refused = [
        ("(require x (drag t < 5 (of door)))", "tunnel 't' has no 'drag' of 'door'"),
        ("(require x (drag t < 5 (of car) (of wing)))", "a claim has more than one (of ...)"),
        ("(require x (lift t < 5 (of car)))", "'lift' of tunnel 't' is of the whole tunnel, and takes no (of ...)"),
        ("(require x (drag t < 5 (of \"car\")))", "expected a name in (of NAME)"),
        ("(require x (drag t < 5 (of car wing)))", "expected (of NAME), one name"),
        ("(require x (drag t < 5 (of)))", "expected (of NAME), one name"),
        ("(require x (drag t < 5 (at car)))", "expected (of NAME) or (excluding KEY ...)"),
        ("(require x (drag t < 5 (of car) (excluding floor)))", "'drag' leaves out nothing called floor"),
    ];
    for (claim, said) in refused {
        let e = error(claim);
        assert!(e.message.contains(said) && e.line == 3, "{claim}: {e:?}");
    }
    let e = error("(require x (drag t < 5 (of door)))");
    assert!(e.hint.as_deref().is_some_and(|h| h.contains("its 'drag' is of: car, wing")), "{e:?}");
    let e = error("(require x (flow-in t > 1))");
    assert!(e.message.contains("'flow-in' of tunnel 't' must name a part with (of NAME)") && e.line == 3, "{e:?}");
    assert!(e.hint.as_deref().is_some_and(|h| h.contains("ask it with (of NAME): inlet, outlet")), "{e:?}");
    let d_port = load("(require port (flow-in t > 1 (of inlet)))").unwrap();
    let mut v_port = ink::view::ModelView::new(d_port, Ctx::new(0.0, vec![]));
    let r_port = run_asserts(&mut v_port, None, false, ClaimOptions::default()).unwrap();
    assert_eq!(r_port.asserts[0].check.status, Status::Holds);
    let e = ink::load_str("(import \"std\")\n(def b (box 2 2 2))\n(require x (min-thickness b > 0.1 (of car)))", "test", Path::new(ROOT)).err().unwrap();
    assert!(e.message.contains("'min-thickness' is a metric of a shape, and takes no (of ...)") && e.line == 3, "{e:?}");
    let src = "(t-span 0s 1s)\n(param p 3)\n(tunnel t (+ 1 (* 2 (/ t 1s))))
               (require whole (drag t < 9.5 (excluding walls)))
               (require car (drag t < 3.5 (of car) (excluding walls)))";
    let d = Doc::load_str_in(&TUNNELS, src, "test", Path::new(ROOT), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let mut v = default_view(d);
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let measured = |k: usize| match &r.asserts[k].check.evidence {
        Evidence::Metric { measured, .. } => measured.clone(),
        e => panic!("{e:?}"),
    };
    let (whole, car) = (measured(0), measured(1));
    assert_eq!((whole.value.clone(), r.asserts[0].check.status), (Ok(9.0), Status::Holds), "{whole:?}");
    assert_eq!((car.value.clone(), r.asserts[1].check.status), (Ok(3.0), Status::Unknown), "{car:?}");
    assert!(car.unseen.as_deref().is_some_and(|u| u.contains("'drag' of 'car' is asked of one part")), "{car:?}");
}

#[test]
fn a_banded_metric_holds_only_where_its_whole_band_does() {
    let src =
        "(param p 3)\n(gauge g (* 2 p))\n(require under (reading g < 8))\n(require near (reading g < 7.5))\n(require over (reading g > 8))\n(require above (reading g > 7.5))";
    let d = Doc::load_str_in(&crate::banded::GRID_GAUGE, src, "test", Path::new(ROOT), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let mut v = default_view(d);
    let answers = ink::claims::run_asserts(&mut v, None, false, ink::claims::ClaimOptions::default()).unwrap().asserts;
    let status: Vec<_> = answers.iter().map(|a| a.check.status).collect();
    use ink::claims::Status::*;
    assert_eq!(status, [Holds, Unknown, Fails, Unknown], "{answers:?}");
    let near = &answers[1].check;
    assert!(
        matches!(&near.evidence, ink::claims::Evidence::Metric { undecided: Some((why, _)), grid_error: Some((e, _)), .. }
            if why.contains("4.375 to 7.625") && why.contains("comes from placement") && (e - 0.625).abs() < 1e-12),
        "{near:?}"
    );
}
