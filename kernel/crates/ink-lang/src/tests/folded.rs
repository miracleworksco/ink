//! Folded ribbons (std.ink, `(folded RADIUS)`). A ribbon is laid out again here from its path alone: unrolled it is a
//! flat strip, so a point of its material, given along it and across it, has one place in space. What the kernel
//! draws, and says of its distance, is held to that.
use super::*;
use ink_core::v3::{add, cross, dot, norm, scale, sub, unit};
use std::f64::consts::PI;

const THICK: f64 = 0.3;

/// A port: its point, its way out and its pin row, with a 4 mm lead.
type Port = [V3; 3];

/// A socket at the origin out along +x, its row along +y.
const A: Port = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];

/// The far ports a ribbon from A folds to reach, and in how many folds.
const FAR: [(&str, Port, usize); 7] = [
    ("in one plane", [[60., 0., 8.], [-1., 0., 0.], [0., 1., 0.]], 0),
    ("round a corner", [[40., 30., 0.], [0., -1., 0.], [1., 0., 0.]], 1),
    ("facing, a quarter turn about its exit", [[50., 0., 0.], [-1., 0., 0.], [0., 0., 1.]], 1),
    ("set to one side", [[60., 15., 0.], [-1., 0., 0.], [0., 1., 0.]], 2),
    ("set to one side by less than its width", [[60., 5., 0.], [-1., 0., 0.], [0., 1., 0.]], 2),
    ("on a board above, to one side", [[60., 15., 9.], [-1., 0., 0.], [0., 1., 0.]], 2),
    ("back beside it", [[0., 20., 0.], [1., 0., 0.], [0., -1., 0.]], 2),
];

fn text(b: &Port, width: f64, wall: &str, options: &str) -> String {
    let port = |p: &Port| {
        let v = p.map(|v| format!("(vec {} {} {})", v[0], v[1], v[2]));
        format!("(cable-port {} {} 4 {})", v[0], v[1], v[2])
    };
    format!(
        "(import \"std\")\n(def wall {wall})\n(def flex (ribbon-cable {} {} wall {width} {THICK} .5 3 \"#DFD6C7\" (folded 1mm) {options}))\n\
         (def path (nth (cable-paths flex) 0))\n(def cut (nth (cut-lengths flex) 0))\n(def end (path-at path cut))\n\
         (def finish (vec (get end \"origin\") (get end \"x\") (get end \"z\")))\n(body ribbon (shape (cable-shape flex)))\n(body block (shape wall))\n",
        port(&A),
        port(b)
    )
}

fn load(src: &str) -> Result<Doc, InkError> {
    Doc::load_str_in(&CORE, src, "folded.ink", Path::new("."), &[])
}

fn refused(src: &str) -> String {
    match load(src) {
        Ok(_) => panic!("laid out:\n{src}"),
        Err(e) => e.message,
    }
}

fn numbers(d: &Doc, v: &Value) -> Vec<f64> {
    match v {
        Value::Field(n, _) => vec![d.scalar(*n, &Ctx::new(0., vec![]))],
        Value::Vec(v) => v.iter().flat_map(|x| numbers(d, x)).collect(),
        _ => panic!("not a number"),
    }
}

/// A run as the path lists it.
enum Run {
    Flat(V3, V3),
    /// Centre, axis, radius, start from the centre, angle, climb per radian.
    Turn(V3, V3, f64, V3, f64, f64),
}

struct Ribbon {
    d: Doc,
    tape: Tape,
    ctx: Ctx,
    width: f64,
    runs: Vec<(f64, Run)>,
    /// Where each run starts along the ribbon, and the pin row there.
    starts: Vec<(f64, V3)>,
    length: f64,
}

fn turn(v: V3, axis: V3, angle: f64) -> V3 {
    let (s, c) = angle.sin_cos();
    add(add(scale(v, c), scale(cross(axis, v), s)), scale(axis, dot(axis, v) * (1. - c)))
}

