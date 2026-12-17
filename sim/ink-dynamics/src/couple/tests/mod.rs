mod blocks;
mod closure;

use super::{Balance, Basis, Line};
use crate::exact::Exact;

/// The balances' ties for a change of their needs, as floats: each one's part of every balance as written, and what
/// it reads of every line.
pub(super) fn ties(basis: &Basis, need: &[f64]) -> Vec<(Vec<f64>, Vec<f64>)> {
    let all = |some: &[(usize, Exact)], len: usize| (0..len).map(|i| some.iter().find(|x| x.0 == i).map_or(0.0, |x| x.1.float())).collect();
    let mut ties = Vec::new();
    let whole: Vec<_> = basis.rows.iter().map(|row| Exact::together(row)).collect();
    basis.ties(need, &whole, &mut |(tie, reads)| {
        ties.push((all(tie, basis.rows.len()), all(reads, basis.sigma.len())));
        true
    });
    ties
}

pub(super) fn tensions(eqs: &[Balance], lines: &[Line], line: &dyn Fn(usize) -> String) -> Result<(Vec<f64>, Vec<Option<usize>>), String> {
    super::tensions(&Basis::of(eqs, lines.len()), eqs, lines, line).map(|(x, mode, _)| (x, mode))
}

fn tension_slopes(eqs: &[Balance], lines: &[Line]) -> super::Slopes {
    let units: Vec<Vec<f64>> = (0..eqs.len()).map(|b| (0..eqs.len()).map(|c| f64::from(u8::from(b == c))).collect()).collect();
    super::tension_slopes(&Basis::of(eqs, lines.len()), eqs, lines, &units)
}

#[test]
fn tension_in_another_line_cannot_hide_a_push() {
    let eqs = [eq(vec![1.0, 0.0], 1e16), eq(vec![0.0, 1.0], -1.0)];
    let err = tensions(&eqs, &belt(0.0, false), &|l| format!("line {l}")).unwrap_err();
    assert!(err.contains("line 1 to push, by 1.000000 N"), "{err}");
}

/// A balance read through its whole reach by the line it reads most, its coefficients still over t.
pub(super) fn eq(row: Vec<f64>, need: f64) -> Balance {
    let reach = row.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    Balance { joint: "j".into(), row, need, noise: 0.0, reach, rate: Vec::new(), linked: true }
}

fn belt(t0: f64, held: bool) -> [Line; 2] {
    [Line { t0: Some(t0), length: 100.0, held, link: false }; 2]
}

#[test]
fn a_belts_spans_share_its_torque_as_installed() {
    let at = |need: f64, held: bool| tensions(&[eq(vec![10.0, -10.0], need)], &belt(40.0, held), &|l| format!("line {l}")).unwrap();
    let (t, mode) = at(500.0, false);
    assert!((t[0] - 65.0).abs() < 1e-9 && (t[1] - 15.0).abs() < 1e-9 && mode == [Some(0), Some(0)], "{t:?} {mode:?}");
    let (t, _) = at(-500.0, false);
    assert!((t[0] - 15.0).abs() < 1e-9 && (t[1] - 65.0).abs() < 1e-9, "{t:?}");
    let (t, _) = at(1000.0, false);
    assert!((t[0] - 100.0).abs() < 1e-9 && t[1].abs() < 1e-9, "{t:?}");
    let (t, _) = at(500.0, true);
    assert!((t[0] - 90.0).abs() < 1e-9 && (t[1] - 40.0).abs() < 1e-9, "{t:?}");
}

/// Two meshes in parallel, each two flanks pulling opposite ways about the balance: how they share is not found, but
/// every flank can pull (`pull_together`). Three cords in parallel have no such lift, pulling or asked to push, and a
/// balance the lines cannot meet is refused before how they share is asked.
#[test]
fn only_lines_that_can_all_pull_are_refused_for_how_they_share() {
    let shared = |eqs: &[Balance], n: usize| {
        let lines = vec![Line { t0: Some(0.0), length: 100.0, held: false, link: false }; n];
        let mut shared = false;
        let err = super::solve::tensions_in(&Basis::of(eqs, n), eqs, &lines, &|l| format!("line {l}"), &mut shared).expect_err("refused");
        (shared, err)
    };
    let (yes, why) = shared(&[eq(vec![10.0, -10.0, 10.0, -10.0], 500.0)], 4);
    assert!(yes && why.contains("undetermined"), "{why}");
    for need in [-10.0, 10.0] {
        let (yes, why) = shared(&[eq(vec![1.0, 1.0, 1.0], need)], 3);
        assert!(!yes && why.contains("undetermined"), "{need}: {why}");
    }
    let (yes, why) = shared(&[eq(vec![10.0, -10.0, 10.0, -10.0], 500.0), eq(vec![10.0, -10.0, 10.0, -10.0], 700.0)], 4);
    assert!(!yes && why.contains("not met"), "{why}");
}

#[test]
fn a_belts_slopes_are_read_exactly_at_any_pretension() {
    let at = |need: f64, t0: f64, held: bool| {
        let s = tension_slopes(&[eq(vec![10.0, -10.0], need)], &belt(t0, held));
        s.with(&s.lifts.iter().map(|l| l.active).collect::<Vec<_>>()).remove(0)
    };
    for t0 in [40.0, 1e6, 1e13, 1e15] {
        assert_eq!(at(500.0, t0, false), [0.05, -0.05], "{t0}");
    }
    let near = |s: Vec<f64>, want: [f64; 2]| assert!(s.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-15), "{s:?}");
    near(at(1000.0, 40.0, false), [0.1, 0.0]);
    near(at(500.0, 40.0, true), [0.1, 0.0]);
    near(at(-500.0, 1e15, true), [0.0, -0.1]);
}

#[test]
fn a_belt_of_no_length_takes_its_lift_by_its_slack() {
    let none = [Line { t0: Some(40.0), length: 0.0, held: false, link: false }; 2];
    let s = tension_slopes(&[eq(vec![10.0, -10.0], 500.0)], &none);
    let lift = &s.lifts[0];
    assert!(lift.candidates.iter().all(|c| c.0.is_finite() && c.1.iter().all(|d| d.is_finite())), "{:?}", lift.candidates);
    let slopes = s.with(&[lift.active]).remove(0);
    assert!(slopes.iter().all(|x| x.is_finite()), "{slopes:?}");
    let (t, _) = tensions(&[eq(vec![10.0, -10.0], 500.0)], &none, &|l| format!("line {l}")).unwrap();
    assert!((t[0] - 50.0).abs() < 1e-9 && t[1].abs() < 1e-9, "{t:?}");
}

