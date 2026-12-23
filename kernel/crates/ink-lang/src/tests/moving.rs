//! Routed cables between ports that move (std.ink, routed cables; services/route/moving.rs). What the load says it
//! proved is held here to the shapes and paths it gives, at moments it was not told of.
use super::*;
use ink_core::v3::{add, cross, norm, scale, sub, unit};

/// A board that slides in 40 mm, 20 out to the side and back and 10 up, while it turns 30 degrees about z and 20
/// about y and rolls 60, as `u` goes from 0 to 1.
const BOARD: &str = "(fn board (u) (at (rot-x (* 60 u)) (rot-y (* 20 u)) (rot-z (* 30 u)) (move (- 100 (* 40 u)) (* 20 (sin (* pi u))) (* 10 u))))\n\
    (fn socket (u) (cable-port (get (board u) \"origin\") (neg (get (board u) \"x\")) 4 (get (board u) \"y\")))\n\
    (def home (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))\n";
const HOME: &str = "(def home (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))\n";

/// A wall the slack must clear, over the run and to one side.
const WALL: &str = "(def wall (min (box-bounds 30 50 -40 40 36 60) (box-bounds 20 40 -60 -14 -20 40)))\n";

const KINDS: [(&str, &str, usize, f64, f64); 3] = [
    ("a wire", "(wire-bundle home (socket u) wall 0 .6 .3 8 (vec \"#C82D26\") (length 150))", 1, 0.6, 8.),
    ("a ribbon", "(ribbon-cable home (socket u) wall 12 .2 .5 10 \"#DFD6C7\" (length 150))", 1, 0.1, 10.),
    ("five wires", "(wire-bundle home (socket u) wall 1.25 .43 .2 10 (vec 1 2 3 4 5) (length 150))", 5, 0.43, 10.),
];

fn load(src: &str) -> Result<Doc, InkError> {
    Doc::load_str_in(&CORE, src, "moving.ink", Path::new("."), &[])
}

fn nodes(v: &Value, out: &mut Vec<NodeId>) {
    match v {
        Value::Field(n, _) => out.push(*n),
        Value::Vec(v) => v.iter().for_each(|x| nodes(x, out)),
        _ => panic!("not a number"),
    }
}

struct Piece {
    arc: bool,
    length: f64,
    n: Vec<f64>,
}

fn v3(n: &[f64]) -> V3 {
    [n[0], n[1], n[2]]
}

impl Piece {
    /// Its place and tangent s along it.
    fn at(&self, s: f64) -> (V3, V3) {
        let n = &self.n;
        if !self.arc {
            let (a, b) = (v3(n), v3(&n[3..]));
            let t = unit(sub(b, a));
            return (add(a, scale(t, s)), t);
        }
        let (c, u, r, f) = (v3(n), v3(&n[3..]), n[6], v3(&n[7..]));
        let (sin, cos) = (n[10] * s / self.length).sin_cos();
        let side = cross(u, f);
        (add(c, scale(add(scale(f, cos), scale(side, sin)), r)), sub(scale(side, cos), scale(f, sin)))
    }
}

/// Each conductor's pieces, as one tape: how many numbers each piece lists, and all of them.
struct Paths(Vec<Vec<usize>>, Tape);

impl Paths {
    fn of(d: &Doc) -> Paths {
        let Some(Value::Vec(cable)) = d.def("cable") else { panic!("no cable") };
        let Value::Vec(paths) = &cable[0] else { panic!("no paths") };
        let mut all = Vec::new();
        let counts = (paths.iter())
            .map(|p| {
                let Value::Vec(p) = p else { panic!("no path") };
                let Value::Vec(pieces) = &p[0] else { panic!("no pieces") };
                (pieces.iter())
                    .map(|p| {
                        let from = all.len();
                        nodes(p, &mut all);
                        all.len() - from
                    })
                    .collect()
            })
            .collect();
        Paths(counts, Tape::from_roots(&d.g, &all))
    }

    fn at(&self, ctx: &Ctx) -> Vec<Vec<Piece>> {
        let mut n = Vec::new();
        ink_core::eval::eval_points_many(&self.1, ctx, &[[0.; 3]], &mut n);
        let mut n = n.into_iter();
        (self.0.iter())
            .map(|p| {
                (p.iter())
                    .map(|&k| {
                        let mut n: Vec<f64> = n.by_ref().take(k).collect();
                        Piece { arc: n[0] == 1., length: n[1], n: n.split_off(2) }
                    })
                    .collect()
            })
            .collect()
    }
}

