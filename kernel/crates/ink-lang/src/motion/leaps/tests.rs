use super::*;

/// What the search finds of `drive` over t 0 to 1 s, stopped where `stopped` says.
fn drive(d: &str, stopped: impl Fn() -> bool) -> Option<Leap> {
    let mut v = crate::motion::tests::view(&format!("(import \"std\")\n(t-span 0 1s)\n(def p (ranged 0.4 0.6))\n(def drive {d})\n"), (0.0, 1.0));
    v.scope_question().unwrap();
    let f = crate::motion::tests::field(&v, "drive");
    of_drive(&mut v, f, false, (0.0, 1.0), stopped)
}

/// Audit P1-4: jumps the search used to pass. A floor stepping 2.4 whole numbers within each of its finest pieces
/// (it tried only one); a pulse out to 90 degrees and back within one, both its ends at 0; and a jump at 0.9 s
/// after a hundred moments where the drive's sides meet, or after the deadline. Each is a jump shown,
/// or a piece not shown to be none; a ramp, a dwell and a wave that switch on t without jumping stay passed.
#[test]
fn a_drive_that_jumps_between_the_moments_searched_is_not_passed() {
    let never = || false;
    let Some(Leap::Shown(from, to, s)) = drive("(* 90 (floor (* 10000 (/ t 1s))))", never) else { panic!("a stepping floor jumps") };
    assert!((from, to) == (0.0, 180.0) && s.0 == 0.0 && s.1 <= 1.0 / MAX_STEPS as f64, "{from} {to} {s:?}");
    let pulse = drive("(select (- (* (- (/ t 1s) 0.3) (- (/ t 1s) 0.3)) 1e-10) 90 0)", never);
    let Some(Leap::Open(s, why)) = pulse else { panic!("{pulse:?}") };
    assert!(s.0 < 0.3 && 0.3 < s.1 && s.1 - s.0 <= 1.0 / MAX_STEPS as f64 && why.contains("come back"), "{s:?} {why}");
    let wave = "(sin (* 200 pi (/ t 1s)))";
    let meets = format!("(select (- 0 {wave}) (* 50 (sqrt (abs {wave}))) (* -50 (sqrt (abs {wave}))))");
    let step = "(select (- t 0.9s) 0 90)";
    assert!(matches!(drive(step, never), Some(Leap::Shown(0.0, 90.0, s)) if s.0 < 0.9 && 0.9 <= s.1));
    // Late, past two switches that flip together (each alone, the other loose, seems to meet), one inside
    // another's branch, and at a value of a param ranged.
    for d in [
        format!("(+ {meets} {step})"),
        format!("(+ {meets} {step} (ranged -1 1))"),
        "(+ (select (- t 0.5s) -10 0) (select (- t 0.5s) 0 10))".into(),
        "(+ (select (- t 0.5s) -10 0) (select (- 0.5s t) 10 0))".into(),
        "(select (- t 0.5s) -10 (select (- 0.4s t) 10 -20))".into(),
        "(select (- t 0.5s) 0 (ranged -1 1))".into(),
        "(select (- (/ t 1s) p) 0 90)".into(),
    ] {
        let found = drive(&d, never);
        assert!(matches!(found, Some(Leap::Shown(..))), "{d}: {found:?}");
    }
    // At a moment its condition gives only to rounding, on the edge of the pieces searched; and so after many switches.
    let rounded = "(select (- (sqrt (/ t 1s)) (sqrt 0.5)) 0 90)";
    for d in [rounded.to_string(), format!("(+ {meets} {rounded})"), format!("(+ {rounded} (ranged -1 1))")] {
        let found = drive(&d, never);
        assert!(matches!(found, Some(Leap::Open(..))), "{d}: {found:?}");
    }
    // Each (ranged) is a setting of its own: the two sides meet only where the two are the same.
    assert!(drive("(select (- (/ t 1s) (ranged 0.4 0.6)) 0 (* 90 (- (/ t 1s) (ranged 0.4 0.6))))", never).is_some());
    // One side has no bound, at a moment the other is taken.
    assert!(drive("(select (- (/ t 1s) 0.9) 0 (/ 9 (- (/ t 1s) p)))", never).is_some());
    let stopped = drive(step, || true);
    assert!(matches!(&stopped, Some(Leap::Open((0.0, 1.0), why)) if why.contains("deadline")), "{stopped:?}");
    for still in [
        "(* 90 (clamp (/ t 1s) 0 1))",
        "(select (- t 0.5s) 0 (* 40 (/ (- t 0.5s) 1s)))",
        "(* 100 (abs (- (* 2 (- (* 300 (/ t 1s)) (floor (* 300 (/ t 1s))))) 1)))",
        "(+ (* 10 (sqrt (abs (sin (* 100 pi (/ t 1s)))))) (select (- t 0.9s) 0 (* 90 (/ (- t 0.9s) 1s))))",
        "(select (- (/ t 1s) p) 0 (* 90 (- (/ t 1s) p)))",
        "(mod (* 90 (/ t 1s)) 180)",
        "(let ((s (- (/ t 1s) p))) (select s 0 (select (- s 0.3) (* 10 s) 3)))",
        "(let ((s (- (/ t 1s) p))) (select s 0 (select (- s 0.2) (* 12.5 s s) (select (- s 0.5) (+ 0.5 (* 5 (- s 0.2))) 2))))",
        "(select (- (/ t 1s) (select (- p 0.47) 0.3 0.7)) 0 (* 90 (- (/ t 1s) (select (- p 0.47) 0.3 0.7))))",
        "(+ (select (- t 0.5s) 0 45) (select (- t 0.5s) 45 0))",
    ] {
        assert_eq!(drive(still, never), None, "{still}");
    }
}

