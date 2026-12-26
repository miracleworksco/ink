//! No answer rests on a connection the shape does not have: what a gap holds apart moves (or warms) as it
//! does with the far side taken away, or the solve decides nothing.

use super::*;

/// Whether the solve decides no claim, a gap or something as thin left to its cells.
fn told(s: &sim::Solution) -> bool {
    let r = &s.report;
    r.glued.is_some() || r.thin_left.is_some() || !r.incomplete.is_empty()
}

fn tip(s: &sim::Solution, p: [f64; 3]) -> f64 {
    s.value_at(p).expect("the tip")[2]
}

/// A cantilever 4 mm thick whose tip stands 0.5 mm short of a post held by itself. On 4 mm cells the post's
/// coarse cells touched the beam at an edge, and it read 0.0006 mm at the tip for 0.19, with nothing said.
#[test]
fn a_post_beside_a_cantilevers_tip_carries_none_of_it() {
    let beam = "(def beam (min (box-bounds -10 0 -10 10 -20 24) (box-bounds 0 60 -10 10 0 4)))\n(def post (box-bounds 60.5 80.5 -10 10 -20 24))\n";
    let study = |of: &str| {
        format!(
            "{beam}(body both (shape {of}) (attr material \"aluminum-6061\"))
(study push (shape (shape-of both)) (elastic (material aluminum-6061))
  (fix ground (+ z 18)) (load tip (force 0 0 -20N) (region (box-bounds 50 60 -10 10 3 5))))"
        )
    };
    let alone = tip(&solve(&study("beam"), "push", 4.0), [59.5, 0.0, 2.0]);
    let both = solve(&study("(min beam post)"), "push", 4.0);
    let u = tip(&both, [59.5, 0.0, 2.0]);
    assert!(!told(&both) && (u / alone - 1.0).abs() < 0.03 && (u + 0.19).abs() < 0.01, "{u} mm beside the post, {alone} alone: {:?}", both.report.warnings);
}

/// The same cantilever, its tip's top edge on a held block's bottom edge, the two sharing that line and no face: it read
/// 0.0082 mm for 0.45 with nothing said, with full cells meeting there, on the grid's planes or their samples', split or
/// not, with a lip of the block's over the beam and clear of it, and with four boxes round the edge.
#[test]
fn a_block_that_meets_a_cantilever_along_an_edge_alone_carries_none_of_it() {
    for (top, res, beside) in
        [(6.0, 2.0, ""), (5.5, 2.0, ""), (5.0, 4.0, ""), (6.0, 2.0, "(box-bounds 39 52 0 6 7.5 12)"), (6.0, 4.0, "(box-bounds 40 52 6 12 0 6) (box-bounds 34 40 6 12 6 12)")]
    {
        let study = |of: &str, far: &str| {
            format!(
                "(def beam (box-bounds -4 40 0 6 0 {top}))\n(def block (min (box-bounds 40 52 0 6 {top} 12) {beside}))
(study s (shape {of}) (elastic (E 70000MPa) (nu 0.3)) (fix root (+ x 0)) {far} (load tip (force 0 0 -200N) (region (box-bounds 26 33 -1 7 {} {}))))",
                top - 1.0,
                top + 0.2
            )
        };
        let at = [39.0, 3.0, 3.0];
        let alone = tip(&solve(&study("beam", ""), "s", res), at);
        let both = solve(&study("(min beam block)", "(fix far (min (- 46 x) (- 10 z)))"), "s", res);
        let u = tip(&both, at);
        assert!(
            !told(&both) && (u / alone - 1.0).abs() < 1e-6,
            "{u} mm beside the block, {alone} alone, the beam's top at {top}, beside it {beside:?}: {:?}",
            both.report.warnings
        );
    }
}

