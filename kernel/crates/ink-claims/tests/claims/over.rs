use ink_claims::*;
use std::cell::Cell;

struct Moment<'a>(&'a [(f64, f64)], usize, &'a Cell<usize>);

impl Tool for Moment<'_> {
    fn ask(&self, asked: &About, _: &mut Claims) -> Option<Fact> {
        let (torque, speed) = self.0[self.1];
        let value = [("torque", torque), ("speed", speed)].into_iter().find(|(what, _)| asked.on == "m" && asked.what == *what)?.1;
        self.2.set(self.2.get() + 1);
        Some(Fact {
            covers: vec![("t".into(), Covers::One)],
            strength: Some(Strength::Estimated),
            notes: vec![format!("at moment {}", self.1)],
            ..Fact::stated(asked.clone(), value, "N", "the motion")
        })
    }
}

struct Curve;

impl Tool for Curve {
    fn ask(&self, asked: &About, claims: &mut Claims) -> Option<Fact> {
        (*asked == about("limit", "m")).then(|| {
            let speed = claims.answer(&about("speed", "m"));
            let mut fact = resting(asked, "the curve", [&speed].into_iter());
            (fact.value, fact.unit) = (speed.value.map(|s| 10.0 - s / 10.0), "N".into());
            fact
        })
    }
}

fn design() -> Design {
    let rule = |name: &str, says| Rule { about: about(name, "m"), says, from: name.into() };
    Design {
        facts: vec![Fact::stated(about("weight", "m"), 3.0, "N", "stated")],
        rules: vec![
            rule("under-the-curve", Says::Ordered(vec![Term::Size(about("torque", "m")), Term::Read(about("limit", "m"))])),
            rule("light", Says::Ordered(vec![Term::Read(about("weight", "m")), Term::Number(5.0, "N".into())])),
            Rule { about: about("ok", ""), says: Says::Within("m".into()), from: "ok".into() },
        ],
    }
}