#[test]
fn a_whole_turn_wrap_moves_neither_component_but_a_slide_still_jumps() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/motion/turn-wraps.ink")).unwrap();
    let span = (0.0, 1.5);
    let mut v = crate::motion::tests::view(&src, span);
    for name in ["chosen", "wrapped", "flipped"] {
        let drive = v.doc.assemblies.iter().flat_map(|a| &a.instances).find(|i| i.name == name).unwrap().joint.as_ref().unwrap().drive;
        let turn = of_drive(&mut v, drive, true, span, || false);
        if name == "flipped" {
            assert!(matches!(turn, Some(Leap::Shown(..))), "{turn:?}");
        } else {
            assert_eq!(turn, None, "{name}");
        }
        assert!(matches!(of_drive(&mut v, drive, false, span, || false), Some(Leap::Shown(..))));
    }
}

/// A joint whose drive may flip out to 90 degrees and back between the moments searched leaves a claim over its
/// span unsettled, saying where and why.
#[test]
fn a_joint_not_shown_not_to_jump_says_where_and_why() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(body arm (shape (box 4 2 2)))\n\
               (assembly root (instance a arm (at) (turn z (select (- (* (- (/ t 1s) 0.3) (- (/ t 1s) 0.3)) 1e-10) 90 0))))\n";
    let mut v = crate::motion::tests::view(src, (0.0, 1.0));
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let drive = v.doc.assemblies.iter().flat_map(|a| &a.instances).find_map(|i| i.joint.as_ref()).unwrap().drive;
    let (c, s) = found(&mut v, &[drive], (0.0, 1.0), 1e-3, true, || false).expect("not passed");
    let Evidence::NotCovered(why) = &c.evidence else { panic!("{c:?}") };
    assert_eq!(c.status, Status::Unknown);
    assert!(why.starts_with("joint 'root/a' is not shown not to jump between t = 0.2998 and 0.3: it switches there between values apart"), "{why}");
    let undecided = c.motion.unwrap().motion.undecided;
    assert!(s.is_none() && undecided.len() == 1 && undecided[0].0 < 0.3 && 0.3 < undecided[0].1, "{undecided:?}");
}

/// A drive written at random over t from 0 to 1 s and three settings, of what profiles are written with: steps, ramps
/// that join, S-curves, wraps, dwells, divisions, turns read back from their sides, each at a moment that is a number, a
/// setting or worked out from both, one inside another. Most of them jump somewhere, many at a sliver of a setting's range.
struct Random(u64);

const SETTINGS: [(&str, f64, f64); 3] = [("p0", 0.0, 1.0), ("p1", 0.2, 0.7), ("p2", -1.0, 1.0)];

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ self.0 >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ z >> 31
    }
    fn of(&mut self, n: usize) -> usize {
        (self.next() >> 33) as usize % n
    }
    fn along(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Round numbers mostly, as they are typed: they meet, and fall on the halvings of a span.
    fn within(&mut self, lo: f64, hi: f64) -> f64 {
        let x = self.along(lo, hi);
        let k = [8.0, 10.0, 20.0, 1000.0, 1e9][self.of(5)];
        ((x * k).round() / k).clamp(lo, hi)
    }
    fn setting(&mut self) -> String {
        SETTINGS[self.of(3)].0.into()
    }
    /// A moment between 0 and 1.
    fn moment(&mut self) -> String {
        match self.of(6) {
            0 | 1 => format!("{}", self.within(0.05, 0.95)),
            2 => self.setting(),
            3 => format!("(+ {} (* {} {}))", self.within(0.2, 0.8), self.within(-0.3, 0.3), self.setting()),
            4 => format!("(sqrt {})", self.within(0.05, 0.95)),
            _ => format!("(select (- {} {}) {} {})", self.setting(), self.within(0.0, 1.0), self.within(0.1, 0.5), self.within(0.5, 0.9)),
        }
    }
    /// What is below 0 on one side of a moment or more, or for some settings alone.
    fn condition(&mut self, depth: usize) -> String {
        let m = self.moment();
        match self.of(9) {
            0..=2 => format!("(- u {m})"),
            3 => format!("(- {m} u)"),
            4 => format!("(- {} {})", self.setting(), self.within(0.0, 1.0)),
            5 => format!("(- (sin (* {} u)) {})", 2 + self.of(12), self.within(-0.9, 0.9)),
            6 => format!("(- (* (- u {m}) (- u {m})) {})", [1e-10, 1e-6, 1e-3, 0.02][self.of(4)]),
            7 => format!("(max (- u {m}) {})", self.condition(depth.max(1) - 1)),
            _ => format!("(- (* {} (- u {m})) {})", self.setting(), self.within(-0.2, 0.2)),
        }
    }
    fn drive(&mut self, depth: usize) -> String {
        let k = self.within(-90.0, 90.0);
        if depth == 0 {
            return match self.of(5) {
                0 => format!("{k}"),
                1 => format!("(* {k} u)"),
                2 => format!("(* {k} {})", self.setting()),
                3 => format!("(* {k} (sin (* {} u)))", 1 + self.of(9)),
                _ => format!("(* {k} (- u {}))", self.moment()),
            };
        }
        let (a, m) = (self.drive(depth - 1), self.moment());
        match self.of(16) {
            0 => format!("(select {} {a} {})", self.condition(1), self.drive(depth - 1)),
            1 => format!("(+ {a} {})", self.drive(depth - 1)),
            2 => format!("(select (- u {m}) {k} (+ {k} (* {} (- u {m}))))", self.within(-90.0, 90.0)),
            3 => format!("(+ {a} (select (- u {m}) 0 (* {k} (square (- u {m})))))"),
            4 => {
                let w = format!("(clamp (/ (- u {m}) {}) 0 1)", self.within(0.05, 0.4));
                format!("(+ {a} (* {k} {w} {w} (- 3 (* 2 {w}))))")
            }
            5 => format!("(* {k} (floor (+ (* {} u) {})))", 1 + self.of(5), self.moment()),
            6 => format!("(mod (* {} u) {})", [360, 720, 100, 90][self.of(4)], [360, 180, 90][self.of(3)]),
            7 => format!("(+ {a} (* 360 (floor (+ (* {} u) {}))))", 1 + self.of(3), self.setting()),
            8 => format!("(/ {k} (- u {}))", [m, "1.5".into(), "-0.5".into()][self.of(3)]),
            9 => format!("(* 57.29577951308232 (atan2 (- (sin (* {} u)) {}) (- (cos (* 6 u)) {})))", 1 + self.of(9), self.within(-0.5, 0.5), self.within(-1.5, 1.5)),
            10 => format!("(* {k} (sqrt (abs (- u {m}))))"),
            11 => format!("(min {a} {})", self.drive(depth - 1)),
            12 => format!("(+ (select (- u {m}) 0 {k}) (select (- u {m}) {k} {}))", [0.0, 0.0, 1.0][self.of(3)]),
            13 => format!("(select (- u {m}) {a} (+ {a} {}))", [0.0, 1e-3, 0.5][self.of(3)]),
            // A step under any tolerance, scaled up.
            14 => format!("(+ {a} (* {k} 1e6 (select (- u {m}) 0 1e-6)))"),
            _ => format!("(* {} {a})", self.setting()),
        }
    }
}