impl Ribbon {
    fn new(b: &Port, width: f64, wall: &str, options: &str) -> Self {
        let d = load(&text(b, width, wall, options)).unwrap_or_else(|e| panic!("{b:?} {options}: {}", e.message));
        let Some(Value::Vec(path)) = d.def("path") else { panic!("no path") };
        let Value::Vec(pieces) = &path[0] else { panic!("no pieces") };
        let v3 = |v: &[f64]| [v[0], v[1], v[2]];
        let runs: Vec<(f64, Run)> = pieces
            .iter()
            .map(|p| {
                let n = numbers(&d, p);
                (
                    n[1],
                    if n[0] == 0. {
                        Run::Flat(v3(&n[2..]), v3(&n[5..]))
                    } else {
                        Run::Turn(v3(&n[2..]), v3(&n[5..]), n[8], v3(&n[9..]), n[12], if n[0] == 2. { n[13] } else { 0. })
                    },
                )
            })
            .collect();
        let (mut row, mut at) = (A[2], 0.);
        let mut starts = vec![];
        for (l, r) in &runs {
            starts.push((at, row));
            at += l;
            if let Run::Turn(_, axis, _, _, angle, _) = r {
                row = turn(row, *axis, *angle);
            }
        }
        let tape = Tape::new(&d.g, d.body("ribbon").unwrap().shape);
        Ribbon { tape, ctx: Ctx::new(0., vec![]), width, runs, starts, length: at, d }
    }

    fn field(&self, p: V3) -> f64 {
        eval_point(&self.tape, &self.ctx, p)
    }

    fn folds(&self) -> usize {
        (0..self.runs.len()).filter(|&i| self.is_fold(i)).count()
    }

    /// Travel at the start of a run.
    fn along(r: &Run) -> V3 {
        match r {
            Run::Flat(a, b) => unit(sub(*b, *a)),
            Run::Turn(_, u, r, f, _, climb) => unit(add(scale(cross(*u, *f), *r), scale(*u, *climb))),
        }
    }

    /// Material `s` mm along, `y` across and `z` through: rolled round run `i`, or flat before and after it.
    fn on(&self, i: usize, s: f64, y: f64, z: f64) -> (f64, V3) {
        let (from, row) = self.starts[i];
        let t = Self::along(&self.runs[i].1);
        let flat = add(scale(t, s - from), scale(row, y));
        match &self.runs[i].1 {
            Run::Flat(a, _) => (0., add(*a, add(flat, scale(cross(t, row), z)))),
            Run::Turn(c, u, r, f, angle, _) => {
                let round = cross(*u, *f);
                let rolled = dot(flat, round) / r;
                let phi = rolled.clamp(0., *angle);
                let (out, on) = (turn(*f, *u, phi), turn(round, *u, phi));
                // Its face is out or in as the row and travel make it.
                let face = dot(cross(t, row), *f);
                (rolled / angle, add(*c, add(add(scale(*u, dot(flat, *u)), scale(out, r + face * z)), scale(on, (rolled - phi) * r))))
            }
        }
    }

    /// Where a point of the ribbon's material is in space. A crease runs across it at 45 degrees, so material beside
    /// the middle may be on a fold the middle has not come to, or has left: of two folds close together, on either.
    fn at(&self, s: f64, y: f64, z: f64) -> V3 {
        let i = self.starts.iter().rposition(|(from, _)| *from <= s).unwrap();
        let near = i.saturating_sub(2)..(i + 3).min(self.runs.len());
        near.filter(|&j| self.is_fold(j)).map(|j| self.on(j, s, y, z)).find(|(k, _)| (0. ..=1.).contains(k)).unwrap_or_else(|| self.on(i, s, y, z)).1
    }

    fn is_fold(&self, i: usize) -> bool {
        matches!(self.runs[i].1, Run::Turn(.., climb) if climb != 0.)
    }