struct Drawn {
    paths: Paths,
    shape: Tape,
    wall: Tape,
}

impl Drawn {
    fn of(d: &Doc) -> Drawn {
        let field = |name: &str| match d.def(name) {
            Some(Value::Field(f, _)) => Tape::new(&d.g, *f),
            _ => panic!("no field {name}"),
        };
        Drawn { paths: Paths::of(d), shape: field("shape"), wall: field("wall") }
    }

    /// 201 points along each conductor, by share of its length.
    fn points(&self, ctx: &Ctx) -> Vec<V3> {
        let mut out = Vec::new();
        for path in self.paths.at(ctx) {
            let total: f64 = path.iter().map(|p| p.length).sum();
            let (mut place, mut start) = (0, 0.);
            for j in 0..=200 {
                let s = total * j as f64 / 200.;
                while s > start + path[place].length && place + 1 < path.len() {
                    start += path[place].length;
                    place += 1;
                }
                out.push(path[place].at(s - start).0);
            }
        }
        out
    }
}

/// Every conductor at one moment is the length, runs unbroken from pin to pin no tighter than its bend, and the
/// drawn shape is its tube, clear of the wall. Gives points along each, by share of its length.
fn check(d: &Drawn, ctx: &Ctx, bend: f64, radius: f64, gap: f64, length: f64, told: f64) -> Vec<V3> {
    let points = d.points(ctx);
    for (path, points) in d.paths.at(ctx).iter().zip(points.chunks(201)) {
        let total: f64 = path.iter().map(|p| p.length).sum();
        assert!((total - length).abs() <= told + 1e-9, "{total} mm at t = {}, told within {told}", ctx.t);
        for w in path.windows(2) {
            let ((p, t), (q, u)) = (w[0].at(w[0].length), w[1].at(0.));
            assert!(norm(sub(p, q)) < 1e-6 && norm(sub(t, u)) < 1e-6, "broken at t = {}: {p:?} {q:?} {t:?} {u:?}", ctx.t);
            assert!(!w[0].arc || w[0].n[6] >= bend * (1. - 1e-9), "bends at {} mm", w[0].n[6]);
        }
        let mut read = [Vec::new(), Vec::new()];
        ink_core::eval::eval_points(&d.shape, ctx, points, &mut read[0]);
        ink_core::eval::eval_points(&d.wall, ctx, points, &mut read[1]);
        for (j, p) in points.iter().enumerate() {
            if j > 0 && j < 200 {
                // Runs overlap 0.02 mm where they meet, and are no deeper there.
                let inside = read[0][j];
                assert!(inside < -0.0199 && inside > -radius - 1e-6, "its centreline is {inside} at {p:?}, t = {}", ctx.t);
            }
            assert!(read[1][j] >= gap, "it meets the wall at {p:?}, t = {}", ctx.t);
        }
        // A round wire's surface stands its radius off all the way round.
        if radius > 0.2 {
            let mut round = Vec::new();
            for w in points.windows(3).step_by(3) {
                let along = unit(sub(w[2], w[0]));
                let side = unit(cross(along, [0.36, 0.48, 0.8]));
                round.extend([side, cross(along, side), scale(side, -1.)].map(|s| add(w[1], scale(s, radius))));
            }
            ink_core::eval::eval_points(&d.shape, ctx, &round, &mut read[0]);
            let off = read[0].iter().fold(0f64, |m, v| m.max(v.abs()));
            assert!(off < 2e-3, "its surface is {off} mm off at t = {}", ctx.t);
        }
    }
    points
}