fn over_settings(drive: &str) -> String {
    let settings: String = SETTINGS.iter().map(|(p, lo, hi)| format!("(def {p} (ranged {lo} {hi}))\n")).collect();
    format!("(import \"std\")\n(t-span 0 1s)\n{settings}(def u (/ t 1s))\n(def drive {drive})\n")
}

/// The largest step of `numbers` between two moments next to each other, by a dense look: at values of the settings
/// spread over their ranges and at each side of every number the drive is written with, each pair of moments far apart
/// followed down to neighbouring floats.
fn step_seen(numbers: &[Tape], params: &[f64], at: [usize; 3], text: &str, r: &mut Random, looks: usize) -> (f64, f64, Vec<f64>) {
    let written: Vec<f64> = text.split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | 'e'))).filter_map(|w| w.parse().ok()).collect();
    let mut worst = (0.0, 0.0, Vec::new());
    let mut moments: Vec<f64> = (0..=512).map(|k| k as f64 / 512.0).chain(written.iter().copied().filter(|x| (0.0..=1.0).contains(x))).collect();
    let fixed = moments.len();
    for look in 0..looks {
        let set: Vec<f64> = SETTINGS
            .iter()
            .map(|&(_, lo, hi)| match (look, r.of(3)) {
                (0, _) => lo,
                (1, _) => hi,
                (2, _) => 0.5 * (lo + hi),
                (_, 0) if !written.is_empty() => (written[r.of(written.len())] + [-1e-3, 0.0, 1e-3][r.of(3)]).clamp(lo, hi),
                _ => r.along(lo, hi),
            })
            .collect();
        let mut params = params.to_vec();
        at.iter().zip(&set).for_each(|(&k, &x)| params[k] = x);
        moments.truncate(fixed);
        moments.extend(set.iter().copied().filter(|x| (0.0..=1.0).contains(x)));
        let mut along = moments.clone();
        along.sort_by(f64::total_cmp);
        along.dedup();
        for tape in numbers {
            let read = |t: f64| ink_core::eval::eval_point(tape, &Ctx::new(t, params.clone()), [0.0; 3]);
            let values: Vec<f64> = along.iter().map(|&t| read(t)).collect();
            for (t, x) in along.windows(2).zip(values.windows(2)) {
                let (mut a, mut b, mut fa, mut fb) = (t[0], t[1], x[0], x[1]);
                while (fb - fa).abs() > 1e-5 {
                    let m = 0.5 * (a + b);
                    if !(a < m && m < b) {
                        if (fb - fa).abs() > worst.0 {
                            worst = ((fb - fa).abs(), a, set.clone());
                        }
                        break;
                    }
                    let fm = read(m);
                    if (fm - fa).abs() > (fb - fm).abs() { (b, fb) = (m, fm) } else { (a, fa) = (m, fm) }
                }
            }
        }
    }
    worst
}

/// No drive written at random that jumps, at any moment and any value of its settings, is passed. INK_LEAPS asks for more
/// than the few hundred of every day's run, and INK_LEAPS_FROM for others.
#[test]
fn no_random_drive_that_jumps_is_passed() {
    let asked = |name: &str, or: u64| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(or);
    let (count, from) = (asked("INK_LEAPS", 300), asked("INK_LEAPS_FROM", 0));
    use rayon::prelude::*;
    let told: Vec<(bool, bool, Option<String>)> = (from..from + count)
        .into_par_iter()
        .map(|seed| {
            let mut r = Random(seed);
            let depth = 1 + r.of(3);
            let (text, turn) = (r.drive(depth), r.of(2) == 0);
            let mut v = crate::motion::tests::view(&over_settings(&text), (0.0, 1.0));
            v.scope_question().unwrap();
            let f = crate::motion::tests::field(&v, "drive");
            let found = of_drive(&mut v, f, turn, (0.0, 1.0), || false);
            let numbers = if turn { crate::turn_sin_cos(&mut v.doc.g, f).to_vec() } else { vec![f] };
            let numbers: Vec<Tape> = numbers.into_iter().map(|n| Tape::new(&v.doc.g, n)).collect();
            let at = SETTINGS.map(|(p, ..)| v.doc.params.iter().position(|q| q.name == p).unwrap_or(0));
            let (step, t, set) = step_seen(&numbers, &v.ctx.params, at, &text, &mut r, 24);
            let missed =
                (found.is_none() && step > 0.0).then(|| format!("seed {seed}, a {}: steps by {step} at t = {t}, settings {set:?}: {text}", if turn { "turn" } else { "slide" }));
            (found.is_none(), step > 0.0, missed)
        })
        .collect();
    let missed: Vec<&String> = told.iter().filter_map(|t| t.2.as_ref()).collect();
    let (passed, jumps, still) = (told.iter().filter(|t| t.0).count(), told.iter().filter(|t| t.1).count(), told.iter().filter(|t| !t.1).count());
    println!("{count} drives: {jumps} jump, {still} do not, of which {passed} are passed");
    assert!(missed.is_empty(), "{} passed that jump:\n{}", missed.len(), missed.iter().take(20).map(|m| m.as_str()).collect::<Vec<_>>().join("\n"));
    // Half of them jump and half of the rest are shown not to, or the look is at nothing.
    assert!(jumps * 4 > told.len() && passed * 2 > still, "{passed} passed of {still} that do not jump, {jumps} that do");
}