#[test]
fn a_line_nothing_balances_and_a_balance_nothing_meets_are_refused() {
    let free = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 2];
    assert!(tensions(&[eq(vec![10.0, 0.0], 5.0)], &free, &|l| format!("line {l}")).unwrap_err().contains("line 1"));
    let e = tensions(&[eq(vec![10.0, -10.0], 500.0), eq(vec![10.0, -10.0], 700.0)], &free, &|l| format!("line {l}")).unwrap_err();
    assert!(e.contains("not met"), "{e}");
}

#[test]
fn a_balance_that_is_not_a_number_is_refused() {
    let free = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 2];
    for (row, need) in [(vec![f64::NAN, -1.0], 1.0), (vec![f64::INFINITY, -1.0], 1.0), (vec![1.0, -1.0], f64::NAN)] {
        let e = tensions(&[eq(row.clone(), need), eq(vec![0.0, 1.0], 0.0)], &free, &|l| format!("line {l}")).unwrap_err();
        assert!(e.contains("not a finite number"), "{row:?} {need}: {e}");
    }
    let noisy = Balance { noise: f64::NAN, ..eq(vec![10.0, -10.0], 500.0) };
    let e = tensions(&[noisy, eq(vec![10.0, -10.0], 700.0)], &free, &|l| format!("line {l}")).unwrap_err();
    assert!(e.contains("not a finite number"), "{e}");
}

#[test]
fn a_balance_of_any_finite_size_gives_its_tension_or_is_refused() {
    let one = [Line { t0: Some(50.0), length: 100.0, held: false, link: false }];
    let at = |row: f64, need: f64| tensions(&[eq(vec![row], need)], &one, &|l| format!("line {l}"));
    let pushes = at(1e200, -1e200).unwrap_err();
    assert!(pushes.contains("to push, by 1.000000 N"), "{pushes}");
    let (t, mode) = at(1e308, 1e308).unwrap();
    assert!((t[0] - 1.0).abs() < 1e-12 && mode == [None], "{t:?} {mode:?}");
    let (t, mode) = at(1e-200, 0.0).unwrap();
    assert!(t == [0.0] && mode == [None], "{t:?} {mode:?}");
    let (t, _) = at(1e-200, 1e-200).unwrap();
    assert!((t[0] - 1.0).abs() < 1e-12, "{t:?}");
    let e = at(1e-100, -1e250).unwrap_err();
    assert!(e.contains("not a finite number"), "{e}");
    let free = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 2];
    let e = tensions(&[eq(vec![10.0, -10.0], 500.0), eq(vec![10.0, -10.0], 700.0), eq(vec![0.0, 1e-100], 1e250)], &free, &|l| format!("line {l}")).unwrap_err();
    assert!(e.contains("not a finite number"), "{e}");
}

#[test]
fn a_line_not_a_finite_number_is_refused() {
    for (t0, length) in [(1e308, 100.0), (f64::INFINITY, 100.0), (f64::NAN, 100.0), (50.0, f64::NAN), (50.0, f64::INFINITY)] {
        let lines = [Line { t0: Some(t0), length, held: false, link: false }; 2];
        let e = tensions(&[eq(vec![10.0, -10.0], 500.0)], &lines, &|l| format!("line {l}")).unwrap_err();
        assert!(e.contains("not a finite number"), "{t0} {length}: {e}");
    }
    let long = [Line { t0: Some(50.0), length: 1e308, held: false, link: false }; 2];
    let (t, _) = tensions(&[eq(vec![10.0, -10.0], 500.0)], &long, &|l| format!("line {l}")).unwrap();
    assert!((t[0] - 75.0).abs() < 1e-9 && (t[1] - 25.0).abs() < 1e-9, "{t:?}");
    let short = [Line { t0: Some(50.0), length: 5e-324, held: false, link: false }; 2];
    let (t, _) = tensions(&[eq(vec![10.0, -10.0], 500.0)], &short, &|l| format!("line {l}")).unwrap();
    assert!((t[0] - 75.0).abs() < 1e-9 && (t[1] - 25.0).abs() < 1e-9, "{t:?}");
    let negative = [Line { t0: Some(50.0), length: -100.0, held: false, link: false }; 2];
    let e = tensions(&[eq(vec![10.0, -10.0], 500.0)], &negative, &|l| format!("line {l}")).unwrap_err();
    assert!(e.contains("not a finite number"), "{e}");
}

#[test]
fn balances_near_the_largest_float_that_contradict_are_not_met() {
    let lines = [Line { t0: Some(50.0), length: 100.0, held: false, link: false }; 2];
    let eqs = [eq(vec![1.0, -1.0], 1e308), eq(vec![1.0, -1.0], -1e308), eq(vec![0.5, 0.5], 1.25e308)];
    let e = tensions(&eqs, &lines, &|l| format!("line {l}")).unwrap_err();
    assert!(e.contains("not met"), "{e}");
}

#[test]
fn a_push_near_the_largest_float_is_refused() {
    let lines = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 4];
    let eqs = [
        eq(vec![0.5, -0.5, 0.0, 0.0], -0.55e308),
        eq(vec![0.5, -0.5, 0.0, 0.0], -0.55e308),
        eq(vec![1.0 / 6.0, 1.0 / 6.0, -2.0 / 6.0, 0.1 / 6.0], -0.45e308),
        eq(vec![1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0, 0.0], 0.85e308),
        eq(vec![0.0, 0.0, 0.0, 1.0], 0.0),
        eq(vec![0.0, 0.0, 0.0, 1.0], 0.0),
        eq(vec![0.0, 0.0, 0.0, 1.0], 0.0),
    ];
    let e = tensions(&eqs, &lines, &|l| format!("line {l}")).unwrap_err();
    assert!(e.contains("line 0 to push"), "{e}");
}