#[test]
fn a_bought_cable_follows_a_port_that_moves_and_turns_without_a_jump() {
    use rayon::prelude::*;
    KINDS.into_par_iter().for_each(|(what, cable, count, radius, bend)| {
        let src = format!("(import \"std\")\n(t-span 0 1s)\n(def u (/ t 1s))\n{BOARD}{WALL}(def cable {cable})\n(def shape (cable-shape cable))\n(body b (shape shape))");
        let d = load(&src).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        let claim = d.asserts.iter().find(|a| a.name.starts_with("cable:")).expect("its length is claimed");
        assert_eq!(claim.name, "cable:moving.ink:8/length");
        let Claim::Value(told, _, most) = claim.claim else { panic!("a value") };
        let told = d.g.as_const(told).unwrap();
        assert!(told <= most && most <= 0.02);
        let drawn = Drawn::of(&d);
        let mut last: Option<Vec<V3>> = None;
        let mut step = 0f64;
        for i in 0..=1000 {
            let ctx = Ctx::new(i as f64 / 1000., vec![]);
            let now = if i % 25 == 0 { check(&drawn, &ctx, bend, radius, 0.3f64.min(radius), 150., told) } else { drawn.points(&ctx) };
            assert_eq!(now.len(), 201 * count);
            if let Some(last) = &last {
                step = step.max(last.iter().zip(&now).map(|(p, q)| norm(sub(*p, *q))).fold(0., f64::max));
            }
            last = Some(now);
        }
        // The socket's own points move and turn up to 0.1 mm in one: a jump would show whole in any step, however small.
        assert!(step < 0.25, "{what} jumps {step} mm in a thousandth of the motion");
    });
}

#[test]
fn a_cable_too_short_for_its_motion_is_refused_naming_when_and_the_length_that_does() {
    let refused = |length: f64| {
        let src = format!(
            "(import \"std\")\n(t-span 0 1s)\n{HOME}(def cable (wire-bundle home (cable-port (vec (+ 80 (* 40 (/ t 1s))) 0 0) (vec -1 0 0) 4 (vec 0 1 0)) inf 1.25 .43 .2 10 (vec 1 2) (length {length})))"
        );
        load(&src).err()
    };
    let e = refused(100.).expect("100 mm does not reach 120");
    // It is taut where its 100 mm just span the ports, half way.
    let at: f64 = e.message.split("from t = ").nth(1).and_then(|s| s.split(':').next()).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("{e:?}"));
    assert!((0.45..=0.5).contains(&at), "{e:?}");
    let need: f64 = e.message.split("needs ").nth(1).and_then(|s| s.split(" mm").next()).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("{e:?}"));
    assert!((120.0..122.0).contains(&need) && e.message.ends_with("(at t = 1)"), "{e:?}");
    assert!(refused(need).is_none(), "the length it names follows");
}

/// A wall slides at the run from the side while the ports stay: a sweep has the cable give way to it.
#[test]
fn a_cable_flexes_clear_of_an_obstacle_that_moves_with_a_swept_param() {
    let dir = Scratch::new("cable-sweep");
    let path = dir.0.join("m.ink");
    let src = format!(
        "(import \"std\")\n(param push 0 (limits 0 1))\n(def u push)\n{BOARD}(def wall (box-bounds 40 60 -40 40 (- 60 (* 25 push)) 90))\n(def cable (wire-bundle home (socket 0) wall 0 .6 .3 8 (vec 1) (length 130)))\n(def shape (cable-shape cable))\n(body b (shape shape))\n(body w (shape wall))"
    );
    std::fs::write(&path, src).unwrap();
    let load = |sweep: Option<&Sweeping>| Doc::load_drawing_swept(&CORE, &path, &[], false, &[], sweep, None).map_err(|(e, _)| e).unwrap();
    let still = load(None);
    let k = still.param_index("push").unwrap();
    assert!(still.moves_cable(k) && still.live()[k] == (Live::Sweep, None));
    assert!(still.params_read(&[still.body("b").unwrap().shape]).is_empty(), "an open lays it out at the one value");
    let d = load(Some(&Sweeping { name: "push".into(), lo: 0., hi: 1., t: 0. }));
    let drawn = Drawn::of(&d);
    for i in 0..=20 {
        check(&drawn, &Ctx::new(0., vec![i as f64 / 20.]), 8., 0.6, 0.9, 130., 0.02);
    }
}