/// Two parts, one or both moved by a drive written at random, each wherever a design may put it: a joint's turn or
/// slide, the frame it stands in, the shape it is made of, its size, which of two shapes it is, or whether it is there.
fn mechanism(r: &mut Random) -> String {
    let mut part = |name: &str, x: f64| {
        let depth = 1 + r.of(2);
        let d = r.drive(depth);
        let bar = "(move (box 20 2 2) 12 0 0)";
        let there = format!("(at (move {x} 0 0))");
        let (shape, placed) = match r.of(15) {
            // Its field goes on: it is there while a number is under 0, handed to another, turned over, or thinned.
            9 => (format!("(max {bar} (* 0.1 {d}))"), there),
            10 => (format!("(min (max {bar} (- u {0})) (max (move {bar} 0 30 0) (- {0} u)))", r.moment()), there),
            11 => (format!("(select (* (- u {}) (+ x {})) {bar} (move {bar} 0 30 0))", r.moment(), [1000, 3][r.of(2)]), there),
            12 => (format!("(move (box 20 2 {}) 12 {d} 0)", [0.05, 0.004][r.of(2)]), there),
            // Which of two by a moment and a place both, and one grown from nothing by its field.
            13 => (format!("(select ({} (- u {}) (- (abs {}) {})) {bar} (move {bar} 0 30 0))", ["max", "min"][r.of(2)], r.moment(), ["x", "z"][r.of(2)], [1, 30][r.of(2)]), there),
            14 => (format!("(- (sqrt (+ (square (- x (clamp x 2 22))) (square (- y (clamp y -1 1))) (square (- z (clamp z -1 1))))) (- (* 3 u) {}))", r.moment()), there),
            0 | 1 => (bar.into(), format!("(at (move {x} 0 0)) (turn z {d})")),
            2 => (bar.into(), format!("(at (move {x} 0 0)) (slide y {d})")),
            3 => (bar.into(), format!("(at (move {x} {d} 0))")),
            4 => (bar.into(), format!("(at (move {x} 0 0) (rot-z {d}))")),
            5 => (format!("(move {bar} 0 {d} 0)"), format!("(at (move {x} 0 0))")),
            6 => (format!("(box (+ 4 (abs {d})) 2 2)"), format!("(at (move {x} 0 0))")),
            7 => (format!("(select {} {bar} (move {bar} 0 30 0))", r.condition(1)), format!("(at (move {x} 0 0))")),
            _ => (bar.into(), format!("(at (move {x} 0 0))")),
        };
        (format!("(body {name}-body (shape {shape}))\n"), format!("(instance {name} {name}-body {placed})"))
    };
    let ((a, at_a), (b, at_b)) = (part("a", 0.0), part("b", 45.0));
    format!("{a}{b}(assembly root {at_a} {at_b})\n(require clear (disjoint (shape-of root/a) (shape-of root/b)))\n")
}

/// How many of `at` go in or out of `shape` at once between two neighbouring floats of time, the most at any: a part that
/// moves passes them one by one.
fn gone_at_once(shape: &Tape, params: &[f64], at: [usize; 3], points: &[[f64; 3]], text: &str, r: &mut Random, looks: usize) -> (usize, f64) {
    let mut worst = (0, 0.0);
    for _ in 0..looks {
        let mut params = params.to_vec();
        SETTINGS.iter().zip(at).for_each(|(&(_, lo, hi), k)| params[k] = r.within(lo, hi));
        let inside = |t: f64| -> Vec<bool> { points.iter().map(|&p| ink_core::eval::eval_point(shape, &Ctx::new(t, params.clone()), p) <= 0.0).collect() };
        let apart = |a: &[bool], b: &[bool]| a.iter().zip(b).filter(|(a, b)| a != b).count();
        let written = text.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter_map(|w| w.parse().ok()).filter(|x| (0.0..=1.0).contains(x));
        let mut along: Vec<f64> = (0..=48).map(|k| k as f64 / 48.0).chain(written).collect();
        along.sort_by(f64::total_cmp);
        let seen: Vec<Vec<bool>> = along.iter().map(|&t| inside(t)).collect();
        for k in 1..along.len() {
            let (mut a, mut b, mut ia, mut ib) = (along[k - 1], along[k], seen[k - 1].clone(), seen[k].clone());
            while apart(&ia, &ib) > worst.0.max(2) {
                let m = 0.5 * (a + b);
                if !(a < m && m < b) {
                    worst = (apart(&ia, &ib), a);
                    break;
                }
                let im = inside(m);
                if apart(&im, &ia) > apart(&ib, &im) { (b, ib) = (m, im) } else { (a, ia) = (m, im) }
            }
        }
    }
    worst
}

/// What cannot be read is told so, not fallen over by: std's path drawings are looked at before they are called.
#[test]
fn a_path_drawing_given_too_little_is_an_error() {
    static CORE: crate::Registry = crate::Registry::new(&[]);
    for call in ["(path-sweep)", "(path-sweep (circle-2d 2))", "(path-repeat)", "(path-repeat (circle-2d 2) 3 4)"] {
        let src = format!("(import \"std\")\n(body a (shape {call}))\n(assembly root (instance a a (at)))\n");
        assert!(crate::Doc::load_str_in(&CORE, &src, "t", std::path::Path::new("."), &[]).is_err(), "{call}");
    }
}