/// A turned pin a tenth of a cell from the ring about it: each poked so small a corner into its samples that
/// neither's cells found the other's, and they read as one (0.00007 mm for 0.0011). And the ring's hold, whose
/// region starts in the gap, held the pin by what their tangent planes shared.
#[test]
fn a_turned_pin_in_a_ring_is_carried_by_neither_the_ring_nor_its_hold() {
    // The pin's radius and end, what is about it, that held where, and how the whole is turned.
    let bored = "(max (box-bounds 8.832741 15.832741 -5.0281 5.0281 -5.0281 5.0281) (- 3.288545 (len2 y z)))";
    let ring = "(max (- 3.072099 (len2 y z)) (- (len2 y z) 6.272099) (- (abs (- x 10.669979)) 0.35))";
    for (r, end, about, held, turn) in [
        (3.088545, 13.832741, bored, "(- 14.432741 x)", ([155.4792, -9.9242, 93.8313], "0.80402 1.36359 0.1405")),
        (2.672099, 13.669979, ring, "(- 2.912099 (len2 y z))", ([5.4216, 8.3128, -148.4756], "1.2092 1.06477 0.32086")),
    ] {
        let ([a, b, c], to) = turn;
        let turned = |f: &str| format!("(move (rotate-x (rotate-y (rotate-z {f} {a}deg) {b}deg) {c}deg) {to})");
        let pin = format!("(max (- (len2 y z) {r}) (- x {end}) (- -4 x))");
        let study = |shape: &str, far: String| {
            format!(
                "(study s (shape {}) (elastic (E 70000MPa) (nu 0.3)) (fix root {}){far} (load tip (force 0 0 -5N) (region {})))",
                turned(shape),
                turned("(+ x 2)"),
                turned(&format!("(max (- (len2 y z) {}) (- {} x))", r + 0.08, end - 2.0))
            )
        };
        let alone = solve(&study(&pin, String::new()), "s", 2.0).max_nodal().unwrap().value;
        let both = solve(&study(&format!("(min {pin} {about})"), format!(" (fix far {})", turned(held))), "s", 2.0);
        let share = both.max_nodal().unwrap().value / alone;
        assert!((share - 1.0).abs() < 0.1, "beside {about} held at {held}: {share} of the pin's own: {:?}", both.report.warnings);
    }
}

/// A bar warmed at one end with a plate held cold a hair past its other: the air between carries nothing.
#[test]
fn a_gap_in_a_heat_path_does_not_conduct_as_metal() {
    for gap in [0.05, 0.3, 0.6] {
        let far = 20.0 + gap;
        let src = format!(
            "(def part (min (box-bounds 0 20 0 4 0 4) (box-bounds {far} {} -4 8 3.9 12)))
(study s (shape part) (heat (k 167W/m/K)) (source q (power 1W) (region (- x 2)))
  (convection air (- (abs (- x 9)) 9) (coefficient 1000W/m2/K) (ambient 25degC)) (temperature cold (- {} x) 25degC))",
            far + 8.0,
            far + 6.0
        );
        let s = solve(&src, "s", 2.0);
        // Where the cold plate held the bar's end, the end stood at its temperature.
        let end = s.value_at([19.5, 2.0, 2.0]).expect("the bar's end")[0];
        assert!(told(&s) || end > 25.5, "{gap} mm: the bar's end at {end} C");
    }
}

/// A gap narrower than the finest cells' samples has both its sides in one of them however its cells are split. They
/// were split to the floor to find that again, 15 to 40 s for a hairline 9 cells had told. One along a plane of the
/// finest samples is still split to, and parted.
#[test]
fn a_hairline_is_told_by_the_first_cells_that_find_it() {
    let bars = |seam: f64, gap: f64| {
        format!(
            "(def part (min (box-bounds -4 {seam:?} 0 6 0 6) (box-bounds {:?} 24 -2.6 6 0 6)))
(study s (shape part) (heat (k 167W/m/K)) (source q (power 5W) (region (- 18 x))) (temperature cold (+ x 0) 25degC)
  (convection air (- 23.96 x) (coefficient 500W/m2/K) (ambient 25degC)) (res 2))",
            seam + gap
        )
    };
    for gap in [2e-8, 2e-5, 2e-2] {
        let r = solve(&bars(12.145, gap), "s", 2.0).report;
        let width = r.glued.expect("a glued gap").2;
        assert!((width - gap).abs() < 3e-5 && r.cells_refined == 0, "{gap} mm: told as {width} mm, {} cells split", r.cells_refined);
    }
    let r = solve(&bars(12.125, 2e-2), "s", 2.0).report;
    assert!(r.glued.is_none() && r.cells_refined > 0, "{:?}", r.warnings);
}

/// A gap that opens is told where it is narrowest, not where its cell's first sample held both its sides.
#[test]
fn an_opening_gap_is_told_at_its_narrowest() {
    let src = "(def part (min (box-bounds -2 8.145 0 1 0 1) (max (box-bounds 6 16 0 1 0 1) (- (+ 8.147 (* 0.5 y)) x))))
(study s (shape part) (heat (k 20W/m/K)) (temperature cold x 25degC) (source q (power 1W) (region (- 14 x))) (res 2))";
    let (_, at, width) = solve(src, "s", 2.0).report.glued.expect("a glued gap");
    assert!(width < 0.0025 && at[1] < 0.002, "{width} mm at {at:?}, for 0.002 at y = 0");
}