    /// Points over both faces and both edges, `step` mm apart.
    fn skin(&self, step: f64) -> Vec<V3> {
        let (n, m) = ((self.length / step).ceil() as usize, (self.width / step).ceil() as usize);
        let mut out = vec![];
        for i in 0..=n {
            for j in 0..=m {
                let (s, y) = (self.length * i as f64 / n as f64, self.width * (j as f64 / m as f64 - 0.5));
                out.extend([self.at(s, y, 0.5 * THICK), self.at(s, y, -0.5 * THICK)]);
            }
        }
        out
    }
}

/// Numbers in 0..1, the same every run.
fn rolls() -> impl FnMut() -> f64 {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Lined up run to run in place, travel and row, from one socket's pin row to the other's, each lead straight and
/// every bend and fold no tighter than asked.
fn joined(r: &Ribbon, b: &Port, what: &str) {
    let near = |p: V3, q: V3, name: &str| assert!(norm(sub(p, q)) < 1e-6, "{what}: {name} {p:?}, not {q:?}");
    near(r.on(0, 0., 0., 0.).1, A[0], "starts at");
    near(Ribbon::along(&r.runs[0].1), A[1], "leaves along");
    for i in 1..r.runs.len() {
        let s = r.starts[i].0;
        near(r.on(i - 1, s, 0., 0.).1, r.on(i, s, 0., 0.).1, "a run starts at");
        let along = Ribbon::along(&r.runs[i - 1].1);
        let left = if let Run::Turn(_, axis, _, _, angle, _) = &r.runs[i - 1].1 { turn(along, *axis, *angle) } else { along };
        near(left, Ribbon::along(&r.runs[i].1), "a run sets off along");
        assert!(dot(left, r.starts[i].1).abs() < 1e-9, "{what}: the row is not square to the ribbon at {s} mm");
    }
    let end = r.length;
    let last = r.runs.len() - 1;
    near(r.on(last, end, 0., 0.).1, b[0], "ends at");
    near(sub(r.on(last, end, 1., 0.).1, r.on(last, end, 0., 0.).1), b[2], "ends with its row");
    near(sub(r.on(last, end - 1., 0., 0.).1, r.on(last, end, 0., 0.).1), b[1], "comes in along");
    for i in [0, last] {
        assert!(matches!(r.runs[i], (l, Run::Flat(..)) if l >= 4. - 1e-9), "{what}: a lead is not straight for its 4 mm");
    }
    for (_, run) in &r.runs {
        if let Run::Turn(_, axis, radius, _, angle, climb) = run {
            if *climb == 0. {
                assert!(*radius >= 3. * (1. - 1e-12), "{what}: a bend of {radius} mm");
            } else {
                // Half round at one radius, climbing it each radian: 45 degrees.
                assert!((radius - 1.).abs() < 1e-12 && (angle - PI).abs() < 1e-12 && (climb.abs() - radius).abs() < 1e-12);
                assert!((dot(Ribbon::along(run), *axis).abs() - 0.5f64.sqrt()).abs() < 1e-9);
            }
        }
    }
}

/// No two places of the ribbon a good way apart along it are closer in space than its thickness.
fn untangled(r: &Ribbon, what: &str) {
    let n = (r.length / 0.4) as usize;
    let points: Vec<(f64, V3)> = (0..=n)
        .flat_map(|i| (0..=16).map(move |j| (i, j)))
        .map(|(i, j)| {
            let s = r.length * i as f64 / n as f64;
            (s, r.at(s, r.width * (j as f64 / 16. - 0.5), 0.))
        })
        .collect();
    for (i, (s, p)) in points.iter().enumerate() {
        for (u, q) in &points[i..] {
            // Two places as far apart in the flat strip as a fold's half turn.
            assert!(u - s < PI + r.width || norm(sub(*p, *q)) > THICK, "{what}: {s:.1} mm and {u:.1} mm along it meet at {p:?}");
        }
    }
}

#[test]
fn a_folded_ribbon_runs_flat_from_socket_to_socket_at_its_exact_length() {
    for (what, b, folds) in &FAR {
        for options in ["", "(length 150)", "(vec 0 0 -1) (length 97.3mm)"] {
            let r = Ribbon::new(b, 8., "inf", options);
            assert_eq!(r.folds(), *folds, "{what}");
            joined(&r, b, what);
            untangled(&r, what);
            // The cut length is its middle's, runs summed; and what was bought.
            let cut = numbers(&r.d, r.d.def("cut").unwrap())[0];
            assert!((cut - r.length).abs() < 1e-9, "{what}: cut {cut}, runs {}", r.length);
            if let Some(l) = [("(length 150)", 150.), ("(vec 0 0 -1) (length 97.3mm)", 97.3)].iter().find(|o| o.0 == options) {
                assert!((cut - l.1).abs() < 1e-9, "{what}: cut {cut}, bought {}", l.1);
            }
            // std's own reading of the path, folds and all: its end, travel and row.
            let end = numbers(&r.d, r.d.def("finish").unwrap());
            for (k, want) in [b[0], scale(b[1], -1.), b[2]].iter().enumerate() {
                assert!((0..3).all(|i| (end[3 * k + i] - want[i]).abs() < 1e-6), "{what}: path-at ends {end:?}");
            }
            // Flat in both sockets: a hair inside its corners is ribbon all along each lead, a hair outside is not.
            for s in [0.01, 2., 3.99, r.length - 3.99, r.length - 2., r.length - 0.01] {
                for (y, z) in [(1., 1.), (1., -1.), (-1., 1.), (-1., -1.)] {
                    let corner = |d: f64| r.field(r.at(s, y * (4. + d), z * (0.5 * THICK + d)));
                    assert!(corner(-0.005) < 0. && corner(0.005) > 0., "{what}: not flat {s} mm along");
                }
            }
        }
    }
}

#[test]
fn a_folded_ribbons_field_is_its_strip_and_never_more_than_its_distance() {
    let mut roll = rolls();
    for (what, b, _) in &FAR {
        let r = Ribbon::new(b, 8., "inf", "");
        // Inside it its field is under 0, and a hundredth of a millimetre outside over: everywhere, creases included.
        for _ in 0..4000 {
            let (s, y, z) = (r.length * (0.001 + 0.998 * roll()), 8. * (roll() - 0.5), THICK * (roll() - 0.5));
            let p = r.at(s, 0.998 * y, 0.98 * z);
            assert!(r.field(p) < 0., "{what}: {p:?}, {s:.2} mm along and {y:.2} across, is not ribbon");
            for q in [r.at(s, y, (0.5 * THICK + 0.01).copysign(z)), r.at(s, 4.01f64.copysign(y), z)] {
                assert!(r.field(q) > 0., "{what}: {q:?}, off {s:.2} mm along and {y:.2} across, is ribbon");
            }
        }
        // Between any two points it changes by no more than they are apart, so off the ribbon it is at most the
        // distance to it: near the crease's axis, where its edges wind tightest, above all.
        let axes: Vec<(V3, V3)> =
            r.runs.iter().filter_map(|(_, r)| if let Run::Turn(c, u, .., climb) = r { (*climb != 0.).then_some((*c, scale(*u, *climb))) } else { None }).collect();
        for i in 0..60_000 {
            let mut near = |c: V3, d: f64| add(c, [d * (roll() - 0.5), d * (roll() - 0.5), d * (roll() - 0.5)]);
            let c = match axes.get(i % 4) {
                Some((c, climb)) => add(*c, scale(*climb, 6. * (i % 101) as f64 / 100. - 1.5)),
                None => r.at(r.length * (i % 997) as f64 / 997., 0., 0.),
            };
            let p = near(c, if i % 3 == 0 { 1.2 } else { 12. });
            let q = near(p, [0.001, 0.1, 8.][i % 3]);
            let (rise, run) = ((r.field(p) - r.field(q)).abs(), norm(sub(p, q)));
            assert!(rise <= run * (1. + 1e-9) + 1e-12, "{what}: from {p:?} to {q:?}, {run} mm, its field changes {rise}");
        }
        let skin = r.skin(0.25);
        for _ in 0..300 {
            let c = r.at(r.length * roll(), 0., 0.);
            let p = add(c, [14. * (roll() - 0.5), 14. * (roll() - 0.5), 14. * (roll() - 0.5)]);
            let far = skin.iter().map(|q| norm(sub(p, *q))).fold(f64::MAX, f64::min);
            assert!(r.field(p) <= far + 1e-9, "{what}: {p:?} is {far} mm off the ribbon, its field says {}", r.field(p));
        }
    }
}

#[test]
fn a_folded_ribbon_keeps_its_gap_from_what_is_in_its_way() {
    // Each wall stands where the bare ribbon would run, or fold.
    let walls = [
        (1, "(move (box 4 40 12) 20 0 0)"),
        (1, "(move (sphere 4) 40 0 1)"),
        (3, "(move (box 4 60 12) 30 0 0)"),
        (3, "(min (move (box 20 9 3) 30 0 3.5) (move (box 20 9 3) 30 15 -4))"),
        (5, "(move (cylinder-z 6 5) 26 8 5)"),
        (2, "(move (box 3 30 9) 25 0 0)"),
    ];
    for (i, wall) in walls {
        let (what, b, folds) = &FAR[i];
        let bare = Ribbon::new(b, 8., "inf", "");
        for options in ["", "(length 120)"] {
            let r = Ribbon::new(b, 8., wall, options);
            assert_eq!(r.folds(), *folds);
            joined(&r, b, what);
            untangled(&r, what);
            let block = Tape::new(&r.d.g, r.d.body("block").unwrap().shape);
            let gap = |r: &Ribbon| r.skin(0.2).iter().map(|p| eval_point(&block, &r.ctx, *p)).fold(f64::MAX, f64::min);
            let g = gap(&r);
            assert!(gap(&bare) < 0.5, "{what}: {wall} is not in its way");
            assert!(g >= 0.5 - 1e-6, "{what} {options}: {g} mm from {wall}");
            if options.is_empty() {
                // It steps aside for nothing where its folds can sit clear, else is pulled in close.
                assert!(r.length > bare.length - 1e-9 && r.length < 1.5 * bare.length, "{what}: {} mm, bare {}", r.length, bare.length);
                assert!(r.length < bare.length + 1e-6 || g < 1., "{what}: {g} mm from {wall}, though it could be pulled in");
            }
        }
    }
}

/// The controller demo with its cards square and its data ribbon folded: over a heatsink and under two looms, past
/// both populated boards. The search once stopped short of the way through.
#[test]
fn a_folded_ribbon_finds_its_way_across_a_crowded_board() {
    let demo = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demos/controller.ink")).unwrap();
    let src = demo.replace("(param pose 0)", "(param pose .5)").replace(
        ".48 .5 10 \"#DFD6C7\"))",
        ".48 .5 4 \"#DFD6C7\" (folded 1.5mm)))\n(def cut (nth (cut-lengths flex) 0))\n(def sort (map (lambda (p) (nth p 0)) (nth (nth (cable-paths flex) 0) 0)))",
    );
    let d = load(&src).unwrap_or_else(|e| panic!("{}", e.message));
    let cut = numbers(&d, d.def("cut").unwrap())[0];
    // 121 mm along and 25 across, before it climbs over the sink.
    assert!((146. ..160.).contains(&cut), "{cut}");
    assert_eq!(numbers(&d, d.def("sort").unwrap()).iter().filter(|&&k| k == 2.).count(), 2);
}

#[test]
fn a_folded_ribbon_too_short_or_too_tight_is_refused_saying_why() {
    // Too short: the length named lays out, and a little less does not.
    for (what, b, _) in &FAR {
        let e = refused(&text(b, 8., "inf", "(length 30)"));
        assert!(e.starts_with("cable length 30.0 mm is too short: the shortest clear folded route found needs "), "{what}: {e}");
        let need: f64 = e.rsplit("needs ").next().unwrap().trim_end_matches(" mm").parse().unwrap();
        let r = Ribbon::new(b, 8., "inf", &format!("(length {need})"));
        assert!((r.length - need).abs() < 1e-9 && need < Ribbon::new(b, 8., "inf", "").length + 0.1 + 1e-9, "{what}: {need}");
        assert!(refused(&text(b, 8., "inf", &format!("(length {})", need - 0.15))).contains("is too short"), "{what}");
    }
    let port = |p: V3, exit: V3, row: V3| text(&[p, exit, row], 8., "inf", "");
    let corner = text(&FAR[1].1, 8., "inf", "");
    for (src, why) in [
        // Rows no fold brings together, and pins that would land in reverse.
        (port([40., 30., 0.], [0., 0., -1.], [1., 1., 0.]), "the two ports' rows are 45.0 degrees apart, neither parallel nor square"),
        (port([60., 0., 0.], [-1., 0., 0.], [0., -1., 0.]), "the ribbon's first pin would land on the last"),
        // No room to step aside: two folds of 1 mm take 4.44 mm.
        (port([60., 3., 0.], [-1., 0., 0.], [0., 1., 0.]), "the far port is 3.0 mm to the side, across the ribbon: two folds of 1 mm radius need at least 4.8 mm"),
        // Pressed through itself, at a fold or a bend.
        (corner.replace("(folded 1mm)", "(folded .15mm)"), "a fold of 0.15 mm radius would press a ribbon 0.3 mm thick through itself"),
        (corner.replace(".5 3 \"", ".5 .1 \""), "a bend of 0.1 mm radius would press"),
        // Walled in where it leaves the socket.
        (text(&FAR[1].1, 8., "(move (box 2 90 90) 6 0 0)", ""), "no clear folded route found with these leads, a 3 mm bend radius and folds of 1 mm radius: the shortest meets material near ("),
        (corner.replace("(folded 1mm)", "(folded 1mm) (folded 2mm)"), "expected one optional (folded RADIUS)"),
        (corner.replace("(folded 1mm)", "(folded 1mm) (vec 1 2 3 4)"), "a ribbon's options are"),
        ("(import \"std\")\n(def a (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)))\n(def loom (wire-bundle a (cable-port (vec 60 0 0) (vec -1 0 0) 4 (vec 0 1 0)) inf 2.5 .8 .35 8 (vec \"#C82D26\") (folded 1mm)))".into(), "only a ribbon-cable takes (folded RADIUS)"),
    ] {
        let e = refused(&src);
        assert!(e.contains(why), "{e}\n  should say: {why}");
    }
    // Slack with nowhere to go: a lid and a floor 6 mm apart, no room for a bow.
    let slot = "(min (move (box 90 90 10) 20 15 8) (move (box 90 90 10) 20 15 -8))";
    let e = refused(&text(&FAR[1].1, 8., slot, "(length 140)"));
    assert!(e.starts_with("cable length 140.0 mm does not lay out folded: its slack would bend tighter than the 3 mm bend radius, or meet an obstacle"), "{e}");
}

/// A cable laid out once from a port whose row turns with t: its near and far rows by turns, and what makes it.
fn frozen(cable: &str, near: &str, far: &str) -> Doc {
    let port = |x: f64, exit: f64, row: &str| format!("(cable-port (vec {x} 0 0) (vec {exit} 0 0) 4 {row})");
    let row = |a: &str| format!("(vec 0 (cos {a}) (sin {a}))");
    let src = format!(
        "(import \"std\")\n(def u (/ t 1s))\n(def flex (ribbon-cable {} {} inf 8 {THICK} .5 5 \"#DFD6C7\" {cable}))\n(body ribbon (shape (cable-shape flex)))",
        port(0., 1., &row(near)),
        port(60., -1., &row(far))
    );
    load(&src).unwrap_or_else(|e| panic!("{cable}: {}", e.message))
}

/// Its socket turning, a ribbon laid out once lies still: it is the claim on that end that the turn breaks. Drawn
/// from the live row it turned its far lead too, out of what it would meet there.
#[test]
fn a_ribbon_laid_out_once_does_not_turn_with_its_socket() {
    for cable in ["(folded 1mm)", "(folded 1mm) (length 70)", "", "(length 70)"] {
        for (near, far, end) in [("(* .5 pi u)", "0", "from"), ("0", "(* .5 pi u)", "to")] {
            let d = frozen(cable, near, far);
            let tape = Tape::new(&d.g, d.body("ribbon").unwrap().shape);
            let edge = |t: f64| eval_point(&tape, &Ctx::new(t, vec![]), [58., 3.5, 0.]);
            assert!(edge(0.) < 0. && edge(1.) == edge(0.), "{cable}: its far lead's edge is {} at t = 0 and {} at t = 1 with '{end}' turning", edge(0.), edge(1.));
            assert!(d.asserts.iter().any(|a| a.name.ends_with(&format!("/{end}"))), "{cable}: the turn is claimed");
        }
    }
}

/// Two cables one line of a helper makes, the first at a port that all but stays: each is held to its own.
#[test]
fn every_cable_one_line_makes_is_held_to_its_own_port() {
    let made = |cable: &str, moves: [&str; 3]| {
        let calls: String = moves.iter().enumerate().map(|(i, m)| format!("(def c{i} (run (* {m} (/ t 1s))))\n")).collect();
        let src = format!(
            "(import \"std\")\n(fn run (y) ({cable} (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)) (cable-port (vec 60 y 0) (vec -1 0 0) 4 (vec 0 1 0)) inf 8 {THICK} .5 3 \"#DFD6C7\" (folded 1mm)))\n{calls}"
        );
        load(&src).unwrap_or_else(|e| panic!("{}", e.message))
    };
    let d = made("ribbon-cable", ["1e-8", "1", "1e-8"]);
    let held: Vec<(&str, f64)> = d
        .asserts
        .iter()
        .filter(|a| a.name.starts_with("cable:"))
        .map(|a| match a.claim {
            Claim::Value(v, ..) => (a.name.as_str(), d.scalar(v, &Ctx::new(1., vec![]))),
            _ => panic!("a value"),
        })
        .collect();
    // The third is the first again, port and formula: one claim says both.
    assert_eq!(held.iter().map(|h| h.0).collect::<Vec<_>>(), ["cable:folded.ink:2/to", "cable:folded.ink:2/to-2"]);
    assert!(held[0].1.abs() < 1e-6 && (held[1].1 + 1.).abs() < 1e-9, "{held:?}");
}

#[test]
fn a_ribbons_fold_is_told_by_its_name_and_a_short_length_by_its_own_digits() {
    let flat = |options: &str| text(&FAR[0].1, 8., "inf", options);
    for not in ["(vec 999 1)", "(vec \"bent\" 1)"] {
        let e = refused(&flat("").replace("(folded 1mm)", not));
        assert!(e.contains("a ribbon's options are a routing direction (vec x y z), (length MM) and (folded RADIUS)"), "{not}: {e}");
    }
    // A hundredth short of what it needs says so, and no more digits than tell them apart.
    let straight: Port = [[70., 0., 0.], [-1., 0., 0.], [0., 1., 0.]];
    for (length, said) in [("69.99", "69.99"), ("69.9999", "69.9999"), ("60", "60.0"), ("59.96", "59.96")] {
        let e = refused(&text(&straight, 8., "inf", &format!("(length {length})")));
        assert_eq!(e, format!("cable length {said} mm is too short: the shortest clear folded route found needs 70.0 mm"));
        // A wire's is found by laying it out: a tenth more, here.
        let wire = format!(
            "(import \"std\")\n(def loom (wire-bundle (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)) (cable-port (vec 70 0 0) (vec -1 0 0) 4 (vec 0 1 0)) inf 0 .6 .3 8 (vec 1) (length {length})))"
        );
        let e = refused(&wire);
        assert!(["70.0", "70.1"].iter().any(|n| e == format!("cable length {said} mm is too short: the shortest clear route found needs {n} mm")), "{e}");
    }
}