/// At any value of a swept param a followed cable lies by the one an open there lays out, while both rest the same
/// way: a bundle within half a millimetre, a lone path (laid out still with a straight after each arc) within two.
#[test]
fn a_swept_cable_lies_by_the_one_laid_out_at_each_value() {
    let dir = Scratch::new("cable-same");
    for (what, cable, count, ..) in KINDS {
        let path = dir.0.join("m.ink");
        let src = format!(
            "(import \"std\")\n(param u .3 (limits 0 1))\n{BOARD}(def wall (box-bounds 30 50 -40 40 75 90))\n(def cable {cable})\n(def shape (cable-shape cable))\n(body b (shape shape))"
        );
        std::fs::write(&path, src).unwrap();
        let load = |u: f64, sweep: Option<&Sweeping>| Doc::load_drawing_swept(&CORE, &path, &[], false, &[("u".into(), u.into())], sweep, None).map_err(|(e, _)| e).unwrap();
        let swept = Drawn::of(&load(0.3, Some(&Sweeping { name: "u".into(), lo: 0., hi: 1., t: 0. })));
        for u in [0., 0.15, 0.3, 0.6] {
            let ctx = Ctx::new(0., vec![u]);
            let still = Drawn::of(&load(u, None));
            let far = swept.points(&ctx).iter().zip(&still.points(&ctx)).map(|(p, q)| norm(sub(*p, *q))).fold(0., f64::max);
            assert!(far < if count > 1 { 0.5 } else { 2. }, "{what} at {u} is {far} mm from the one laid out there");
        }
    }
}