/// The seeds from here on are of `kind` 6.
const STRIPS: u64 = 1 << 32;

/// A beam with a block held a gap away: past its end (whole, its corner or a strip of it alone), under it, beside
/// it, tilted off it, or a finger of the beam's own root under it; cells, sizes and offsets on the grid drawn at random.
struct Case {
    what: &'static str,
    res: f64,
    gap: f64,
    alone: String,
    both: String,
    at: [f64; 3],
}

impl Case {
    fn draw(seed: u64) -> Case {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut r = |lo: f64, hi: f64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            lo + (hi - lo) * (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let res = [1.0, 1.5, 2.0][r(0.0, 3.0) as usize];
        let gap = res * [0.02, 0.05, 0.1, 0.2, 0.3, 0.5][r(0.0, 6.0) as usize] * r(0.8, 1.2);
        let (t, l, w) = (res * r(1.5, 2.5), 7.0 * res + r(0.0, res), res * r(1.2, 2.2));
        let o: Vec<f64> = (0..3).map(|_| if r(0.0, 1.0) < 0.3 { 0.0 } else { r(0.0, res) }).collect();
        let (top, low, q) = (t + 3.0 * res, -4.0 * res, 3.0 * res);
        let kind = if seed >= STRIPS { 6 } else { (seed % 6) as usize };
        // Faces that overlap in a strip narrower than a sample, a hair apart.
        let lap = res * r(0.005, 0.2);
        let gap = if kind == 6 { res * [0.0003, 0.002, 0.007, 0.015, 0.03, 0.1][(seed % 6) as usize] * r(0.8, 1.2) } else { gap };
        let past = l + gap;
        let (what, block, far) = match kind {
            0 => ("past its end", format!("(box-bounds {past} {} -1 {} {low} {top})", past + q, w + 1.0), format!("(- {} x)", past + 0.6 * q)),
            1 => {
                let z = t + gap * r(-0.6, 0.6);
                ("past its corner", format!("(box-bounds {past} {} -1 {} {z} {})", past + q, w + 1.0, z + q), format!("(- {} x)", past + 0.6 * q))
            }
            6 => ("past a strip of its end", format!("(box-bounds {past} {} -1 {} {} {})", past + q, w + 1.0, t - lap, t + q), format!("(- {} x)", past + 0.6 * q)),
            2 => ("under it", format!("(box-bounds {} {} -1 {} {} {})", l - 2.0 * res, l + res, w + 1.0, -gap - q, -gap), format!("(- z {})", -gap - 0.6 * q)),
            3 => ("beside it", format!("(box-bounds {} {} {} {} {low} {top})", l - 2.0 * res, l + res, w + gap, w + gap + q), format!("(- {} y)", w + gap + 0.6 * q)),
            4 => {
                let (a, b) = (r(-35.0, 35.0), r(-20.0, 20.0));
                let half = q * (a.to_radians().cos() + a.to_radians().sin().abs()) * (b.to_radians().cos() + b.to_radians().sin().abs());
                (
                    "tilted off it",
                    format!("(move (rotate-y (rotate-z (box {} {} {}) {b}deg) {a}deg) {} {} {})", 2.0 * q, 2.0 * q, 2.0 * q, past + half, 0.5 * w, 0.5 * t),
                    format!("(- {} x)", past + half),
                )
            }
            _ => ("a slot away from its root's own finger", format!("(box-bounds {} {l} 0 {w} {} {})", -2.0 * res, -gap - t, -gap), format!("(+ x {res})")),
        };
        let moved = |s: &str| format!("(move {s} {} {} {})", o[0], o[1], o[2]);
        let root_low = if kind == 5 { -gap - t - res } else { 0.0 };
        let beam = format!("(min (box-bounds {} 0 0 {w} {root_low} {top}) (box-bounds {} {l} 0 {w} 0 {t}))", -2.0 * res, -2.0 * res);
        let study = |shape: String, fix: String| {
            format!(
                "(study s (shape {shape}) (elastic (E 70000MPa) (nu 0.3)) (fix root {}){fix} (load tip (force 0 0 -5N) (region {})))",
                moved(&format!("(+ x {res})")),
                moved(&format!("(box-bounds {} {l} -1 {} {} {})", l - 2.0 * res, w + 0.4 * gap, 0.6 * t, t + 0.4 * gap))
            )
        };
        Case {
            what,
            res,
            gap,
            alone: study(moved(&beam), String::new()),
            both: study(format!("(min {} {})", moved(&beam), moved(&block)), if kind == 5 { String::new() } else { format!(" (fix far {})", moved(&far)) }),
            at: [l - 0.3 * res + o[0], 0.5 * w + o[1], 0.5 * t + o[2]],
        }
    }
}

/// Whether case `seed` is decided, and what is wrong where its gap is welded with nothing said.
fn parted_or_told(seed: u64) -> (bool, Option<String>) {
    let c = Case::draw(seed);
    let read = |src: &str| try_solve(src, "s", Some(c.res)).unwrap_or_else(|e| panic!("case {seed}: {e:?}\n{src}"));
    let both = read(&c.both);
    if told(&both) {
        return (false, None);
    }
    // The cells split at the gap bend a coarse beam by some percent; welded, it moves a tenth as far.
    let (a, b) = (tip(&read(&c.alone), c.at), tip(&both, c.at));
    let welded = !(0.75..1.4).contains(&(b / a));
    (true, welded.then(|| format!("case {seed}, {} mm {} on {} mm cells: {b} mm at the tip, {a} alone\n{}", c.gap, c.what, c.res, c.both)))
}

fn gaps_are_parted_or_told(seeds: std::ops::Range<u64>) {
    let seeds_start = seeds.start;
    let (count, next) = (seeds.end - seeds.start, std::sync::atomic::AtomicU64::new(seeds.start));
    // One small solve leaves most of a machine idle.
    let found: Vec<(bool, Option<String>)> = std::thread::scope(|s| {
        let one = || std::iter::from_fn(|| Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).filter(|n| *n < seeds.end)).map(parted_or_told).collect::<Vec<_>>();
        let hands: Vec<_> = (0..8).map(|_| s.spawn(one)).collect();
        hands.into_iter().flat_map(|h| h.join().expect("a case")).collect()
    });
    let decided = found.iter().filter(|f| f.0).count() as u64;
    let welded: Vec<String> = found.into_iter().filter_map(|f| f.1).collect();
    assert!(welded.is_empty(), "{} of {count}:\n{}", welded.len(), welded.join("\n"));
    // (hairline strips are mostly told)
    assert!(seeds_start >= STRIPS || 4 * decided >= count, "only {decided} of {count} decided");
}