/// Balances that leave the two belts' tension free pass a ten-millionth of it through a link (their exact free tension
/// is along [1, 1, 1e-7]). The pretension's sets drop so small a share, and the link's force read 0 beside belts pulling
/// 40 N, the second balance unmet. A link in any share of what is free is not fixed; a belt there is not installed.
#[test]
fn a_small_share_of_a_free_tension_is_neither_a_links_force_nor_dropped() {
    let eqs = [eq(vec![1.0, -1.0, 0.0], 0.0), eq(vec![0.0, 1e-7, -1.0], 0.0)];
    let span = Line { t0: Some(40.0), length: 100.0, held: false, link: false };
    let linked = [span, span, Line { t0: Some(0.0), length: 1.0, held: false, link: true }];
    let err = tensions(&eqs, &linked, &|l| format!("line {l}")).unwrap_err();
    assert!(err.contains("do not fix the force of line 2"), "{err}");
    assert!(super::undetermined(&Basis::of(&eqs, 3), &linked, &|l| format!("line {l}")).is_some_and(|(free, _)| free == [2]));
    let err = tensions(&eqs, &[span; 3], &|l| format!("line {l}")).unwrap_err();
    assert!(err.contains("not met once the tensions its couplings leave free are installed"), "{err}");
    // A link the free tension does not reach is fixed, and the belts beside it installed.
    let apart = [eq(vec![1.0, -1.0, 0.0], 0.0), eq(vec![0.0, 0.0, -1.0], 3.0)];
    let (t, mode) = tensions(&apart, &linked, &|l| format!("line {l}")).unwrap();
    assert!((t[0] - 40.0).abs() < 1e-9 && (t[1] - 40.0).abs() < 1e-9 && (t[2] + 3.0).abs() < 1e-9 && mode == [Some(0), Some(0), None], "{t:?} {mode:?}");
}

#[test]
fn an_independent_line_encloses_half_the_smallest_subnormal() {
    let basis = Basis::of(&[eq(vec![2.0], 0.0)], 1);
    let line = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }];
    let bound = super::tension_move(&basis, &line, &[f64::from_bits(1)]).most(0);
    assert!(bound > 0.0, "half the smallest subnormal is positive, bounded by {bound}");
}

/// The first line's tension per unit of the first balance is b / (b - a) here, -1.86e-9: its terms, each near 1, cancel
/// to it, and the solve reads their sum a ten-thousandth off (a fifth short, solved through the balances' squares). What
/// a balance's rounding and a change of its need move the line by
/// is held to the terms' own rounding, which holds the exact response; a share of what is left of them does not.
#[test]
fn a_response_its_terms_cancel_to_is_read_to_their_rounding() {
    let (a, b) = (2f64.powi(-10), 2f64.powi(-39));
    let exact = (b / (b - a)).abs();
    assert!((exact - 1.862645e-9).abs() < 1e-14, "{exact}");
    let noisy = |row: Vec<f64>, noise: f64| Balance { noise, ..eq(row, 0.0) };
    let eqs = [noisy(vec![1.0, 0.0, 1.0], 1.0), noisy(vec![1.0, 1.0, 1.0], 0.0), noisy(vec![1.0 + a, 1.0, 1.0 + b], 0.0)];
    let lines = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 3];
    let basis = Basis::of(&eqs, 3);
    let noise = basis.noise(&eqs)[0];
    let moved = super::tension_move(&basis, &lines, &[1.0, 0.0, 0.0]);
    assert!((moved.dx[0].abs() - exact).abs() > 1e-8 * moved.dx[0].abs(), "a hundred-millionth of the sum does not hold it: {} against {exact}", moved.dx[0]);
    assert!(noise >= exact && noise < 1e-4, "a unit of the first balance's rounding moves line 0 by {exact}, read as at most {noise}");
    assert!(moved.most(0) >= exact && moved.most(0) < 1e-4, "a unit of the first balance's need moves line 0 by {exact}, read as at most {}", moved.most(0));
    // The other lines' responses, which do not cancel, are held too: (A^-1)[1][0] = (a - b) / (b - a) = -1, [2][0] = -a / (b - a).
    for (l, want) in [(1, 1.0), (2, a / (a - b))] {
        assert!((moved.dx[l].abs() - want).abs() <= moved.off[l] && moved.off[l] < 1e-4 * want, "line {l}: {} within {} of {want}", moved.dx[l], moved.off[l]);
    }
}

/// Balances that barely tell two one-way lines apart (rows [1, 1] and [1, 1 + 2^-14]) with loads whose exact tensions are
/// [1, -2^-17] N: the second line must push. Solved through the balances' squares its tension was read to 3e-5 N there,
/// which was no leave to push; solved from the balances it is read to 1e-8 N, and the push is refused past the terms'
/// reading, as where the balances fix the lines well.
#[test]
fn a_push_is_refused_however_loosely_the_balances_fix_it() {
    let (e, push) = (2f64.powi(-14), 2f64.powi(-17));
    let eqs = [eq(vec![1.0, 1.0], 1.0 - push), eq(vec![1.0, 1.0 + e], 1.0 - push * (1.0 + e))];
    let basis = Basis::of(&eqs, 2);
    let solved = basis.least(&basis.scaled(&[eqs[0].need, eqs[1].need]));
    assert!((solved.x[1] + push).abs() < 0.2 * push && (solved.x[1] + push).abs() <= solved.rounding[1], "{:?} read to {:?}", solved.x, solved.rounding);
    let err = tensions(&eqs, &belt(0.0, false), &|l| format!("line {l}")).unwrap_err();
    assert!(err.contains("line 1 to push, by 0.0000"), "{err}");
    // A link there pushes as it pulls, its force read to the solve's rounding.
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 2];
    let (t, _, scale) = super::tensions(&basis, &eqs, &links, &|l| format!("line {l}")).unwrap();
    assert!((t[1] + push).abs() < 0.2 * push && (t[1] + push).abs() <= scale[1] * 1e-8, "{t:?} {scale:?}");
}

