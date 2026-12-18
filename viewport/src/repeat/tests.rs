use super::*;
use crate::compiled::value_of;

const ROW: &str = "(move (repeat-linear (sphere 0.5) 20 2.54 0 0) -24 0 0)";
const SKEW: &str = "(repeat-linear (sphere 0.5) 5 1 2 0.5)";
const GRID: &str = "(move (repeat-linear (move (repeat-linear (min (cylinder-z 0.25 6) (move (cylinder-z 0.5 0.6) 0 0 2.5)) 6 2.54 0 0) -6.35 0 0) 6 0 2.54 0) 0 -6.35 0)";
const OFF: &str = "(repeat-linear (move (box 1 0.6 0.4) 0.9 0.1 0) 6 2 0 0)";
const ENDLESS: &str = "(max (repeat-x (sphere 1) 3) (slab-x -7 7))";
const RING: &str = "(repeat-polar (move (sphere 2) 30 0 0) 12)";
const ODD: &str = "(rotate-z (move (repeat-polar (move (sphere 2) 30 0 0) 7) 5 6 7) 20)";
const TEETH: &str = "(repeat-polar (move (box 6 3 2) 28 2 0) 9)";
const FLANGE: &str = "(max (cylinder-z 40 6) (neg (repeat-polar (move (cylinder-z 2.6 20) 30 0 0) 12)))";

fn lowered(shape: &str) -> Vec<Step> {
    let src = format!("(import \"std\")\n(body b (shape {shape}))\n");
    let mut doc = ink::load_str(&src, "repeat.ink", std::path::Path::new(".")).unwrap();
    let (items, _) = crate::ink_open::items(&mut doc).unwrap();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    crate::fit::lowered(&ink::tape::Tape::new(&doc.g, items[0].shape), &ctx)
}

fn root(code: &[Step]) -> [u32; 1] {
    [code.len() as u32 - 1]
}

/// The kernel's value, in doubles.
fn at(code: &[Step], p: [f64; 3]) -> f64 {
    let mut v: Vec<f64> = Vec::with_capacity(code.len());
    for s in code {
        let arg = |i: u32, n: u8| if s.op >= n { v[i as usize] } else { 0.0 };
        v.push(match s.op {
            0 => s.v,
            1..=3 => p[s.op as usize - 1],
            op => value_of(op as u32, arg(s.a, 5), arg(s.b, 15), arg(s.c, 24)),
        });
    }
    *v.last().unwrap()
}

/// As a shader has it: every step rounded to f32, its atan2 `skew` off.
fn at32(code: &[Step], p: [f32; 3], skew: f32) -> f32 {
    let mut v: Vec<f32> = Vec::with_capacity(code.len());
    for s in code {
        let arg = |i: u32, n: u8| if s.op >= n { v[i as usize] as f64 } else { 0.0 };
        v.push(match s.op {
            0 => s.v as f32,
            1..=3 => p[s.op as usize - 1],
            op => value_of(op as u32, arg(s.a, 5), arg(s.b, 15), arg(s.c, 24)) as f32 + if op == 21 { skew } else { 0.0 },
        });
    }
    *v.last().unwrap()
}

fn has(code: &[Step], ops: &[u8]) -> bool {
    code.iter().any(|s| ops.contains(&s.op))
}