/// A ribbon rolled a quarter turn as it slides in bends edgewise, one edge toward the axis. Where its bows join, a
/// tenth of a millimetre inside each edge is ribbon and a tenth outside is not.
#[test]
fn a_followed_ribbon_keeps_its_edges_where_it_bends_edgewise() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(def u (/ t 1s))\n(def home (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))\n\
        (def far (at (rot-x (* 90 u)) (rot-z (* 50 u)) (move (- 80 (* 20 u)) (* 25 u) 0)))\n\
        (def cable (ribbon-cable home (cable-port (get far \"origin\") (neg (get far \"x\")) 4 (get far \"y\")) inf 12 .2 .5 10 \"#DFD6C7\" (length 110)))\n\
        (def bows (nth (nth (cable-paths cable) 0) 6))\n(def edges (map (lambda (b) (vec (nth b 0) (nth b 5) (nth b 2))) bows))\n(def shape (cable-shape cable))\n(body b (shape shape))";
    let d = load(src).unwrap_or_else(|e| panic!("{e:?}"));
    let mut all = Vec::new();
    nodes(d.def("edges").unwrap(), &mut all);
    let (edges, shape) = (
        Tape::from_roots(&d.g, &all),
        match d.def("shape") {
            Some(Value::Field(f, _)) => Tape::new(&d.g, *f),
            _ => panic!("no shape"),
        },
    );
    let mut edgewise = 0f64;
    for i in 0..=50 {
        let ctx = Ctx::new(i as f64 / 50., vec![]);
        let mut n = Vec::new();
        ink_core::eval::eval_points_many(&edges, &ctx, &[[0.; 3]], &mut n);
        for b in n.chunks(9) {
            let (at, row, k) = (v3(b), unit(v3(&b[3..])), v3(&b[6..]));
            edgewise = edgewise.max(10. * ink_core::v3::dot(row, k).abs());
            for side in [-1., 1.] {
                let field = |out: f64| eval_point(&shape, &ctx, add(at, scale(row, side * out)));
                assert!(field(5.9) < 0. && field(6.1) > 0., "the edge at {at:?} is lost at t = {}: {} {}", ctx.t, field(5.9), field(6.1));
            }
        }
    }
    assert!(edgewise > 0.5, "it bends edgewise at {edgewise} of its limit at most");
}

/// A wire from home to a port that slides out as `u` goes from 0 to 1, past `wall`.
fn slid(before: &str, wall: &str, u: &str, row: &str) -> String {
    format!(
        "(import \"std\")\n{before}\n{HOME}(def wall {wall})\n\
         (def cable (wire-bundle home (cable-port (vec (+ 60 (* 10 {u})) 0 0) (vec -1 0 0) 4 {row}) wall 0 .6 .3 8 (vec 1) (length 90)))\n\
         (def shape (cable-shape cable))\n(body b (shape shape))"
    )
}

/// `src` as a viewer loads it to sweep a param.
fn sweep(dir: &Scratch, src: &str, name: &str, lo: f64, hi: f64) -> Result<Doc, String> {
    let path = dir.0.join("m.ink");
    std::fs::write(&path, src).unwrap();
    Doc::load_drawing_swept(&CORE, &path, &[], false, &[], Some(&Sweeping { name: name.into(), lo, hi, t: 0. }), None).map_err(|(e, _)| e.message)
}

/// A ball beside the lead, where its tolerance may set it: over t, over another param swept, and over its own.
#[test]
fn a_moving_cable_clears_an_obstacle_at_every_value_of_its_tolerance() {
    let dir = Scratch::new("cable-tol");
    let ball = "(move (sphere 1) 2 aside 0)";
    for (tol, clear) in [("(tol -10 0)", false), ("(tol -1 1)", true)] {
        let own = format!("(param aside 10 {tol})\n");
        let over_t = load(&slid(&format!("{own}(t-span 0 1s)"), ball, "(/ t 1s)", "(vec 0 1 0)")).map_err(|e| e.message);
        let other = sweep(&dir, &slid(&format!("{own}(param u 0)"), ball, "u", "(vec 0 1 0)"), "u", 0., 1.);
        let itself = sweep(&dir, &slid(&own, ball, "(* .1 (- aside 10))", "(vec 0 1 0)"), "aside", 10., 14.);
        for (what, r) in [("t", over_t), ("another param", other), ("its own param", itself)] {
            match r {
                Ok(_) => assert!(clear, "over {what} it goes through the ball {tol} allows"),
                Err(e) => assert!(!clear && e.contains("a straight lead of it meets an obstacle"), "over {what}: {e}"),
            }
        }
    }
}

/// A lid its tolerance may drop 25 mm into the slack: the cable keeps under it wherever it is.
#[test]
fn a_moving_cables_slack_keeps_clear_of_all_a_tolerance_allows() {
    let src = format!(
        "(import \"std\")\n(param lid 60 (tol -25 0))\n(t-span 0 1s)\n(def u (* .2 (/ t 1s)))\n{BOARD}(def wall (box-bounds 40 60 -40 40 lid 90))\n\
         (def cable (wire-bundle home (socket u) wall 0 .6 .3 8 (vec 1) (length 130)))\n(def shape (cable-shape cable))\n(body b (shape shape))"
    );
    let d = load(&src).unwrap_or_else(|e| panic!("{e:?}"));
    let drawn = Drawn::of(&d);
    for (i, lid) in (0..=20).flat_map(|i| [(i, 35.), (i, 60.)]) {
        check(&drawn, &Ctx::new(i as f64 / 20., vec![lid]), 8., 0.6, 0.9, 130., 0.02);
    }
}

/// A tolerance that leaves out the value itself, as a fit's deviations do: the ball is drawn at the value, in the lead
/// where p is 0, and its band alone never comes there.
#[test]
fn a_swept_cable_clears_an_obstacle_at_the_value_itself_beside_its_tolerance() {
    let dir = Scratch::new("cable-one-sided");
    for tol in ["(tol .1 .2)", "(tol -.2 -.1)"] {
        let src = slid(&format!("(param p 1 {tol})"), "(move (sphere 1) 2 (* 30 p) 0)", "p", "(vec 0 1 0)");
        let (lo, hi) = if tol.contains('-') { (-1., 0.) } else { (0., 1.) };
        let e = sweep(&dir, &src, "p", lo, hi).err().unwrap_or_else(|| panic!("{tol}: it goes through the ball at p = 0"));
        assert!(e.contains("a straight lead of it meets an obstacle"), "{e}");
    }
}

/// Ports that slide 100 mm aside over 1e180 s, past a bead no look at them lands on. Squared, their rate is 0.
#[test]
fn a_cable_that_moves_slowly_over_ages_clears_what_it_passes() {
    let src = |ages: &str, slow: &str, bead: &str| {
        format!(
            "(import \"std\")\n(t-span 0 {ages}s)\n(def shift (* {slow} (/ t 1s)))\n(def wall (move (sphere .1) {bead} 0))\n\
             (def cable (wire-bundle (cable-port (vec 0 shift 0) (vec 1 0 0) 4 (vec 0 1 0)) (cable-port (vec 60 shift 0) (vec -1 0 0) 4 (vec 0 1 0)) wall 0 .6 .3 8 (vec 1) (length 90)))\n\
             (def shape (cable-shape cable))\n(body b (shape shape))"
        )
    };
    for (ages, slow) in [("1", "100"), ("1e170", "1e-168"), ("1e180", "1e-178"), ("1e300", "1e-298")] {
        let e = load(&src(ages, slow, "2 3.125")).err().unwrap_or_else(|| panic!("over {ages} s it goes through the bead"));
        assert!(e.message.contains("it meets an obstacle"), "{e:?}");
        load(&src(ages, slow, "2 -3.125")).unwrap_or_else(|e| panic!("over {ages} s: {e:?}"));
    }
}

/// Two params that load at 0 are not one: a ball only the swept one carries into the lead is not the ball that
/// stayed clear of it.
#[test]
fn a_moving_cables_kept_route_knows_which_param_moves_its_obstacle() {
    let dir = Scratch::new("cable-key");
    let of = |k: &str| slid("(param p 0)\n(param q 0)", &format!("(move (sphere 1) 2 (- 10 (* 20 {k})) 0)"), "p", "(vec 0 1 0)");
    sweep(&dir, &of("q"), "p", 0., 1.).expect("q stays 0, and the ball 10 mm off");
    let e = sweep(&dir, &of("p"), "p", 0., 1.).err().expect("p carries the ball through the lead");
    assert!(e.contains("a straight lead of it meets an obstacle"), "{e}");
    sweep(&dir, &of("q"), "p", 0., 1.).expect("and q still stays 0");
}

/// Square to its exit at both ends of the motion and up to 45 degrees off half way: a ribbon drawn to it reaches 12
/// mm to the side.
#[test]
fn a_port_whose_row_leans_off_square_as_it_moves_is_refused_saying_when() {
    let dir = Scratch::new("cable-square");
    let row = "(vec (* 4 u (- 1 u)) 1 0)";
    let ribbon = |src: String| src.replace("(wire-bundle home", "(ribbon-cable home").replace("wall 0 .6 .3 8 (vec 1)", "wall 12 .2 .5 10 \"#DFD6C7\"");
    let over_t = load(&ribbon(slid("(t-span 0 1s)\n(def u (/ t 1s))", "inf", "u", row))).map_err(|e| e.message);
    let over_u = sweep(&dir, &ribbon(slid("(param u 0)", "inf", "u", row)), "u", 0., 1.);
    for (name, r) in [("t", over_t), ("u", over_u)] {
        let e = r.err().unwrap_or_else(|| panic!("over {name} it follows a row that leans"));
        assert!(e.contains("the 'to' port's row is not square to its exit") && e.contains(&format!("at {name} = ")), "{e}");
    }
    // Leaning together they stay square.
    let turning = ribbon(slid("(t-span 0 1s)\n(def u (/ t 1s))", "inf", "u", "(vec (sin u) (cos u) 0)")).replace("(vec -1 0 0)", "(vec (neg (cos u)) (sin u) 0)");
    load(&turning).unwrap_or_else(|e| panic!("{e:?}"));
}

/// Ranges so short that a step along them rounds to none, and so far out that the sum of two numbers in them is past
/// the largest.
#[test]
fn a_cable_swept_over_a_range_at_the_ends_of_what_numbers_hold_is_laid_out_or_refused_and_never_hangs() {
    let dir = Scratch::new("cable-tiny");
    let (done, told) = std::sync::mpsc::channel();
    let ranges = [
        (1., 1f64.next_up().next_up(), ""),
        (1., 1f64.next_up(), ""),
        (1f64.next_down(), 1f64.next_up(), ""),
        (1., 1. + 1e-12, ""),
        (1e308, 1.01e308, ""),
        (-1.01e308, -1e308, ""),
        (0., 5e-324, "too narrow"),
        (-8e307, 8e307, "too wide"),
        (-1e308, 1e308, "too wide"),
    ];
    std::thread::spawn(move || {
        for (lo, hi, _) in ranges {
            let r = sweep(&dir, &slid(&format!("(param p {lo:e})"), "inf", "(clamp p 0 1)", "(vec 0 1 0)"), "p", lo, hi);
            done.send(r.map(|d| Paths::of(&d).at(&Ctx::new(0., vec![hi]))[0].iter().map(|p| p.length).sum::<f64>())).unwrap();
        }
    });
    for (lo, hi, why) in ranges {
        match told.recv_timeout(std::time::Duration::from_secs(60)).unwrap_or_else(|e| panic!("[{lo:e}, {hi:e}] is still laying out: {e}")) {
            Ok(length) => assert!(why.is_empty() && (length - 90.).abs() < 0.02, "[{lo:e}, {hi:e}]: {length} mm"),
            Err(e) => assert!(!why.is_empty() && e.contains(why), "[{lo:e}, {hi:e}]: {e}"),
        }
    }
}