/// Balances [1, -1, 0] and [1, -1 - d e, d] (d = 2^-14, e = 1e-7), the third line a link: what they leave free is along
/// [1, 1, e] exactly, the link in 7.1e-8 of it. The second balance fixes its direction 3e-5 as well as the first, and an
/// allowance grown by that (3.1e-5, the solve's rounding through A^T A) read the link's share as none: fixed, at 0 N
/// beside belts pulling 40 N. Loose balances prove nothing about a share: the link is not fixed.
#[test]
fn a_link_in_a_small_share_of_a_free_tension_is_not_fixed_however_loose_the_balances() {
    let (d, e) = (2f64.powi(-14), 1e-7);
    let eqs = [eq(vec![1.0, -1.0, 0.0], 0.0), eq(vec![1.0, -1.0 - d * e, d], 0.0)];
    let span = Line { t0: Some(40.0), length: 100.0, held: false, link: false };
    let linked = [span, span, Line { t0: Some(0.0), length: 1.0, held: false, link: true }];
    let basis = Basis::of(&eqs, 3);
    assert_eq!((basis.kept(), basis.free), (2, 1), "{:?}", basis.sigma);
    let share = e / (2.0 + e * e).sqrt();
    assert!((basis.loose[2] - share).abs() < 1e-3 * share, "the link's share of the free tension, {share}: {}", basis.loose[2]);
    assert!(super::undetermined(&basis, &linked, &|l| format!("line {l}")).is_some_and(|(free, _)| free == [2]));
    let err = tensions(&eqs, &linked, &|l| format!("line {l}")).unwrap_err();
    assert!(err.contains("do not fix the force of line 2"), "{err}");
    // A belt there is reached by the pretension through that share, which no set installs: not read as slack.
    let err = tensions(&eqs, &[span; 3], &|l| format!("line {l}")).unwrap_err();
    assert!(err.contains("reaches line 2 through a share of it under a millionth"), "{err}");
    // The link out of the free tension altogether (e = 0) is fixed, as loosely as the balances fix it.
    let fixed = [eq(vec![1.0, -1.0, 0.0], 0.0), eq(vec![1.0, -1.0, d], 3.0 * d)];
    let (t, mode) = tensions(&fixed, &linked, &|l| format!("line {l}")).unwrap();
    assert!((t[0] - 40.0).abs() < 1e-9 && (t[1] - 40.0).abs() < 1e-9 && (t[2] - 3.0).abs() < 1e-9 && mode == [Some(0), Some(0), None], "{t:?} {mode:?}");
}

/// Balances [1, 1] and [1, 1 + d] (d = 2^-14) with needs [0, -d]: the tensions are [1, -1] N exactly. Solved through
/// A^T A they came 9.7e-8 N off; from the balances themselves they are theirs to their own rounding, inside what the
/// solve says it reads them to.
#[test]
fn balances_that_barely_tell_two_lines_apart_are_solved_to_their_own_rounding() {
    let d = 2f64.powi(-14);
    let eqs = [eq(vec![1.0, 1.0], 0.0), eq(vec![1.0, 1.0 + d], -d)];
    let basis = Basis::of(&eqs, 2);
    let solved = basis.least(&basis.scaled(&[0.0, -d]));
    for (l, want) in [1.0, -1.0].into_iter().enumerate() {
        let off = (solved.x[l] - want).abs();
        assert!(off < 1e-10 && off <= solved.rounding[l] && solved.rounding[l] < 1e-7, "line {l}: {} against {want}, read to {}", solved.x[l], solved.rounding[l]);
    }
}

/// Balances [1, 2, -3, 3], [1 + d, 2, -3 - d, 3] and [1, 2, -3, 3 + 2 d], d = 2^-12: the third less the first is
/// 2 d x4 alone, so the fourth line is fixed outright, and what is free is along [1, 1, 1, 0] exactly. The balances fix
/// two directions through d of what they fix best, and the rotations find the free one to their rounding over that:
/// they leave the fourth line 2.9e-13 of it, past the 64 epsilon a share is none within. So a link there was refused as
/// not fixed, and a belt as reached by a pretension through a share too small to install. Read back from the
/// balances, what is free reaches the fourth line by nothing.
#[test]
fn a_line_the_balances_fix_outright_is_not_left_free_by_the_rounding_of_finding_what_is() {
    let d = 2f64.powi(-12);
    let rows = [[1.0, 2.0, -3.0, 3.0], [1.0 + d, 2.0, -3.0 - d, 3.0], [1.0, 2.0, -3.0, 3.0 + 2.0 * d]];
    let want = [40.0, 40.0, 40.0, 5.0];
    let eqs = rows.map(|r| eq(r.to_vec(), r.iter().zip(want).map(|(a, x)| a * x).sum()));
    let basis = Basis::of(&eqs, 4);
    assert_eq!((basis.kept(), basis.free), (3, 1), "{:?}", basis.sigma);
    let free = (0..4).find(|&k| !(basis.sigma[k] > basis.small)).unwrap();
    let found = basis.vecs[3][free].abs();
    assert!(found > 64.0 * f64::EPSILON && found < 1e-9, "the rotations leave line 3 this much of what is free: {found}");
    assert!(basis.loose[3] <= f64::EPSILON, "read back from the balances, line 3's share of what is free: {}", basis.loose[3]);
    for l in 0..3 {
        assert!((basis.loose[l] - 1.0 / 3f64.sqrt()).abs() < 1e-12, "line {l}'s share: {}", basis.loose[l]);
    }
    let span = Line { t0: Some(40.0), length: 100.0, held: false, link: false };
    let link = Line { t0: Some(0.0), length: 1.0, held: false, link: true };
    for lines in [[span, span, span, link], [span; 4]] {
        assert!(super::undetermined(&basis, &lines, &|l| format!("line {l}")).is_none());
        let (t, mode) = tensions(&eqs, &lines, &|l| format!("line {l}")).unwrap_or_else(|e| panic!("{e}"));
        assert!(t.iter().zip(want).all(|(t, x)| (t - x).abs() < 1e-8) && mode == [Some(0), Some(0), Some(0), None], "{t:?} {mode:?}");
    }
    // A share that is there is there, however small: [1, 1e-12] leaves its first line 1e-12 of what is free.
    let barely = [eq(vec![1.0, 1e-12], 0.0)];
    let basis = Basis::of(&barely, 2);
    assert!((basis.loose[0] - 1e-12).abs() < 1e-24, "{}", basis.loose[0]);
    assert!(super::undetermined(&basis, &[link, span], &|l| format!("line {l}")).is_some_and(|(free, _)| free == [0]));
    let err = tensions(&barely, &[span, span], &|l| format!("line {l}")).unwrap_err();
    assert!(err.contains("line there through a share of it under a millionth"), "{err}");
}