struct Dice(u64);
impl Dice {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// The cell's corners, a grid through it, and `more`.
fn points(lo: [f64; 3], hi: [f64; 3], more: &[[f64; 3]]) -> Vec<[f64; 3]> {
    let mut out: Vec<[f64; 3]> = (0..125).map(|i| std::array::from_fn(|a| lo[a] + (hi[a] - lo[a]) * ((i / [1, 5, 25][a]) % 5) as f64 / 4.0)).collect();
    out.extend(more.iter().filter(|p| (0..3).all(|a| lo[a] <= p[a] && p[a] <= hi[a])));
    out
}

/// The rewritten steps give the formula's own value at each point: exactly where `within`
/// is 0, else within it.
fn agree(code: &[Step], made: &[Step], pts: &[[f64; 3]], within: f64, what: &str) {
    for &p in pts {
        let (a, b) = (at(code, p), at(made, p));
        assert!(a == b || (a.is_nan() && b.is_nan()) || (a - b).abs() <= within, "{what} at {p:?}: {b} for the formula's {a}");
    }
}

#[test]
fn a_row_within_one_period_is_that_copy_moved() {
    let code = lowered(ROW);
    for k in 0..20 {
        let c = -24.0 + 2.54 * k as f64;
        let (lo, hi) = ([c - 1.2, -1.0, -1.0], [c + 1.2, 1.0, 1.0]);
        let made = collapse(&code, &root(&code), lo, hi, 1, false).expect("one copy");
        assert!(!has(&made.code, &[14, 19, 20, 24]), "copy {k} still warped: {:?}", made.code);
        agree(&code, &made.code, &points(lo, hi, &[]), 0.0, "a copy");
        // (Kept among other cells', the floor stays, without its clamp: but the last copy's,
        // which the clamp is.)
        let shared = collapse(&code, &root(&code), lo, hi, 1, true).expect("the clamp decided");
        assert!(has(&shared.code, &[14]) == (k < 19) && !has(&shared.code, &[19, 20, 24]), "copy {k}: {:?}", shared.code);
        agree(&code, &shared.code, &points(lo, hi, &[]), 0.0, "a copy, its floor kept");
    }
    // Past its ends every index is the end's copy.
    for (lo, hi, end) in [([-60.0, -1.0, -1.0], [-25.5, 1.0, 1.0], -24.0), ([25.6, -1.0, -1.0], [70.0, 1.0, 1.0], 24.26)] {
        let made = collapse(&code, &root(&code), lo, hi, 1, true).expect("the end's copy");
        assert!(!has(&made.code, &[14, 19, 20, 24]), "past the end: {:?}", made.code);
        agree(&code, &made.code, &points(lo, hi, &[]), 0.0, "past the end");
        assert!((at(&made.code, [end, 0.0, 0.0]) + 0.5).abs() < 1e-9, "the end's copy is not at {end}");
    }
}

#[test]
fn a_row_at_a_seam_is_its_two_copies_each_on_its_side() {
    for (shape, seam_of) in [(ROW, Box::new(|k: f64| -24.0 + 2.54 * (k + 0.5)) as Box<dyn Fn(f64) -> f64>), (OFF, Box::new(|k: f64| 2.0 * (k + 0.5)))] {
        let code = lowered(shape);
        for k in 0..5 {
            let seam = seam_of(k as f64);
            // (On the seam, and each of the doubles about it.)
            let mut near = vec![seam];
            for _ in 0..4 {
                near.push(near[near.len() - 1].next_up());
            }
            for _ in 0..4 {
                near.push(near[0].min(near[near.len() - 1]).next_down());
            }
            let near: Vec<[f64; 3]> = near.iter().flat_map(|&x| [[x, 0.0, 0.0], [x, 0.3, -0.2]]).collect();
            for w in [1e-9, 1e-3, 0.3, 1.0] {
                let (lo, hi) = ([seam - w, -1.0, -1.0], [seam + 0.7 * w, 1.0, 1.0]);
                let made = collapse(&code, &root(&code), lo, hi, 4, false).expect("two copies");
                assert!(has(&made.code, &[24]) && !has(&made.code, &[14]), "{shape}, seam {k}: {:?}", made.code);
                agree(&code, &made.code, &points(lo, hi, &near), 0.0, "two copies");
                // One outcome only is not two: the floor stays.
                if let Some(one) = collapse(&code, &root(&code), lo, hi, 1, false) {
                    assert!(has(&one.code, &[14]), "{shape}, seam {k}: one copy of two: {:?}", one.code);
                    agree(&code, &one.code, &points(lo, hi, &near), 0.0, "a seam kept");
                }
            }
        }
    }
}

#[test]
fn a_seam_the_shape_is_far_from_is_gone() {
    // A row of posts on a plate: at a seam, under the plate, each copy is farther than the plate.
    let code = lowered("(min (move (repeat-linear (box 0.6 0.6 8) 20 2.54 0 0) -24 0 0) (move (box 60 12 1.6) 0 0 -6))");
    let seam = -24.0 + 2.54 * 3.5;
    let (lo, hi) = ([seam - 0.3, 2.0, -7.0], [seam + 0.3, 2.5, -6.5]);
    for (cases, shared) in [(1, true), (1, false), (4, false)] {
        let made = collapse(&code, &root(&code), lo, hi, cases, shared).expect("the plate alone");
        assert!(!has(&made.code, &[14, 24]) && made.code.len() < code.len() / 2, "{:?}", made.code);
        agree(&code, &made.code, &points(lo, hi, &[]), 0.0, "the plate");
    }
}

#[test]
fn a_wedge_is_its_copy_turned() {
    for (shape, n) in [(RING, 12), (TEETH, 9), (FLANGE, 12)] {
        let code = lowered(shape);
        for k in 0..n {
            let a = std::f64::consts::TAU * k as f64 / n as f64;
            let c = [30.0 * a.cos(), 30.0 * a.sin()];
            let (lo, hi) = ([c[0] - 3.0, c[1] - 3.0, -4.0], [c[0] + 3.0, c[1] + 3.0, 4.0]);
            for shared in [false, true] {
                let made = collapse(&code, &root(&code), lo, hi, 1, shared).expect("one wedge");
                assert!(!has(&made.code, &[11, 12, 14, 21, 24]), "{shape}, wedge {k}: {:?}", made.code);
                agree(&code, &made.code, &points(lo, hi, &[]), 1e-11, "a wedge");
            }
        }
    }
}

#[test]
fn across_the_cut_is_one_wedge_or_two() {
    // An even count's wedge about -x is one copy, turned half way: on both sides of the cut.
    let code = lowered(RING);
    let cut: Vec<[f64; 3]> = [0.0, -0.0, f64::MIN_POSITIVE, -f64::MIN_POSITIVE, 1e-300, -1e-300, 1e-12, -1e-12].iter().map(|&y| [-30.5, y, 0.4]).collect();
    let (lo, hi) = ([-33.0, -2.5, -3.0], [-27.0, 3.0, 3.0]);
    for shared in [false, true] {
        let made = collapse(&code, &root(&code), lo, hi, 1, shared).expect("one wedge across the cut");
        assert!(!has(&made.code, &[11, 12, 14, 21, 24]), "{:?}", made.code);
        agree(&code, &made.code, &points(lo, hi, &cut), 1e-11, "across the cut");
    }
    // An odd count's cut is a seam: two rotated copies (no sin/cos/floor), keeping exact
    // atan2 / floor predicates on the cut so every point (including ±0.0 and ±1e-14) matches.
    let code = lowered("(repeat-polar (move (sphere 2) 30 0 0) 7)");
    assert!(collapse(&code, &root(&code), lo, hi, 1, true).is_none_or(|m| has(&m.code, &[14])), "two wedges as one");
    let made = collapse(&code, &root(&code), lo, hi, 4, false).expect("two wedges across the cut");
    assert!(has(&made.code, &[24]) && !has(&made.code, &[11, 12, 14]), "{:?}", made.code);
    agree(&code, &made.code, &points(lo, hi, &cut), 1e-11, "across an odd cut");
}

#[test]
fn the_axis_is_left_as_it_is() {
    for shape in [RING, TEETH] {
        let code = lowered(shape);
        for cases in [1, 4] {
            assert!(collapse(&code, &root(&code), [-1.0, -0.5, -1.0], [0.7, 1.0, 1.0], cases, false).is_none(), "{shape}: a cell about the axis");
        }
    }
}

/// Cells of every size and place: wherever the steps are rewritten they are the formula's.
#[test]
fn every_cell_has_the_formulas_value() {
    let mut dice = Dice(0x9E3779B97F4A7C15);
    let (mut one, mut joined, mut turned) = (0, 0, 0);
    for (shape, polar) in [(ROW, false), (SKEW, false), (GRID, false), (OFF, false), (ENDLESS, false), (RING, true), (ODD, true), (TEETH, true), (FLANGE, true)] {
        let code = lowered(shape);
        for _ in 0..400 {
            let c = [90.0 * dice.next() - 45.0, 90.0 * dice.next() - 45.0, 16.0 * dice.next() - 8.0];
            let h: [f64; 3] = std::array::from_fn(|_| 10f64.powf(4.0 * dice.next() - 3.0));
            let (lo, hi): ([f64; 3], [f64; 3]) = (std::array::from_fn(|a| c[a] - h[a]), std::array::from_fn(|a| c[a] + h[a]));
            let more: Vec<[f64; 3]> = (0..40).map(|_| std::array::from_fn(|a| lo[a] + (hi[a] - lo[a]) * dice.next())).collect();
            let mut pts = points(lo, hi, &more);
            if polar {
                // (Within rounding of a seam a point may be given the copy on its other
                // side, as the formula's own floor may: where the copies differ there, a
                // jump, the point is not asked.)
                pts.retain(|p| {
                    let v = at(&code, *p);
                    [[1e-7, 0.0], [-1e-7, 0.0], [0.0, 1e-7], [0.0, -1e-7]].iter().all(|d| (at(&code, [p[0] + d[0], p[1] + d[1], p[2]]) - v).abs() < 1e-5)
                });
            }
            for (cases, shared) in [(1, true), (1, false), (4, false)] {
                let Some(made) = collapse(&code, &root(&code), lo, hi, cases, shared) else { continue };
                assert!(made.code.iter().enumerate().all(|(k, s)| s.op < 5 || (s.a as usize) < k && (s.op < 15 || (s.b as usize) < k) && (s.op < 24 || (s.c as usize) < k)));
                agree(&code, &made.code, &pts, if polar { 1e-10 } else { 0.0 }, shape);
                one += !has(&made.code, &[14, 24]) as usize;
                joined += (has(&made.code, &[24]) && !has(&made.code, &[14])) as usize;
                turned += (polar && !has(&made.code, &[21])) as usize;
            }
        }
    }
    assert!(one > 2000 && joined > 150 && turned > 800, "{one} cells of one copy, {joined} of a few joined, {turned} turned: too few to have tested them");
}

fn program(shape: &str) -> Program {
    let code = lowered(shape);
    Program { code: code.iter().map(|s| Node { op: s.op, a: s.a as usize, b: s.b as usize, c: s.c as usize, v: s.v }).collect() }
}

/// Across a seam the copies meet at, the cell's slope is theirs; across one they step at, none.
#[test]
fn a_seam_has_its_copies_slope_where_they_meet() {
    let housing = "(move (repeat-linear (extrude-z (max (rect-2d 2.54 2.54) (* (sqrt 0.5) (- (+ (abs x) (abs y)) 2.29))) 0 2.5) 20 2.54 0 0) -24 0 0)";
    let bounded = |l: f64| l.is_finite() && l > 0.0;
    let seam = -24.0 + 2.54 * 3.5;
    for (shape, meets) in [(ROW, true), (housing, true), (GRID, true), (OFF, false), ("(move (repeat-linear (move (sphere 0.5) 0.3 0 0) 20 2.54 0 0) -24 0 0)", false)] {
        let p = program(shape);
        let seam = if shape == OFF {
            7.0
        } else if shape == GRID {
            -6.35 + 2.54 * 1.5
        } else {
            seam
        };
        let (lo, hi) = ([seam - 0.2, 0.1, 0.2], [seam + 0.3, 0.6, 0.7]);
        assert!(!bounded(p.lipschitz(lo, hi)), "{shape}: a slope across a floor's step: this tests nothing");
        let l = slope(&p, lo, hi);
        assert_eq!(bounded(l), meets, "{shape}: slope {l} across its seam");
        assert!(!meets || l < 1.5, "{shape}: slope {l} of copies of slope 1");
        // Within one period it is the copy's own.
        let (lo, hi) = ([seam + 0.2, 0.1, 0.2], [seam + 0.7, 0.6, 0.7]);
        assert!(bounded(slope(&p, lo, hi)) && slope(&p, lo, hi) < 1.5, "{shape}: within a period");
    }
    // Two wedges are turned apart, not mirrored: no slope is claimed.
    let a = std::f64::consts::TAU * 2.5 / 12.0;
    let c = [30.0 * a.cos(), 30.0 * a.sin()];
    assert!(!bounded(slope(&program(RING), [c[0] - 0.3, c[1] - 0.3, -0.3], [c[0] + 0.3, c[1] + 0.3, 0.3])));
}

/// No two points of a cell are farther apart in value than its slope times their distance.
#[test]
fn a_slope_given_holds_between_every_two_points() {
    let mut dice = Dice(0xD1B54A32D192ED03);
    let mut across = 0;
    for shape in [ROW, GRID, ENDLESS, RING, FLANGE, "(min (move (repeat-linear (box 0.6 0.6 8) 20 2.54 0 0) -24 0 0) (move (box 60 12 1.6) 0 0 -3))"] {
        let (p, code) = (program(shape), lowered(shape));
        for _ in 0..300 {
            let c = [60.0 * dice.next() - 30.0, 16.0 * dice.next() - 8.0, 8.0 * dice.next() - 4.0];
            let h: [f64; 3] = std::array::from_fn(|_| 10f64.powf(2.5 * dice.next() - 2.5));
            let (lo, hi): ([f64; 3], [f64; 3]) = (std::array::from_fn(|a| c[a] - h[a]), std::array::from_fn(|a| c[a] + h[a]));
            let l = slope(&p, lo, hi);
            if !(l.is_finite() && l > 0.0) {
                continue;
            }
            across += !(p.lipschitz(lo, hi).is_finite()) as usize;
            for _ in 0..60 {
                let (a, b): ([f64; 3], [f64; 3]) = (std::array::from_fn(|k| lo[k] + (hi[k] - lo[k]) * dice.next()), std::array::from_fn(|k| lo[k] + (hi[k] - lo[k]) * dice.next()));
                let d = (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt();
                let (va, vb) = (at(&code, a), at(&code, b));
                assert!((va - vb).abs() <= l * d * (1.0 + 1e-9) + 1e-9, "{shape}: {va} at {a:?} and {vb} at {b:?}, {d} apart, slope {l}");
            }
        }
    }
    assert!(across > 40, "{across} cells across a seam given a slope: too few to have tested them");
}

/// A shader's f32 never has a copy the cell was not given: within its rounding of a seam,
/// the cell is not one copy's.
#[test]
fn no_copy_is_taken_within_f32s_rounding_of_a_seam() {
    let inside = |lo: [f64; 3], hi: [f64; 3]| -> Vec<[f32; 3]> {
        points(lo, hi, &[])
            .into_iter()
            .map(|p| {
                std::array::from_fn(|a| {
                    let mut x = p[a] as f32;
                    while (x as f64) < lo[a] {
                        x = x.next_up();
                    }
                    while (x as f64) > hi[a] {
                        x = x.next_down();
                    }
                    x
                })
            })
            .collect()
    };
    let mut taken = 0;
    let mut check = |code: &[Step], lo: [f64; 3], hi: [f64; 3], within: f32| {
        for cases in [1, 4] {
            let Some(made) = collapse(code, &root(code), lo, hi, cases, false) else { continue };
            taken += !has(&made.code, &[14, 24]) as usize;
            for p in inside(lo, hi) {
                for skew in [-ATAN2 as f32, 0.0, ATAN2 as f32] {
                    let (a, b) = (at32(code, p, skew), at32(&made.code, p, 0.0));
                    assert!((a - b).abs() <= within, "f32 at {p:?} in {lo:?}..{hi:?}: {b} for the formula's {a}");
                }
            }
        }
    };
    let row = lowered(ROW);
    for k in [0.0, 7.0, 18.0] {
        let seam = -24.0 + 2.54 * (k + 0.5);
        for d in [0.0, 1e-8, 1e-7, 1e-6, 3e-6, 1e-5, 1e-4, 1e-3, 1e-2] {
            check(&row, [seam + d, -0.5, -0.5], [seam + d + 0.5, 0.5, 0.5], 1e-3);
            check(&row, [seam - d - 0.5, -0.5, -0.5], [seam - d, 0.5, 0.5], 1e-3);
        }
    }
    // (A wrong copy of the row is 2.54 off; of the ring, 15. The skew moves the ring's own by 0.03.)
    let ring = lowered(RING);
    for k in [0.0, 5.0, 11.0] {
        let seam = std::f64::consts::TAU * (k + 0.5) / 12.0;
        for d in [1e-6, 1e-5, 1e-4, 5e-4, 1e-3, 2e-3, 5e-3, 2e-2] {
            for side in [-1.0, 1.0] {
                let a = seam + side * d;
                let (c, h) = ([30.0 * a.cos(), 30.0 * a.sin()], 30.0 * d / 4.0);
                check(&ring, [c[0] - h, c[1] - h, -0.5], [c[0] + h, c[1] + h, 0.5], 0.1);
            }
        }
    }
    assert!(taken >= 30, "{taken} cells by a seam one copy's: too few to have tested them");
}

#[test]
fn soundness_guards_reject_unsound_rewrites() {
    // 1. slope() must not panic on grids (op 25) or claim a finite slope for animated bodies (op 4).
    let animated = Program {
        code: vec![
            Node { op: 1, a: 0, b: 0, c: 0, v: 0.0 },
            Node { op: 2, a: 0, b: 0, c: 0, v: 0.0 },
            Node { op: 4, a: 0, b: 0, c: 0, v: 0.0 },
            Node { op: 15, a: 1, b: 2, c: 0, v: 0.0 },
            Node { op: 14, a: 3, b: 0, c: 0, v: 0.0 },
            Node { op: 15, a: 0, b: 4, c: 0, v: 0.0 },
        ],
    };
    assert!(!slope(&animated, [0.0, 0.2, 0.0], [1.0, 0.8, 1.0]).is_finite());
    let with_grid = Program {
        code: vec![
            Node { op: 1, a: 0, b: 0, c: 0, v: 0.0 },
            Node { op: 2, a: 0, b: 0, c: 0, v: 0.0 },
            Node { op: 3, a: 0, b: 0, c: 0, v: 0.0 },
            Node { op: 25, a: 0, b: 1, c: 2, v: 0.0 },
            Node { op: 14, a: 3, b: 0, c: 0, v: 0.0 },
        ],
    };
    assert!(!slope(&with_grid, [0.0; 3], [1.0; 3]).is_finite());

    // 2. Catastrophic cancellation in angle arithmetic must not trigger polar rotation rewrite.
    let cancel = lowered("(+ (* (len2 x y) (sin (- (+ (atan2 y x) 1e16) 1e16))) (floor (/ x 10)))");
    let (lo, hi) = ([1.5, 0.5, -1.0], [2.5, 1.5, 1.0]);
    if let Some(made) = collapse(&cancel, &root(&cancel), lo, hi, 4, false) {
        agree(&cancel, &made.code, &[[2.0, 1.0, 0.0]], 1e-12, "angle cancellation");
    }

    // 3. Asymmetric 7-copy repeat-polar near the cut (-30, 1e-14) and near a ray seam must pick the exact same copy.
    let asym = lowered("(repeat-polar (move (sphere 2) 27 -13 0) 7)");
    let (lo, hi) = ([-33.0, -2.5, -3.0], [-27.0, 3.0, 3.0]);
    let made = collapse(&asym, &root(&asym), lo, hi, 4, false).expect("asym polar across cut collapses");
    agree(&asym, &made.code, &[[-30.0, 1e-14, 0.0], [-30.0, -1e-14, 0.0], [-30.0, 0.0, 0.0], [-30.0, -0.0, 0.0]], 1e-10, "asym odd polar cut");
    let seam = std::f64::consts::PI / 7.0;
    let (sx, sy) = (30.0 * seam.cos(), 30.0 * seam.sin());
    let made_seam = collapse(&asym, &root(&asym), [sx - 2.0, sy - 2.0, -3.0], [sx + 2.0, sy + 2.0, 3.0], 4, false).expect("asym polar across ray seam collapses");
    agree(
        &asym,
        &made_seam.code,
        &[[sx, sy, 0.0], [30.0 * (seam - 1e-14).cos(), 30.0 * (seam - 1e-14).sin(), 0.0], [30.0 * (seam + 1e-14).cos(), 30.0 * (seam + 1e-14).sin(), 0.0]],
        1e-10,
        "asym odd polar ray seam",
    );

    // 4. Undecided select must hull both arms so downstream floor does not fold to the wrong arm.
    let sel = vec![
        Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 },        // 0: x
        Step { op: 0, a: 0, b: 0, c: 0, v: 1.00000004 }, // 1: c
        Step { op: 16, a: 0, b: 1, c: 0, v: 0.0 },       // 2: x - c (< 0 in f64 at x=1, 0 in f32)
        Step { op: 0, a: 0, b: 0, c: 0, v: -1.0 },       // 3: -1
        Step { op: 0, a: 0, b: 0, c: 0, v: 1.0 },        // 4: +1
        Step { op: 24, a: 2, b: 3, c: 4, v: 0.0 },       // 5: select
        Step { op: 14, a: 5, b: 0, c: 0, v: 0.0 },       // 6: floor(select)
    ];
    if let Some(made) = collapse(&sel, &[6], [1.0, 0.0, 0.0], [1.0, 0.0, 0.0], 1, false) {
        assert_eq!(at32(&made.code, [1.0, 0.0, 0.0], 0.0), at32(&sel, [1.0, 0.0, 0.0], 0.0));
    }

    // 5. f32 underflow and intermediate overflow must prevent folding floor.
    let under = lowered("(floor (* (* x 1e-25) 1e-25))");
    assert!(collapse(&under, &root(&under), [-0.5, 0.0, 0.0], [-0.5, 0.0, 0.0], 1, false).is_none());
    let over = lowered("(floor (/ (* x 1e38) 1e38))");
    assert!(collapse(&over, &root(&over), [4.25, 0.0, 0.0], [4.25, 0.0, 0.0], 1, false).is_none());

    // 6. Real seam jumps (2^-41 and 2^-48) must not be certified with a finite mirror slope.
    for shift in [41u32, 48u32] {
        let jump_pitch = 2.0 + 1.0 / (1u64 << shift) as f64;
        let jump = lowered(&format!("(abs (- x (* {jump_pitch:.17} (floor (/ (+ x 1) 2)))))"));
        let jump_prog = Program { code: jump.iter().map(|s| Node { op: s.op, a: s.a as usize, b: s.b as usize, c: s.c as usize, v: s.v }).collect() };
        assert!(!slope(&jump_prog, [0.8, 0.0, 0.0], [1.2, 1.0, 1.0]).is_finite(), "2^-{shift} jump certified");
    }

    // 7. Intermediate overflow in affine angle must not trigger polar rotation rewrite.
    let ovf = lowered("(+ (* (len2 x y) (sin (/ (* (atan2 y x) 1e308) 1e308))) (floor (/ x 10)))");
    if let Some(made) = collapse(&ovf, &root(&ovf), [-1.5, 0.5, -1.0], [-0.5, 1.5, 1.0], 4, false) {
        agree(&ovf, &made.code, &[[-1.0, 1.0, 0.0]], 1e-12, "angle overflow");
    }

    // 8. Polar seam proof must not treat emax (op 23) as even or accept large accumulated error.
    let emax_code = vec![
        Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 },   // 0: x
        Step { op: 2, a: 0, b: 0, c: 0, v: 0.0 },   // 1: y
        Step { op: 3, a: 0, b: 0, c: 0, v: 0.0 },   // 2: z
        Step { op: 21, a: 1, b: 0, c: 0, v: 0.0 },  // 3: atan2(y, x)
        Step { op: 0, a: 0, b: 0, c: 0, v: 5e-13 }, // 4: 5e-13
        Step { op: 16, a: 3, b: 4, c: 0, v: 0.0 },  // 5: atan2 - 5e-13
        Step { op: 14, a: 5, b: 0, c: 0, v: 0.0 },  // 6: k = floor(...)
        Step { op: 0, a: 0, b: 0, c: 0, v: 0.5 },   // 7: 0.5
        Step { op: 15, a: 6, b: 7, c: 0, v: 0.0 },  // 8: k + 0.5
        Step { op: 23, a: 8, b: 2, c: 0, v: 0.0 },  // 9: emax(k + 0.5, z)
    ];
    if let Some(made) = collapse(&emax_code, &[9], [0.8, -0.1, 0.1], [1.2, 0.1, 0.4], 4, false) {
        agree(&emax_code, &made.code, &[[1.0, 2.5e-13, 0.25]], 1e-12, "polar emax");
    }
    let err_jump = lowered("(let ((w (+ (floor (- (atan2 y x) 5e-13)) 1))) (- (- (+ w 1e16) 1e16) w))");
    if let Some(made) = collapse(&err_jump, &root(&err_jump), [0.8, -0.1, 0.1], [1.2, 0.1, 0.4], 4, false) {
        agree(&err_jump, &made.code, &[[1.0, 2.5e-13, 0.25]], 1e-12, "polar cancellation jump");
    }