#[test]
fn gaps_drawn_at_random_are_parted_or_told() {
    gaps_are_parted_or_told(0..12);
    gaps_are_parted_or_told(STRIPS..STRIPS + 12);
    // Slivers of two sizes share a corner here, which once hung on itself and overflowed the stack.
    assert_eq!(parted_or_told(234).1, None);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn many_gaps_drawn_at_random_are_parted_or_told() {
    gaps_are_parted_or_told(12..300);
    gaps_are_parted_or_told(STRIPS + 12..STRIPS + 200);
}

/// Parts that meet, flush or overlapping, on the grid's planes or off them, straight or turned, carry as one.
#[test]
fn parts_that_touch_stay_joined() {
    for (turn, off, over) in [(0.0, 0.0, 0.0), (0.0, 0.31, 0.0), (0.0, 0.31, 0.05), (27.0, 0.17, 0.0), (27.0, 0.17, 0.05)] {
        let study = |of: &str| {
            format!(
                "(def part (move (rotate-y {of} {turn}deg) {off} {off} {off}))
(study s (shape part) (elastic (E 70000MPa) (nu 0.3)) (fix root (move (rotate-y (- x 1) {turn}deg) {off} {off} {off}))
  (load tip (force 0 0 -5N) (region (move (rotate-y (- 14 x) {turn}deg) {off} {off} {off}))))"
            )
        };
        let a = f64::to_radians(turn);
        let at = [14.5 * a.cos() + 1.5 * a.sin() + off, 1.5 + off, -14.5 * a.sin() + 1.5 * a.cos() + off];
        let one = solve(&study("(box-bounds 0 16 0 3 0 3)"), "s", 1.0);
        let two = solve(&study(&format!("(min (box-bounds 0 {} 0 3 0 3) (box-bounds 7.4 16 0 3 0 3))", 7.4 + over)), "s", 1.0);
        let (a, b) = (tip(&one, at), tip(&two, at));
        // (An off-grid seam is still read as a feature under two cells: `sim-flush-seam-read-thin`.)
        let apart = two.report.glued.is_some() || !two.report.incomplete.is_empty();
        assert!(!apart && (b / a - 1.0).abs() < 0.02, "turned {turn}, off {off}, over {over}: {b} in two parts, {a} in one: {:?}", two.report.warnings);
    }
}