/// A robot's climber at rest, as its CAD places it: a motor's 8T pinion on a shaft coupling (its two torque lines),
/// two gear stages (two flanks each) and a chain loop round two shafts, clamped to the carriage it holds up (72.9 N),
/// in three spans. The pinion's two flanks act 5.1107364 and 5.1107359 mm from its axis, so the mesh's free preload
/// turns the pinion by 1e-7 of itself, which the coupling's two torque lines take apart: its free direction reaches
/// them by 1.8e-7 of their own set's share, under the millionth a set keeps its lines by. Lifted on its own lines
/// alone, the pinion's balance was left 2e-6 N mm unmet and the motor's effort refused; with those shares installed
/// and the sets lifted again for them, every balance is met to its rounding and no line pushes.
#[test]
fn a_free_tension_reaching_another_sets_lines_by_under_a_millionth_is_installed_with_them() {
    let row = |r: [f64; 9], need: f64, noise: f64, reach: f64| Balance { noise, reach, linked: false, ..eq(r.to_vec(), need) };
    let eqs = [
        row([0.0, 0.0, 0.0, 0.0, -0.9999999999619202, 0.9999999999617746, 0.0, 0.0, 0.0], 72.88393934169521, 7.288393934169523e-8, 1.0),
        row(
            [0.0, 0.0, -51.70164754207448, 51.70164741146425, 22.233945000846365, 0.0, -22.233946000855106, 0.0, 0.0],
            -0.05035229347348036,
            1.8450113383140453e-6,
            473.4918124445585,
        ),
        row([0.0, 0.0, 0.0, 0.0, 0.0, -22.233945000846365, 22.233946000855102, 0.0, 0.0], 0.0, 5.152154204723049e-7, 443.50138589666886),
        row(
            [-5.110736440496864, 5.1107359439811315, 0.0, 0.0, 0.0, 0.0, 0.0, 0.9999999999999997, -0.9999999999999997],
            -6.114376151182131e-17,
            5.21517199153116e-8,
            36.4277401255118,
        ),
        row([-29.386734492840045, 29.38673452257443, -8.616941379638575, 8.616941681615739, 0.0, 0.0, 0.0, 0.0, 0.0], 0.0, 4.725916608949117e-7, 30.474047058584823),
    ];
    let lengths = [1.0, 1.0, 1.0, 1.0, 52.366577001994116, 290.8402230111175, 343.2068000131116, 1.0, 1.0];
    let lines = lengths.map(|length| Line { t0: Some(0.0), length, held: false, link: false });
    let basis = Basis::of(&eqs, 9);
    assert_eq!((basis.free, basis.modes.len()), (4, 4), "{:?}", basis.modes);
    let set_of = |l: usize| basis.modes.iter().position(|ls| ls.iter().any(|x| x.0 == l)).unwrap();
    let pinion = set_of(0);
    let reach: Vec<f64> = basis.spill[pinion].iter().filter(|x| x.0 >= 7).map(|x| x.1.abs()).collect();
    assert!(reach.len() == 2 && reach.iter().all(|r| *r > 1e-7 && *r < 1e-6 * 0.7), "the preload's share of the coupling's lines: {:?}", basis.spill[pinion]);
    let mut shared = false;
    assert!(basis.has_spill(), "basis carries sub-millionth cross-set shares");
    let (t, mode, _) = super::solve::tensions_in(&basis, &eqs, &lines, &|l| format!("line {l}"), &mut shared).unwrap_or_else(|e| panic!("{e}"));
    assert!(!shared);
    for (e, q) in eqs.iter().enumerate() {
        let got: f64 = q.row.iter().zip(&t).map(|(a, x)| a * x).sum();
        let size = q.need.abs() + q.row.iter().zip(&t).map(|(a, x)| (a * x).abs()).sum::<f64>();
        assert!((got - q.need).abs() <= 1e-12 * size, "balance {e}: {got} against {}, of {size}", q.need);
    }
    assert!(t.iter().all(|&x| x > -1e-20) && mode.iter().all(Option::is_some), "{t:?} {mode:?}");
    // The carriage hangs from the span from the idlers, the span from the driven sprockets slack; the motor holds it
    // through one flank of each mesh and one torque line of the coupling, the others slack.
    let pulls = |l: usize| t[l] > 1.0;
    assert!((t[5] - 72.883939).abs() < 1e-5 && t[4].abs() < 1e-20 && (t[6] - t[5]).abs() < 1e-4, "{t:?}");
    assert!(pulls(0) != pulls(1) && pulls(2) != pulls(3) && pulls(7) != pulls(8) && [1, 2, 8].iter().all(|&l| t[l] < 1e-6), "{t:?}");
    // A change of the needs moves the coupling's lines by the preload's share of them too, and bounds the actual
    // change in tensions across both sets regardless of load size.
    let need = [1.0, 0.0, 0.0, 0.0, 0.0];
    let moved = super::tension_move(&basis, &lines, &need);
    assert_eq!(moved.lifts[pinion].1.iter().filter(|x| x.0 >= 7).count(), 2, "{:?}", moved.lifts[pinion]);
    let eqs2: Vec<Balance> = eqs.iter().zip(need).map(|(q, d)| Balance { need: q.need + d, ..q.clone() }).collect();
    let (t2, _, _) = super::tensions(&basis, &eqs2, &lines, &|l| format!("line {l}")).unwrap();
    let mut bound: Vec<f64> = (0..9).map(|l| moved.most(l)).collect();
    for (lift, ls) in &moved.lifts {
        for &(l, c) in ls {
            bound[l] = ink_core::interval::add_up(bound[l], crate::model::times_up(*lift, c.abs()));
        }
    }
    for l in 0..9 {
        assert!((t2[l] - t[l]).abs() <= bound[l], "line {l}: actual {} > bound {}", (t2[l] - t[l]).abs(), bound[l]);
    }
}