/// No clear is said of two parts, by a `require` or by `interfere`, where one of them jumps or the two meet, at any moment
/// and any value of the settings looked at: the parts' own fields are read, not what the proof was made from.
#[test]
fn no_random_mechanism_that_jumps_or_clashes_is_called_clear() {
    use crate::interfere;
    let asked = |name: &str, or: u64| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(or);
    let (count, from) = (asked("INK_LEAPS", 300) / 5, asked("INK_LEAPS_FROM", 0));
    use rayon::prelude::*;
    let told: Vec<(bool, bool, bool, Option<String>)> = (from..from + count)
        .into_par_iter()
        .map(|seed| {
            let mut r = Random(seed ^ 0x5eed_0000);
            let parts = mechanism(&mut r);
            let settings: String = SETTINGS.iter().map(|(p, lo, hi)| format!("(def {p} (ranged {lo} {hi}))\n")).collect();
            let src = format!("(import \"std\")\n(t-span 0 1s)\n{settings}(def u (/ t 1s))\n{parts}");
            let mut v = crate::motion::tests::view(&src, (0.0, 1.0));
            v.set_motion(Some((0.0, 1.0))).unwrap();
            // Little enough that some pairs are left, and finished after the rest.
            v.search_boxes = 1 << 10;
            let required = claims::run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts[0].check.status == Status::Holds;
            let (items, target) = (v.doc.items("root").unwrap(), v.doc.target("root"));
            let plan = interfere::plan(&mut v, items.clone(), target.as_ref(), None, None).unwrap();
            // As the command counts it: the one pair is apart by its boxes, or was asked and holds.
            let boxed = plan.apart;
            let pairs = plan.run(&mut v, None, &|_| None).unwrap();
            let apart = boxed + pairs.iter().filter(|p| p.status() == Status::Holds).count() == 1;
            let fields: Vec<u32> = items.iter().map(|it| v.doc.placed_field(it)).collect();
            let probes = [[3.0, 1.5, 0.2], [20.0, -4.0, 0.5], [47.0, 2.0, 0.0]];
            let xyz = [Var::X, Var::Y, Var::Z];
            let numbers: Vec<Tape> = fields
                .iter()
                .flat_map(|&f| probes.map(|p| (f, p)))
                .map(|(f, p)| {
                    let at: Vec<_> = xyz.iter().zip(p).map(|(&x, c)| (x, v.doc.g.constant(c))).collect();
                    let n = v.doc.g.subst(f, &at);
                    Tape::new(&v.doc.g, n)
                })
                .collect();
            let at = SETTINGS.map(|(p, ..)| v.doc.params.iter().position(|q| q.name == p).unwrap_or(0));
            // A part there while a number is under 0 steps in its field alone where that number does, being gone.
            let looks = if parts.contains("(* 0.1 (") { 0 } else { 8 };
            let (step, t, set) = step_seen(&numbers, &v.ctx.params, at, &parts, &mut r, looks);
            let points: Vec<[f64; 3]> = (0..160).map(|_| [r.along(-24.0, 70.0), r.along(-4.0, 34.0), r.along(-0.9, 0.9)]).collect();
            let gone = fields.iter().map(|&f| gone_at_once(&Tape::new(&v.doc.g, f), &v.ctx.params, at, &points, &parts, &mut r, 3)).max_by_key(|g| g.0).expect("two parts");
            let both = v.doc.g.max(fields[0], fields[1]);
            let both = Tape::new(&v.doc.g, both);
            let mut met = None;
            for _ in 0..4000 {
                let (t, p) = (r.along(0.0, 1.0), [r.along(-25.0, 70.0), r.along(-25.0, 25.0), r.along(-1.0, 1.0)]);
                let mut params = v.ctx.params.clone();
                SETTINGS.iter().zip(at).for_each(|(&(_, lo, hi), k)| params[k] = r.along(lo, hi));
                if ink_core::eval::eval_point(&both, &Ctx::new(t, params.clone()), p) < -0.1 {
                    met = Some((t, p));
                    break;
                }
            }
            let wrong = ((required || apart) && (step > 0.0 || gone.0 > 2 || met.is_some())).then(|| {
                format!(
                    "seed {seed}: clear by require {required}, interfere {apart}; steps by {step} at t = {t}, settings {set:?}; {gone:?} gone at once; both at {met:?}\n{parts}"
                )
            });
            (required, apart, step > 0.0 || gone.0 > 2 || met.is_some(), wrong)
        })
        .collect();
    let wrong: Vec<&String> = told.iter().filter_map(|t| t.3.as_ref()).collect();
    let (required, apart, bad) = (told.iter().filter(|t| t.0).count(), told.iter().filter(|t| t.1).count(), told.iter().filter(|t| t.2).count());
    println!("{count} mechanisms: {bad} jump or clash; clear by require {required}, by interfere {apart}");
    assert!(wrong.is_empty(), "{} wrongly clear:\n{}", wrong.len(), wrong.iter().take(12).map(|m| m.as_str()).collect::<Vec<_>>().join("\n"));
    assert!(bad * 4 > told.len() && (required + apart) * 2 > told.len() - bad, "{bad} of {count} jump or clash, {required} and {apart} are clear");
}