fn over_motion(asked: &About, motion: &[(f64, f64)]) -> (Fact, usize, usize) {
    let (design, gave) = (design(), Cell::new(0));
    let at = |moment: usize| (moment < motion.len()).then(|| Box::new(Moment(motion, moment, &gave)) as Box<dyn Tool + '_>);
    let (fact, moment) = over(&design, asked, "t", &[&Curve], 0, &at);
    (fact, moment, gave.get())
}

#[test]
fn a_requirement_is_answered_at_every_moment_and_its_answer_is_the_worst() {
    let motion = [(8.0, 0.0), (-6.0, 20.0), (5.0, 40.0)];
    let (fact, moment, _) = over_motion(&about("under-the-curve", "m"), &motion);
    assert_eq!((fact.held, fact.strength, moment), (Some(Verdict::Yes), Some(Strength::Estimated), 2));
    assert_eq!((fact.margin, &fact.covers), (Some(1.0), &vec![("t".to_string(), Covers::These(3))]));
    assert_eq!(fact.terms, [("torque on m".to_string(), 5.0), ("limit on m".to_string(), 6.0)]);
    let (fact, moment, _) = over_motion(&about("under-the-curve", "m"), &[(8.0, 0.0), (-6.0, 20.0), (5.0, 60.0)]);
    assert_eq!((fact.held, moment, fact.margin), (Some(Verdict::No), 2, Some(-1.0)));
    assert_eq!(fact.covers, [("t".to_string(), Covers::These(3))]);
    let (all, _, _) = over_motion(&about("ok", ""), &[(8.0, 0.0), (-6.0, 20.0), (5.0, 60.0)]);
    assert_eq!((all.held, &all.covers), (Some(Verdict::No), &vec![("t".to_string(), Covers::These(3))]));
    assert_eq!(over_motion(&about("ok", ""), &motion).0.held, Some(Verdict::Yes));
    assert_eq!(over_motion(&about("under-the-curve", "m"), &motion[..1]).0.covers, [("t".to_string(), Covers::One)]);
}

#[test]
fn what_reads_no_moment_is_answered_once_and_says_nothing_of_time() {
    let motion = [(8.0, 0.0), (-6.0, 20.0), (5.0, 40.0)];
    let (light, moment, gave) = over_motion(&about("light", "m"), &motion);
    assert_eq!((light.held, light.strength, light.covers.len(), moment, gave), (Some(Verdict::Yes), None, 0, 0, 0));
    let (none, _, _) = over_motion(&about("under-the-curve", "m"), &[]);
    assert_eq!(none.held, Some(Verdict::NotAvailable(Unavailable::NoSource)));
}

#[test]
fn a_comparison_says_how_much_room_it_had() {
    let design = design();
    let light = Claims::new(&design, &[]).answer(&about("light", "m"));
    assert_eq!((light.held, light.margin), (Some(Verdict::Yes), Some(2.0)));
    let banded = Design { facts: vec![Fact { band: Some((2.5, 3.5)), ..design.facts[0].clone() }], ..design };
    assert_eq!(Claims::new(&banded, &[]).answer(&about("light", "m")).margin, Some(1.5));
}

/// One moment of a sweep whose facts say when they are, as the motion's tools do (`at t = 0.615384...`).
struct Timed(&'static [(f64, f64)], usize);

impl Tool for Timed {
    fn ask(&self, asked: &About, _: &mut Claims) -> Option<Fact> {
        let (t, torque) = self.0[self.1];
        (*asked == about("torque", "m")).then(|| Fact {
            covers: vec![("t".into(), Covers::One)],
            strength: Some(Strength::Estimated),
            notes: vec![format!("at t = {t}")],
            ..Fact::stated(asked.clone(), torque, "N*mm", "the motion")
        })
    }
}

/// Its tightest moment's room was printed bare beside "the 40 values of t" and read as a time: the note
/// names the moment as t = and the room in its unit.
#[test]
fn the_tightest_moment_is_named_by_its_t_and_its_room_by_its_unit() {
    const MOTION: &[(f64, f64)] = &[(0.0, 10.0), (0.6153846153846154, 22.461), (1.0, -12.0)];
    let rule = Rule { about: about("ok", "m"), says: Says::Ordered(vec![Term::Size(about("torque", "m")), Term::Number(200.0, "N*mm".into())]), from: "ok".into() };
    let design = Design { facts: vec![], rules: vec![rule] };
    let at = |moment: usize| (moment < MOTION.len()).then(|| Box::new(Timed(MOTION, moment)) as Box<dyn Tool>);
    let (fact, moment) = over(&design, &about("ok", "m"), "t", &[], 0, &at);
    assert_eq!((fact.held, moment), (Some(Verdict::Yes), 1));
    let note = fact.notes.iter().find(|n| n.starts_with("shown at ")).expect("a note on where it is shown");
    assert!(note.starts_with("shown at t = 0.615, the tightest of the 3 values of t read: "), "{note}");
    assert!(note.contains(" is 177.539 N*mm; "), "{note}");

    // Sub-millisecond times are compared before rounding and keep their full precision instead of rounding to 0 or 0.001.
    const TINY: &[(f64, f64)] = &[(0.0006, 120.0), (0.0008, 10.0), (1e-13, 150.0)];
    let at_tiny = |moment: usize| (moment < TINY.len()).then(|| Box::new(Timed(TINY, moment)) as Box<dyn Tool>);
    let (fact, _) = over(&design, &about("ok", "m"), "t", &[], 0, &at_tiny);
    let note = fact.notes.iter().find(|n| n.starts_with("shown at ")).expect("a note on where it is shown");
    assert!(note.starts_with("shown at t = 0.0000000000001, the tightest of the 3 values of t read: "), "{note}");

    const SUB_MS: &[(f64, f64)] = &[(0.0006, 120.0), (0.0008, 10.0)];
    let at_sub = |moment: usize| (moment < SUB_MS.len()).then(|| Box::new(Timed(SUB_MS, moment)) as Box<dyn Tool>);
    let (fact, _) = over(&design, &about("ok", "m"), "t", &[], 0, &at_sub);
    let note = fact.notes.iter().find(|n| n.starts_with("shown at ")).expect("a note on where it is shown");
    assert!(note.starts_with("shown at t = 0.0006, the tightest of the 2 values of t read: "), "{note}");
}