/// Two physically decoupled belt loops sharing a carriage (CoreXY `alongy` translated 3 m from the origin):
/// world-coordinate cancellation perturbs pulley lever arms by ~1.4e-13 mm (~2.2e-14 relative), producing a
/// ~1.46e-14 cross-set nullspace component (barely above `LOOSE = 64 * EPSILON`, well below `FLOAT`). That
/// rounding artifact must not trigger `has_spill()` and refuse lossy couplings, while a real 1e-10 cross-set
/// offset still does.
#[test]
fn coordinate_rounding_on_translated_two_belt_corexy_does_not_trip_spill() {
    let row = |pairs: &[(usize, f64)]| {
        let mut r = vec![0.0; 12];
        for &(i, v) in pairs {
            r[i] = v;
        }
        Balance { noise: 2e-7, reach: 300.0, linked: false, ..eq(r, 0.0) }
    };
    let eqs = [
        row(&[(1, 1.0), (4, -1.0), (7, 1.0), (10, -1.0)]),
        row(&[(0, -1.0), (5, 1.0), (6, 1.0), (11, -1.0)]),
        row(&[(0, 6.366197723675668), (1, -6.3661977236758105)]),
        row(&[(2, 6.366197723675668), (3, -6.3661977236758105)]),
        row(&[(3, 6.3661977236758105), (4, -6.3661977236758105)]),
        row(&[(4, -6.376000000000005), (5, 6.376000000000204)]),
        row(&[(6, -6.366197723675668), (7, 6.3661977236758105)]),
        row(&[(8, -6.366197723675668), (9, 6.3661977236758105)]),
        row(&[(9, -6.3661977236758105), (10, 6.3661977236758105)]),
        row(&[(10, 6.376000000000005), (11, -6.376000000000204)]),
    ];
    let lines = [Line { t0: Some(66.723), length: 200.0, held: false, link: false }; 12];
    let basis = Basis::of(&eqs, 12);
    assert_eq!((basis.free, basis.modes.len()), (2, 2));
    assert!(!basis.has_spill(), "coordinate-cancellation noise should not trigger spill: {:?}", basis.spill);
    let (t, mode, _) = super::tensions(&basis, &eqs, &lines, &|l| format!("l{l}")).unwrap();
    assert!(mode.iter().all(Option::is_some));
    assert!(t.iter().all(|&x| (x - 66.723).abs() < 1e-6), "{t:?}");

    // A genuine 1e-10 cross-set offset (well above FLOAT) still triggers `has_spill()`.
    let real_spill = [
        Balance { noise: 1e-12, reach: 1.0, linked: false, ..eq(vec![-5.0, 5.0 - 5e-10, 1.0, -1.0], 0.0) },
        Balance { noise: 1e-12, reach: 1.0, linked: false, ..eq(vec![1.0, -1.0, 0.0, 0.0], 0.0) },
    ];
    let basis_real = Basis::of(&real_spill, 4);
    assert!(basis_real.has_spill(), "real 1e-10 cross-set share must still be carried as spill");
}