/// Numbers that step where what is drawn from them goes on: links carried round a loop, whose station starts over there; a
/// belt a carriage holds, its teeth handed from each run to the wheel it meets; which of two ways a bar is written. Each
/// jumps where what it is drawn from does.
#[test]
fn a_shape_that_goes_on_through_a_step_is_passed_and_one_that_does_not_is_not() {
    let links = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/motion/loop-wrap.ink")).unwrap();
    let belt = |travel: &str| {
        format!(
            "(import \"std\")\n(t-span 0 2s)\n(def r (sync-pitch-r 2 20))\n(body slab (shape (box 16 16 7)))\n\
             (body wheel (shape (subtract (extrude-z (gt-pulley-teeth-2d 20 2 0) -3.5 3.5) (cylinder-z 2.5 10))))\n\
             (assembly (axis (a 0)) (instance motor wheel (at) (turn z (neg (* (/ 180 pi) a)))) (instance far wheel (at (move 180 0 0)))\n\
             (instance carriage slab (at (move 60 20 0)) (slide x (* a r)))\n\
             (drive belt (timing-belt gt2-2mm 6) (pulley motor 20) (pulley far 20) (clamp carriage (vec 0 (- r 20) 0)) (teeth 200) (attr density 1.31g/cm3)))\n\
             (assembly root (instance axis (axis {travel}) (at (rot-x 90) (move 5 0 0))))\n"
        )
    };
    let two = "(move (box 4 4 4) -20 0 0) (move (box 4 4 4) 20 0 0)";
    let (left, right) = ("(move (box 4 4 4) -20 0 0)", "(move (box 4 4 4) 20 0 0)");
    let one = |shape: &str| format!("(import \"std\")\n(t-span 0 2s)\n(def u (/ t 2s))\n(body a (shape {shape}))\n(assembly root (instance a a (at)))\n");
    let row = |pitch: &str, on: &str| {
        let ring = "(path-loop (vec (path-line (vec 0 -10 0) (vec 50 -10 0)) (path-arc (vec 50 0 0) (vec 0 0 1) 10 (vec 0 -1 0) pi) \
                    (path-line (vec 50 10 0) (vec 0 10 0)) (path-arc (vec 0 0 0) (vec 0 0 1) 10 (vec 0 1 0) pi)) (vec 0 0 1))";
        one(&format!("(max (path-repeat (rect-2d 2 16) {ring} {pitch} {on}) (- (abs z) 5))"))
    };
    // As std wraps a row itself.
    let features = |on: &str| {
        let open = "(path (vec (path-line (vec 0 0 0) (vec 60 0 0)) (path-arc (vec 60 10 0) (vec 0 0 1) 10 (vec 0 -1 0) pi)) (vec 0 0 1))";
        one(&format!("(let ((P {open}) (R (path-features (rect-2d 2 2) 4 {on}))) (max (path-pieces P (lambda (c i) (path-repeat-at R P i c)) 1.5) (- (abs z) 5)))"))
    };
    let bar = |after: &str| format!("(import \"std\")\n(t-span 0 2s)\n(body a (shape (select (- t 0.7s) (box 20 2 2) {after})))\n(assembly root (instance a a (at)))\n");
    // Read in a frame that turns three ways by settings, each at any angle, and once more as t runs.
    let framed = |shape: &str| {
        let frame = "(def p (ranged 0 360))\n(def q (ranged 0 360))\n(def s (ranged 0 360))\n(def e (at (rot-z p) (rot-y q) (rot-x s) (move 5 0 0) (rot-y (* 90 u))))\n";
        one(shape).replace("(body a", &format!("{frame}(body a"))
    };
    let sweep = |section: &str| one(&format!("(sweep {section} (vec (vec 0 0 -5) (vec 0 0 5)) (vec 1 0 0))"));
    let held = "(sqrt (+ (square (- x (clamp x -5 5))) (square (- y (clamp y -2 2))) (square (- z (clamp z -2 2)))))";
    let mut wrong = Vec::new();
    for (src, passed) in [
        (links.clone(), true),
        (links.replace("(* 10 (/ t 1s))", "(* 10 (floor (/ t 1s)))"), false),
        (belt("(* 3 (/ t 1s))"), true),
        (belt("(* 0.7 (floor (* 4 (/ t 1s))))"), false),
        (bar("(max (box 20 2 9) (box 30 2 2))"), true),
        (bar("(box 20 2 2.1)"), false),
        // There while a number is under 0, and one handed to the other so, each field going on through it.
        (one(&format!("(max {left} (- u 0.5))")), false),
        (one(&format!("(min (max {left} (- u 0.5)) (max {right} (- 0.5 u)))")), false),
        (one(&format!("(+ (max {left} -1) (* 2 u))")), false),
        (one(&format!("(max {left} (floor (+ u 0.3)))")), false),
        (one(&format!("(max {left} (- u 3))")), true),
        // A condition of x too: it flips all of it at once, or passes an edge along it.
        (one(&format!("(select (* (- u 0.5) (+ x 1000)) {two})")), false),
        (one("(max (box 100 4 4) (- 10 (abs x)) (select (* (- u 0.5) x) 1 -1))"), false),
        (one("(select (- x (* 40 u)) (box 60 4 4) (box 60 4 2))"), true),
        // Thinner than a claim's accuracy, and switched twice within a hair with a steep ramp between.
        (one("(move (box 4 4 0.09) (select (- u 0.5) -20 20) 0 0)"), false),
        (one("(move (box 4 4 4) 20 (select (- u 0.3) 0 (select (- u 0.3 1e-10) (clamp (* 1e12 (- u 0.3)) 0 20) (neg (clamp (* 1e12 (- u 0.3)) 0 20)))) 0)"), false),
        // Switched by a moment and a place at once: no edge passes along it.
        (one(&format!("(select (max (- u 0.5) (- (abs z) 5)) {two})")), false),
        (one(&format!("(select (min (- u 0.5) (- 5 (abs z))) {two})")), false),
        // A step of a millionth, scaled up.
        (one("(move (box 4 4 4) (* 2e7 (select (- u 0.5) 0 1e-6)) 0 0)"), false),
        // A length left at 0 by a coordinate less itself held between two numbers: all of it is there at once.
        (one(&format!("(- {held} (- u 0.5))")), false),
        (one(&format!("(- {held} (+ u 0.5))")), true),
        // One thing less another it is the same as over a region: all of that is there at once.
        (one(&format!("(max {right} (- (+ x (- u 0.5)) x))")), false),
        (one(&format!("(max {right} (+ (- (abs x) x) (- u 0.5)))")), false),
        (one(&format!("(max {right} (- (- (box 100 100 4) (box 100 100 6)) (+ u 0.5)))")), false),
        (one(&format!("(max {right} (- (- (box 100 100 4) (box 100 100 6)) (+ u 1.5)))")), true),
        // The same, by a round shape stretched between two numbers.
        (one("(warp (sphere (- (* 4 u) 2)) (- x (clamp x -5 5)) (- y (clamp y -5 5)) (- z (clamp z -5 5)))"), false),
        (one("(warp (max (circle-2d (- (* 4 u) 2)) (- (abs z) 3)) (- x (clamp x -5 5)) (- y (clamp y -5 5)) z)"), false),
        (one("(warp (sphere (+ (* 4 u) 2)) (- x (clamp x -5 5)) (- y (clamp y -5 5)) (- z (clamp z -5 5)))"), true),
        // At z = 0 a straight sweep reads its own section again. A step or a change of sides may appear only there.
        (sweep("(circle-2d (+ 3 u))"), true),
        (sweep("(circle-2d (+ 3 (floor (+ z (* 3 u)))))"), false),
        (sweep("(max (circle-2d 3) (+ z (* x (- u 0.5))))"), false),
        // A switch or floor used elsewhere too must still move the face here. A half-turn of a rectangle moves no face.
        (one("(max (warp (select (- (+ z u) 0.5) x (- x 2)) x y (- z (clamp z -2 2))) (box 8 8 (+ 8 (- u 0.5))))"), false),
        (one("(max (warp (- x (floor (+ z u 0.5))) x y (- z (clamp z -2 2))) (max (box 8 8 8) (- (floor (+ u 0.5)) 100)))"), false),
        (one("(max (warp (rotate-z (rect-2d 3 4) (* 360 (mod (+ z u) 0.5))) x y (- z (clamp z -2 2))) (- (abs z) 1))"), true),
        (one("(max (warp (max (circle-2d (+ 3 u)) (- (select (- (+ z u) 0.5) 0 1) 100)) x y (- z (clamp z -2 2))) (- (abs z) 1))"), true),
        // A small step in the section moves the face 50 mm in the body.
        (one("(max (warp (+ x (select (- (+ z u) 0.5) 0 5e-7)) (* 1e-8 x) y (- z (clamp z -2 2))) (box 200 20 20))"), false),
        (one("(max (warp (+ x (select (- u 0.5) 0 5e-13)) (* 1e-14 x) y z) (box 200 20 20))"), false),
        (one("(max (warp (* 2 (+ x (select (- u 0.5) 0 5e-7))) (* (+ 1e-8 (* 1e-9 u)) x) y z) (box 200 20 20))"), false),
        (one("(max (warp (+ x (* 5e-7 u)) (* 1e-8 x) y z) (box 200 20 20))"), true),
        (one("(max (warp (- (abs x) (select (- u 0.5) 1e-6 5e-7)) (* 1e-8 x) y z) (box 300 20 20))"), false),
        (one("(max (warp (- (abs x) (- 1e-6 (* u 5e-7))) (* 1e-8 x) y z) (box 300 20 20))"), true),
        (one("(extrude-z (warp (rotate-z (rect-2d 3 4) (* 360 (mod (+ z u) 0.5))) x y (- z (clamp z -2 2))) -1 1)"), true),
        (one("(move (sweep (rotate-z (rect-2d 3 4) (* 360 (mod u 0.5))) (vec (vec 0 0 -5) (vec 0 0 5)) (vec 1 0 0)) 10 0 0)"), true),
        // The same section along both segments. The half turn preserves the rectangle, a quarter turn does not.
        (one("(sweep (rotate-z (rect-2d 3 4) (* 360 (mod (+ z u) 0.5))) (vec (vec 0 0 -5) (vec 0 0 5) (vec 0 9 14)) (vec 1 0 0))"), true),
        (one("(sweep (rotate-z (rect-2d 3 4) (* 360 (mod (+ z u) 0.25))) (vec (vec 0 0 -5) (vec 0 0 5) (vec 0 9 14)) (vec 1 0 0))"), false),
        // The face jumps where both coordinates are level, even when one has too many levels to enumerate.
        (one("(max (box 8 8 8) (warp (- y (floor (+ x z u 0.5))) (floor x) y (- z (clamp z -2 2))))"), false),
        // Each of two faces that jump together hides the other at its old position.
        (one("(max (warp (- x (floor (+ z u 0.5))) x y (- z (clamp z -2 2))) (warp (- x (floor (+ z u 0.5))) x y (- z (clamp z -3 3))) (box 8 8 2))"), false),
        // When added to a distance even a step between two positive numbers matters.
        (one("(+ (box 8 8 8) (warp (select (- (+ z u) 0.5) 1 2) x y (- z (clamp z -2 2))))"), false),
        // A row carried round a loop, wrapped each pitch or not: one row only where the loop is a whole number of them.
        (row("(/ (+ 100 (* 20 pi)) 8)", "(* 40 u)"), true),
        (row("(/ (+ 100 (* 20 pi)) 8)", "(mod (* 40 u) (/ (+ 100 (* 20 pi)) 8))"), true),
        (row("(/ (+ 100 (* 20 pi)) 8)", "(mod (* 40 u) 10)"), false),
        (row("20", "(* 40 u)"), false),
        (features("(* 40 u)"), true),
        (features("(* 41 (floor (* 3.3 u)))"), false),
        // Turned, sized and moved, each through 0, and twisted one way and then the other.
        (one("(twist-z (box 8 4 10) (* 3 (- u 0.5)))"), true),
        (one("(rotate-z (box 20 4 4) (* 720 u))"), true),
        (one("(box (+ 4 (* 9 (sin (* 9 u)) (sin (* 9 u)))) 4 4)"), true),
        (one("(move (cylinder-z (+ 2 u) 4) (* 40 (- u 0.5)) 0 0)"), true),
        (framed("(max (box 20 20 20) (place x e) (- (abs (place z e)) 5))"), true),
        (framed("(max (box 20 20 20) (* (- u 0.5) (place x e)) (- (abs (place z e)) 5))"), false),
    ] {
        let mut v = crate::motion::tests::view(&src, (0.0, 2.0));
        v.scope_question().unwrap();
        v.set_motion(Some((0.0, 2.0))).unwrap();
        for it in v.doc.items("root").unwrap().iter().filter(|it| !["root/axis/far"].contains(&it.label.as_str())) {
            let f = v.doc.placed_field(it);
            let said = found(&mut v, &[f], (0.0, 2.0), 1e-3, true, || false);
            if said.is_none() != passed {
                wrong.push(format!("{}, passed {}: {src}{:?}", it.label, said.is_none(), said.map(|s| s.0.evidence)));
            }
        }
    }
    // A running belt against much else is asked of what moves together, piece by piece: a piece of it hands its teeth on, and
    // is not asked whether it jumps where the belt was shown not to. (Asked whole, one took 68 s for 1.6.)
    let mut v = crate::motion::tests::view(&belt("(* 3 (/ t 1s))"), (0.0, 2.0));
    v.set_motion(Some((0.0, 2.0))).unwrap();
    let items = v.doc.items("root").unwrap();
    let mut of = |name: &str| v.doc.placed_field(items.iter().find(|it| it.label == format!("root/axis/{name}")).unwrap());
    let (band, carriage, motor) = (of("belt"), of("carriage"), of("motor"));
    let far = |v: &mut ModelView, f: u32, by: f64| {
        let mut to = v.doc.identity();
        to.t[1] = v.doc.g.constant(by);
        v.doc.warped(f, &to)
    };
    let (rider, turner) = (far(&mut v, carriage, 90.0), far(&mut v, motor, -90.0));
    let others = v.doc.g.min(rider, turner);
    let c = claims::check(&mut v, Claim::Disjoint(band, others), None, ClaimOptions { accuracy: Some(1e-3), ..Default::default() }).unwrap();
    assert!(c.status == Status::Holds && c.note.is_some_and(|n| n.contains("a group of its parts at a time")), "{:?} {:?}", c.status, c.note);
    // Several parts asked as one, folded as `shape-of` an assembly folds them: a running belt two levels down goes on, and one
    // that steps there does not.
    for (travel, passed) in [("(* 3 (/ t 1s))", true), ("(* 0.7 (floor (* 4 (/ t 1s))))", false)] {
        let mut v = crate::motion::tests::view(&belt(travel), (0.0, 2.0));
        v.set_motion(Some((0.0, 2.0))).unwrap();
        let mut all: Vec<u32> = v.doc.items("root").unwrap().iter().map(|it| v.doc.placed_field(it)).collect();
        while all.len() > 1 {
            all = all.chunks(2).map(|two| two.iter().copied().reduce(|a, b| v.doc.g.min(a, b)).unwrap()).collect();
        }
        let said = found(&mut v, &all, (0.0, 2.0), 1e-3, true, || false);
        assert_eq!(said.is_none(), passed, "{travel}: {:?}", said.map(|s| s.0.evidence));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A number read only less whole turns goes on where it does over one turn and what turns does over the span: 47 turns in a
/// second here, each past the place a turn starts at. One that does not close, steps within a turn, reads something else
/// that moves, or goes round by jumps is not passed so.
#[test]
fn what_goes_round_is_asked_over_one_turn() {
    let (far, near) = ("(* 14100 (square (/ t 1s)))", "(select (- u 200) (* 0.5 u) (- 300 u))");
    let round = |w: &str, n: &str| {
        let src = format!("(import \"std\")\n(t-span 0 1s)\n(def w {w})\n(def u (- w (* 5 (* 60 (floor (/ w 300))))))\n(def v (mod (+ w 2.5) 300))\n(def n {n})\n");
        let mut v = crate::motion::tests::view(&src, (0.0, 1.0));
        v.scope_question().unwrap();
        let n = crate::motion::tests::field(&v, "n");
        goes_round(&mut v, n, (0.0, 1.0), || false)
    };
    let wrong: Vec<_> = [
        (far, near, true),
        (far, "(+ (abs (- u 150)) (abs (- v 150)))", true),
        // A loop within the loop, as a path less its own length is, that closes where the belt does; and one that does not.
        (far, "(abs (- (mod (* 0.5 u) 150) 75))", true),
        (far, "(abs (- (mod (* 0.5 u) 140) 70))", false),
        (far, "u", false),
        (far, "(abs (- u 150.0005))", false),
        (far, "(+ (abs (- u 150)) (select (- u 77) 0 0.001))", false),
        (far, "(+ (abs (- u 150)) (select (- (abs (- u 77)) 1e-7) 0.001 0))", false),
        (far, "(+ (abs (- u 150)) (* 10 (/ t 1s)))", false),
        (far, "(+ (abs (- u 150)) (abs (- (mod w 200) 100)))", false),
        ("(* 14100 (floor (* 3 (/ t 1s))))", near, false),
        ("(+ (* 14100 (/ t 1s)) (select (- t 0.5s) 0 1e-7))", near, false),
    ]
    .into_iter()
    .filter(|&(w, n, goes)| round(w, n) != goes)
    .collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn a_turn_between_moving_points_may_wrap_only_as_a_direction() {
    use crate::motion::tests::{field, view};
    let span = (0., 1.);
    let v = view(
        r#"(import "std")
        (t-span 0 1s)
        (def u (/ t 1s))
        (def a (* 1000000 u u))
        (def b (+ a (- u 0.5)))
        (def angle (atan2 (- b a) -1))
        (def turn (cos (deg->rad (rad->deg angle))))
        (def side (sin angle))
        (def half (cos (* 0.5 angle)))
        (def jumps (select (- u 0.5) 0 1))
        (def pole (sin (atan2 (/ 1 (- u 0.5)) 1)))
        (def collapsed (sin (atan2 (- b a) (- u 0.5))))"#,
        span,
    );
    let follows = |names: &[&str]| {
        let roots: Vec<_> = names.iter().map(|name| field(&v, name)).collect();
        direction::continuous(&v.doc.g, &roots, span, || false)
    };
    assert!(follows(&["turn", "side"]));
    assert!(!follows(&["turn", "angle"]));
    assert!(!follows(&["half"]));
    assert!(!follows(&["turn", "jumps"]));
    assert!(!follows(&["collapsed"]));
    assert!(!follows(&["pole"]));
}

#[test]
fn adjacent_points_share_the_motion_of_their_carrier_but_can_still_jump() {
    let span = (0., 1.);
    let test = |step: &str| {
        let src = format!(
            r#"(import "std")
            (t-span 0 1s)
            (def u (/ t 1s))
            (def a (* 1000000 u u))
            (def b (+ a (- u 0.5)))
            (def c (+ a -1))
            (body bar (shape (box 4 1 1)))
            (assembly root (instance link bar
              (at (rot-z (rad->deg (atan2 (- b a) (- c a)))) (move a {step} 0))))"#
        );
        let mut v = crate::motion::tests::view(&src, span);
        v.set_motion(Some(span)).unwrap();
        let it = v.doc.items("root").unwrap().remove(0);
        crate::motion::FieldMotion::of_item(&mut v, &it) == crate::motion::FieldMotion::UnboundedSpeed
    };
    assert!(!test("0"));
    assert!(test("(select (- u 0.5) 0 1)"));
}