    // 9. Constant folding must not drop f32 rounding error before select.
    let cfold = vec![
        Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 },        // 0: x
        Step { op: 2, a: 0, b: 0, c: 0, v: 0.0 },        // 1: y
        Step { op: 21, a: 1, b: 0, c: 0, v: 0.0 },       // 2: atan2(y, x)
        Step { op: 0, a: 0, b: 0, c: 0, v: 1.25 },       // 3: 1.25
        Step { op: 15, a: 2, b: 3, c: 0, v: 0.0 },       // 4: atan2 + 1.25
        Step { op: 14, a: 4, b: 0, c: 0, v: 0.0 },       // 5: k = floor(...) = 1
        Step { op: 0, a: 0, b: 0, c: 0, v: 16777217.0 }, // 6: 16777217
        Step { op: 17, a: 5, b: 6, c: 0, v: 0.0 },       // 7: k * 16777217
        Step { op: 0, a: 0, b: 0, c: 0, v: 16777216.0 }, // 8: 16777216
        Step { op: 16, a: 7, b: 8, c: 0, v: 0.0 },       // 9: k*16777217 - 16777216 (1 in f64, 0 in f32)
        Step { op: 0, a: 0, b: 0, c: 0, v: 0.5 },        // 10: 0.5
        Step { op: 16, a: 9, b: 10, c: 0, v: 0.0 },      // 11: guard (+0.5 in f64, -0.5 in f32)
        Step { op: 0, a: 0, b: 0, c: 0, v: -1.0 },       // 12: -1
        Step { op: 0, a: 0, b: 0, c: 0, v: 1.0 },        // 13: +1
        Step { op: 24, a: 11, b: 12, c: 13, v: 0.0 },    // 14: select
    ];
    if let Some(made) = collapse(&cfold, &[14], [0.95, 0.2, -0.1], [1.05, 0.3, 0.1], 1, true) {
        assert_eq!(at32(&made.code, [1.0, 0.25, 0.0], 0.0), at32(&cfold, [1.0, 0.25, 0.0], 0.0));
    }

    // 10. emax underflow/overflow (including two-square FTZ and rounded overflow) and sqrt FTZ.
    let emax_uf = vec![
        Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 },
        Step { op: 2, a: 0, b: 0, c: 0, v: 0.0 },
        Step { op: 0, a: 0, b: 0, c: 0, v: 1e-25 },
        Step { op: 17, a: 0, b: 2, c: 0, v: 0.0 },
        Step { op: 17, a: 1, b: 2, c: 0, v: 0.0 },
        Step { op: 23, a: 3, b: 4, c: 0, v: 0.0 },
        Step { op: 0, a: 0, b: 0, c: 0, v: 1e25 },
        Step { op: 17, a: 6, b: 5, c: 0, v: 0.0 },
        Step { op: 14, a: 7, b: 0, c: 0, v: 0.0 },
    ];
    assert!(collapse(&emax_uf, &[8], [0.99, 0.99, 0.0], [1.01, 1.01, 0.0], 1, false).is_none());
    let (_, e_ftz) = bound(23, (I::point(0.875 * 2f64.powi(-63)), 0.0), (I::point(0.875 * 2f64.powi(-63)), 0.0));
    assert!(e_ftz >= (0.875 * 2f64.powi(-63)) * 2f64.sqrt(), "two-square FTZ error {e_ftz}");
    let (_, e_ovf) = bound(23, (I::point(f32::from_bits(0x5f3b59c8) as f64), 0.0), (I::point(f32::from_bits(0x5f2e7555) as f64), 0.0));
    assert!(!e_ovf.is_finite(), "rounded emax sum-of-squares overflow must be infinite");
    let sqrt_ftz = vec![
        Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 },
        Step { op: 0, a: 0, b: 0, c: 0, v: f32::MIN_POSITIVE as f64 },
        Step { op: 17, a: 0, b: 1, c: 0, v: 0.0 },
        Step { op: 7, a: 2, b: 0, c: 0, v: 0.0 },
        Step { op: 0, a: 0, b: 0, c: 0, v: 2e-20 },
        Step { op: 16, a: 3, b: 4, c: 0, v: 0.0 },
        Step { op: 0, a: 0, b: 0, c: 0, v: -1.0 },
        Step { op: 0, a: 0, b: 0, c: 0, v: 1.0 },
        Step { op: 24, a: 5, b: 6, c: 7, v: 0.0 },
        Step { op: 14, a: 8, b: 0, c: 0, v: 0.0 },
    ];
    assert!(collapse(&sqrt_ftz, &[9], [0.89, 0.0, 0.0], [0.91, 0.0, 0.0], 1, false).is_none());

    // 11. Near-f32-limit angle scaling and sub-TURN rotation offset must not erase floors.
    let near_ovf = lowered("(+ (* (len2 x y) (cos (/ (* (atan2 y x) 1.0831523502886225e38) 1.0831523502886225e38))) (floor (/ x 10)))");
    if let Some(made) = collapse(&near_ovf, &root(&near_ovf), [-1.1, 0.0, -0.1], [-0.9, 1e-7, 0.1], 4, false) {
        assert_eq!(at32(&made.code, [-1.0, 1e-8, 0.0], 0.0).is_finite(), at32(&near_ovf, [-1.0, 1e-8, 0.0], 0.0).is_finite());
    }
    let tiny_turn = lowered("(floor (* (len2 x y) (sin (- (atan2 y x) 5e-13))))");
    if let Some(made) = collapse(&tiny_turn, &root(&tiny_turn), [0.9, 2e-13, -0.1], [1.1, 3e-13, 0.1], 4, false) {
        agree(&tiny_turn, &made.code, &[[1.0, 2.5e-13, 0.0]], 1e-12, "tiny turn floor");
    }
}