#[test]
fn spill_solver_is_load_independent_and_enforces_held_pretension_and_outward_bounds() {
    // 1. Two-set spill system (4 lines, 2 balances, free = 2): mode 0 spills 2.5e-7 onto mode 1.
    // A tiny load change must not cause a discontinuous jump from single-set to spill.
    let eqs_a = [
        Balance { noise: 1e-9, reach: 1.0, linked: false, ..eq(vec![-5.0, 5.0 - 5e-7, 1.0, -1.0], 0.0) },
        Balance { noise: 1e-9, reach: 1.0, linked: false, ..eq(vec![1.0, -1.0, 0.0, 0.0], 0.0) },
    ];
    let lines_2 = [
        Line { t0: Some(10.0), length: 1.0, held: true, link: false },
        Line { t0: Some(10.0), length: 1.0, held: true, link: false },
        Line { t0: Some(1.0), length: 1.0, held: true, link: false },
        Line { t0: Some(1.0), length: 1.0, held: true, link: false },
    ];
    let basis_2 = Basis::of(&eqs_a, 4);
    assert!(basis_2.has_spill(), "{:?}", basis_2.spill);
    let (t_a, _, _) = super::tensions(&basis_2, &eqs_a, &lines_2, &|l| format!("l{l}")).unwrap();
    let dneed = [2e-6, 0.0];
    let eqs_b = [Balance { need: eqs_a[0].need + dneed[0], ..eqs_a[0].clone() }, Balance { need: eqs_a[1].need + dneed[1], ..eqs_a[1].clone() }];
    let (t_b, _, _) = super::tensions(&basis_2, &eqs_b, &lines_2, &|l| format!("l{l}")).unwrap();
    let moved = super::tension_move(&basis_2, &lines_2, &dneed);
    let mut bound: Vec<f64> = (0..4).map(|l| moved.most(l)).collect();
    for (lift, ls) in &moved.lifts {
        for &(l, c) in ls {
            bound[l] = ink_core::interval::add_up(bound[l], crate::model::times_up(*lift, c.abs()));
        }
    }
    for l in 0..4 {
        assert!(t_a[l] >= lines_2[l].t0.unwrap() - 1e-6, "held floor violated on line {l}: {}", t_a[l]);
        assert!(t_b[l] >= lines_2[l].t0.unwrap() - 1e-6, "held floor violated on line {l}: {}", t_b[l]);
        assert!((t_b[l] - t_a[l]).abs() <= bound[l], "line {l}: actual {} > bound {}", (t_b[l] - t_a[l]).abs(), bound[l]);
    }

    // 2. Four-set held spill chain where later sets spill onto earlier sets (3 -> 2 -> 1 -> 0):
    // every held line must stay at or above its t0 within pull, or be refused.
    let eqs_4 = [
        Balance { noise: 1e-5, reach: 1.0, linked: false, ..eq(vec![1.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], 0.0) },
        Balance { noise: 1e-5, reach: 1.0, linked: false, ..eq(vec![1.0, -1.0, -1.0, 1.0 - 6e-8, 0.0, 0.0, 0.0, 0.0], 0.0) },
        Balance { noise: 1e-5, reach: 1.0, linked: false, ..eq(vec![0.0, 0.0, 1.0, -1.0, -1.0, 1.0 - 6e-8, 0.0, 0.0], 0.0) },
        Balance { noise: 1e-5, reach: 1.0, linked: false, ..eq(vec![0.0, 0.0, 0.0, 0.0, 1.0, -1.0, -1.0, 1.0 - 6e-8], 1e12) },
    ];
    let lines_4 = [
        Line { t0: Some(1.0), length: 1.0, held: true, link: false },
        Line { t0: Some(1.0), length: 1.0, held: true, link: false },
        Line { t0: Some(1.0), length: 1.0, held: true, link: false },
        Line { t0: Some(1.0), length: 1.0, held: true, link: false },
        Line { t0: Some(1.0), length: 1.0, held: true, link: false },
        Line { t0: Some(1.0), length: 1.0, held: true, link: false },
        Line { t0: Some(1.0), length: 1.0, held: true, link: false },
        Line { t0: Some(1.0), length: 1.0, held: true, link: false },
    ];
    let basis_4 = Basis::of(&eqs_4, 8);
    assert!(basis_4.has_spill(), "{:?}", basis_4.spill);
    if let Ok((t4, _, _)) = super::tensions(&basis_4, &eqs_4, &lines_4, &|l| format!("l{l}")) {
        for l in 0..8 {
            assert!(t4[l] >= lines_4[l].t0.unwrap() - 1e-7 * t4[l].abs().max(1.0), "line {l}: {} below held floor", t4[l]);
        }
    }

    // 3. Outward-rounded line_move: |dx| = 0.5, off = 2^-54, |c| = 0.5 -> must exceed 1.0 (not round down to 1.0).
    let eqs_1 = [eq(vec![1.0, -1.0], 0.0)];
    let lines_1 = [Line { t0: Some(1.0), length: 1.0, held: true, link: false }, Line { t0: Some(1.0), length: 1.0, held: true, link: false }];
    let mut basis_1 = Basis::of(&eqs_1, 2);
    basis_1.modes = vec![vec![(0, 0.5), (1, 0.5)]];
    let moved_1 = super::tension_move(&basis_1, &lines_1, &[1.0]);
    let exact_lb = ink_core::interval::div_o(ink_core::interval::I::point(ink_core::interval::add_up(moved_1.dx[0].abs(), moved_1.off[0])), ink_core::interval::I::point(0.5)).hi;
    assert!(moved_1.lifts[0].0 >= exact_lb, "lift {} < outward bound {}", moved_1.lifts[0].0, exact_lb);

    // 4. Locked-set extreme length ratio (2^-60 vs 2^1023) with t0 = 2^1023 on the short line:
    // weight normalization rounds to 0, so exact post-sweep verification must refuse the zero-tension solution.
    let lines_extreme = [
        Line { t0: Some(2.0f64.powi(1023)), length: 2.0f64.powi(-60), held: false, link: false },
        Line { t0: Some(0.0), length: 2.0f64.powi(1023), held: false, link: false },
        Line { t0: Some(0.0), length: 1.0, held: false, link: false },
        Line { t0: Some(0.0), length: 1.0, held: false, link: false },
    ];
    assert!(super::tensions(&basis_2, &eqs_a, &lines_extreme, &|l| format!("l{l}")).is_err(), "locked set with underflowed short-line weight must not accept zero tensions");

    // 5. Subnormal dneed (smallest positive f64) on coupled rows: scaling must not underflow the bound to 0,
    // including when Jacobi stops below its cutoff and leaves a coupled column entry at 0.
    let lines_zero = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 4];
    let tiny = super::tension_move(&basis_2, &lines_zero, &[f64::from_bits(1), 0.0]);
    assert!(tiny.off.iter().all(|&o| o > 0.0), "subnormal dneed must keep nonzero off bound on every line: {:?}", tiny.off);
    assert!(tiny.lifts.iter().all(|&(l, _)| l > 0.0), "subnormal dneed must keep nonzero lift bound on every set: {:?}", tiny.lifts);

    let eqs_tiny_off = [eq(vec![2.0, 2.0f64.powi(-54)], 0.0), eq(vec![0.0, 2.0], 0.0)];
    let lines_tiny_off = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 2];
    let basis_tiny_off = Basis::of(&eqs_tiny_off, 2);
    let moved_tiny_off = super::tension_move(&basis_tiny_off, &lines_tiny_off, &[0.0, f64::from_bits(1)]);
    assert!(moved_tiny_off.most(0) > 0.0 && moved_tiny_off.most(1) > 0.0, "every coupled line must keep a positive bound: dx={:?} off={:?}", moved_tiny_off.dx, moved_tiny_off.off);

    // 6. Unrotated Jacobi coupling landing in a weaker retained direction: exact move on line 2 is -2^-40.
    let eqs_weak = [eq(vec![1.0, 0.0, 0.0], 0.0), eq(vec![2.0f64.powi(-54), 1.0, 2.0f64.powi(-14)], 0.0), eq(vec![-2.0f64.powi(-54), 1.0, -2.0f64.powi(-14)], 0.0)];
    let lines_weak = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 3];
    let basis_weak = Basis::of(&eqs_weak, 3);
    let moved_weak = super::tension_move(&basis_weak, &lines_weak, &[1.0, 0.0, 0.0]);
    assert!(moved_weak.most(2) >= 2.0f64.powi(-40), "weak-direction amplification must be covered: most(2)={}", moved_weak.most(2));

    // 7. Cancelling dot product in Jacobi (2^15 repeats of 8 rows, s = 2^-40): exact move on line 1 is -s/2.
    // The certified normal-equation residual bound must cover |x[1]| = s/2 even when Jacobi skips rotation.
    let s = 2.0f64.powi(-40);
    let x_true = [1.0, -0.5 * s, -1.0 + 0.5 * s, 0.0];
    let mut eqs_cancel = Vec::with_capacity(8 * (1 << 15));
    let mut dneed_cancel = Vec::with_capacity(8 * (1 << 15));
    let mut push = |r: [f64; 4]| {
        let dn: f64 = r.iter().zip(x_true).map(|(a, b)| a * b).sum();
        eqs_cancel.push(eq(r.to_vec(), 0.0));
        dneed_cancel.push(dn);
    };
    for _ in 0..(1 << 15) {
        push([1.0, 1.0, 1.0, 1.0]);
    }
    for _ in 0..(1 << 15) {
        push([s, 1.0, 0.0, 0.0]);
    }
    for _ in 0..(1 << 15) {
        push([1.0, 1.0, -1.0, -1.0]);
        push([1.0, -1.0, -1.0, 1.0]);
    }
    for _ in 0..(1 << 15) {
        push([1.0, -1.0, 1.0, -1.0]);
    }
    for _ in 0..(1 << 15) {
        push([1.0, 0.0, 0.0, 0.0]);
        push([0.0, 0.0, 1.0, 0.0]);
        push([0.0, 0.0, 0.0, 1.0]);
    }
    let lines_cancel = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 4];
    let basis_cancel = Basis::of(&eqs_cancel, 4);
    let moved_cancel = super::tension_move(&basis_cancel, &lines_cancel, &dneed_cancel);
    assert!(moved_cancel.most(1) >= 0.5 * s, "cancelling Jacobi dot product must be covered: most(1)={} < {}", moved_cancel.most(1), 0.5 * s);

    // 8. Kept-span angle error when free > 0: 4 copies of [1, 2^-52] with unit needs.
    // Exact least-norm move is (1, s)/(1 + s^2), whose second entry must be covered even though residual in span(V_K) is 0.
    let s52 = 2.0f64.powi(-52);
    let eqs_span = [eq(vec![1.0, s52], 0.0), eq(vec![1.0, s52], 0.0), eq(vec![1.0, s52], 0.0), eq(vec![1.0, s52], 0.0)];
    let lines_span = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 2];
    let basis_span = Basis::of(&eqs_span, 2);
    let moved_span = super::tension_move(&basis_span, &lines_span, &[1.0, 1.0, 1.0, 1.0]);
    assert!(moved_span.most(1) >= s52 / (1.0 + s52 * s52), "kept-span tilt must be covered: most(1)={}", moved_span.most(1));

    // 9. Overflow in dot product before division: must yield INFINITY, never NaN, in dx/off/most.
    let t_big = 3.0 * 2.0f64.powi(1022);
    let eqs_ov = [eq(vec![1.0, 1.0], 0.0), eq(vec![1.0, 1.0], 0.0), eq(vec![1.0, -1.0], 0.0), eq(vec![1.0, -1.0], 0.0)];
    let lines_ov = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 2];
    let basis_ov = Basis::of(&eqs_ov, 2);
    let moved_ov = super::tension_move(&basis_ov, &lines_ov, &[t_big; 4]);
    assert!(moved_ov.most(0).is_infinite() && moved_ov.most(1).is_infinite(), "overflow must give infinite bound, never NaN: dx={:?} off={:?}", moved_ov.dx, moved_ov.off);

    // 10. Discarded nonzero singular direction (exact rank 2 > kept rank 1):
    // rows [1, 2^-30] and [1, -2^-30] with needs [1 + 2^-42, 1 - 2^-42] have exact second move 2^-12.
    // Without a rank certificate (exact_rank == r), span_factor must fall back to INFINITY.
    let s30 = 2.0f64.powi(-30);
    let s42 = 2.0f64.powi(-42);
    let eqs_disc = [eq(vec![1.0, s30], 0.0), eq(vec![1.0, -s30], 0.0)];
    let lines_disc = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 2];
    let basis_disc = Basis::of(&eqs_disc, 2);
    let moved_disc = super::tension_move(&basis_disc, &lines_disc, &[1.0 + s42, 1.0 - s42]);
    assert!(moved_disc.most(1) >= 2.0f64.powi(-12), "discarded singular direction must not be underbounded: most(1)={}", moved_disc.most(1));
}

/// A balance reading its line through 1e-310: a unit of its need moves the line's tension by 1e310 N, past the largest
/// float. The solve's term and the rounding of summing it are both infinite, and a term within its summing's rounding
/// was read as cancelled to nothing: the slope came out 0, so a site reading the line through that coefficient saw a
/// tension that does not answer its balance at all. What is not finite is not none.
#[test]
fn a_tension_past_the_largest_float_is_not_read_as_none() {
    let one = [Line { t0: Some(0.0), length: 100.0, held: false, link: false }];
    let eqs = [eq(vec![1e-310], 0.0)];
    let basis = Basis::of(&eqs, 1);
    let solved = basis.least(&basis.scaled(&[1.0]));
    assert!(solved.x[0] == f64::INFINITY && solved.rounding[0] == f64::INFINITY, "{:?} read to {:?}", solved.x, solved.rounding);
    assert_eq!(tension_slopes(&eqs, &one).least, [[f64::INFINITY]]);
    assert_eq!(super::tension_move(&basis, &one, &[1.0]).most(0), f64::INFINITY);
    // Its tension where the need is none is none, and a slope that fits a float is read: 1e300 N a unit through 1e-300.
    assert_eq!(tensions(&eqs, &one, &|l| format!("line {l}")).unwrap().0, [0.0]);
    let slope = tension_slopes(&[eq(vec![1e-300], 0.0)], &one).least[0][0];
    assert!((slope / 1e300 - 1.0).abs() < 1e-12, "{slope}");
}

/// One balance [8e-309, -4e-309] over a belt's two spans, each held at its pretension: a unit of its need moves their
/// least-norm tensions by [1e308, -5e307] N, both finite. Holding the first span where it is lifts the pair by
/// 1e308 / 0.447 of what is free, past the largest float: the slopes with that lift are not numbers, and passed as
/// read while the least-norm ones alone were looked at.
#[test]
fn a_slope_past_the_largest_float_once_a_pretension_is_held_is_lost() {
    let slopes = tension_slopes(&[eq(vec![8e-309, -4e-309], 0.0)], &belt(40.0, true));
    let least = &slopes.least[0];
    assert!((least[0] / 1e308 - 1.0).abs() < 1e-9 && (least[1] / 5e307 + 1.0).abs() < 1e-9, "{least:?}");
    assert_eq!(slopes.lifts.len(), 1);
    assert!(slopes.lifts[0].candidates.iter().all(|c| c.0.is_finite()) && slopes.lifts[0].candidates[0].1 == [f64::NEG_INFINITY], "{:?}", slopes.lifts[0].candidates);
    assert!(slopes.with(&[0])[0].iter().all(|s| !s.is_finite()), "{:?}", slopes.with(&[0]));
    assert_eq!(slopes.lost(), Some(0));
    // A belt its balance reads through coefficients of ordinary size loses none, held or stretched.
    for held in [true, false] {
        assert_eq!(tension_slopes(&[eq(vec![10.0, -10.0], 0.0)], &belt(40.0, held)).lost(), None);
    }
    // A least-norm slope that is not finite is lost as it was.
    assert_eq!(tension_slopes(&[eq(vec![1e-310], 0.0)], &[Line { t0: Some(0.0), length: 100.0, held: false, link: false }]).lost(), Some(0));
}

#[test]
fn a_lift_that_is_not_a_number_is_refused() {
    let t0 = [0.0, 0.0, 0.0, 0.0, 1.7e308];
    let lines: Vec<Line> = t0.iter().map(|&t0| Line { t0: Some(t0), length: 1.0, held: false, link: false }).collect();
    let eqs =
        [eq(vec![1.0, -1.0, 0.0, 0.0, 0.0], 0.0), eq(vec![0.0, 1.0, -1.0, 0.0, 0.0], 0.0), eq(vec![0.0, 0.0, 1.0, -1.0, 0.0], 0.0), eq(vec![1.0, 0.0, 0.0, 0.0, -0.1], 0.52e308)];
    let e = tensions(&eqs, &lines, &|l| format!("line {l}")).unwrap_err();
    assert!(e.contains("not a finite number"), "{e}");
}
