use super::{eq, tensions, ties};
use crate::couple::{Balance, Basis, Line};
use crate::exact::Exact;

/// One link read by two balances that cannot both move: a change of the first's need alone leaves no tension meeting both,
/// and its least-squares share (half of it) is no move. A change of both alike is carried.
#[test]
fn a_change_the_lines_cannot_carry_has_no_move() {
    let eqs = [eq(vec![1.0], 5.0), eq(vec![-1.0], -5.0)];
    let link = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }];
    let basis = Basis::of(&eqs, 1);
    let (t, _) = tensions(&eqs, &link, &|l| format!("line {l}")).unwrap();
    assert!((t[0] - 5.0).abs() < 1e-12, "{t:?}");
    let alone = crate::couple::tension_move(&basis, &link, &[1.0, 0.0]);
    assert!((alone.dx[0] - 0.5).abs() < 1e-12 && !basis.carries(&[1.0, 0.0], &alone), "{:?}", alone.dx);
    let both = crate::couple::tension_move(&basis, &link, &[1.0, -1.0]);
    assert!((both.dx[0] - 1.0).abs() < 1e-12 && basis.carries(&[1.0, -1.0], &both), "{:?}", both.dx);
}

/// Balances [1, 1], [1, 1 + d] and [1, 1 + d] again (d = 2^-14), and a change of their needs by [1, 0, 0.01]: the two
/// alike are asked for different loads, so no tensions meet it, and its least-squares move leaves 0.005 over in each.
/// The move itself is read loosely there (the balances barely tell the lines apart), and held to that reading the
/// change passed as carried. What is left over is held to the rounding of forming it: nine orders under 0.005.
#[test]
fn a_change_no_tensions_meet_is_not_carried_however_loose_the_balances() {
    let d = 2f64.powi(-14);
    let eqs = [eq(vec![1.0, 1.0], 0.0), eq(vec![1.0, 1.0 + d], 0.0), eq(vec![1.0, 1.0 + d], 0.0)];
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 2];
    let basis = Basis::of(&eqs, 2);
    let split = crate::couple::tension_move(&basis, &links, &[1.0, 0.0, 0.01]);
    let over = |row: [f64; 2], need: f64| row[0] * split.dx[0] + row[1] * split.dx[1] - need;
    assert!((over([1.0, 1.0 + d], 0.0) - 0.005).abs() < 1e-6 && (over([1.0, 1.0 + d], 0.01) + 0.005).abs() < 1e-6, "{:?}", split.dx);
    assert!(split.off.iter().all(|off| *off > 1e-5), "the move is read loosely: {:?}", split.off);
    assert!(!basis.carries(&[1.0, 0.0, 0.01], &split), "two balances alike asked for 0 and 0.01");
    // One the lines carry: both alike moved alike. Its tensions, [-16383, 16384] N per unit, meet all three.
    let alike = crate::couple::tension_move(&basis, &links, &[1.0, 2.0, 2.0]);
    assert!((alike.dx[0] + 16383.0).abs() < 1e-4 && (alike.dx[1] - 16384.0).abs() < 1e-4 && basis.carries(&[1.0, 2.0, 2.0], &alike), "{:?}", alike.dx);
    // And one off by a millionth of it is not.
    let off = crate::couple::tension_move(&basis, &links, &[1.0, 2.0, 2.0 + 2e-6]);
    assert!(!basis.carries(&[1.0, 2.0, 2.0 + 2e-6], &off));
}

/// Balances [1, 1], [1, 1] and [1, 0], and a change of their needs by [7.5e307, 5.5e307, 1.65e308]: the two alike are
/// asked for different loads, so no tensions meet it. Its least-squares move, [1.65e308, -1e308], is finite, and the
/// sizes of its terms in a balance sum past the largest float: what was left over (1e307 in each of the two) was
/// within an allowance of infinity, and the change passed as carried. Read over its largest part it is not, and one
/// the lines do carry is, at any size.
#[test]
fn a_change_near_the_largest_float_that_no_tensions_meet_is_not_carried() {
    let eqs = [eq(vec![1.0, 1.0], 0.0), eq(vec![1.0, 1.0], 0.0), eq(vec![1.0, 0.0], 0.0)];
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 2];
    let basis = Basis::of(&eqs, 2);
    for size in [1e307, 1.0, 1e-300] {
        let split = [7.5, 5.5, 16.5].map(|x| x * size);
        let moved = crate::couple::tension_move(&basis, &links, &split);
        assert!(moved.dx.iter().all(|x| x.is_finite()) && (moved.dx[0] / size - 16.5).abs() < 1e-9 && (moved.dx[1] / size + 10.0).abs() < 1e-9, "{:?}", moved.dx);
        assert!(!basis.carries(&split, &moved), "two balances alike asked for 7.5 and 5.5, times {size}");
        let alike = [6.5, 6.5, 16.5].map(|x| x * size);
        assert!(basis.carries(&alike, &crate::couple::tension_move(&basis, &links, &alike)), "both asked for 6.5, times {size}");
    }
    // A move that is not finite carries nothing, and no change is carried by no move.
    let lost = crate::couple::Moved { dx: vec![f64::INFINITY, f64::NEG_INFINITY], off: vec![0.0; 2], lifts: Vec::new() };
    assert!(!basis.carries(&[1.0, 1.0, 1.0], &lost) && !basis.carries(&[f64::NAN, 1.0, 1.0], &crate::couple::tension_move(&basis, &links, &[1.0, 1.0, 1.0])));
    assert!(basis.carries(&[0.0; 3], &crate::couple::tension_move(&basis, &links, &[0.0; 3])));
}

/// Balances [1, 0], [0, 1] and [0, 1] moved by [1e300, 1e-30, 0]: the two alike are asked for 1e-30 and for nothing,
/// so no tensions meet it. Read over the change's largest part, 1e-30 was nothing, and it passed as carried. So too
/// where the first balance reads both lines ([1, 1]), whatever its need: the two alike are asked apart all the same.
/// Each size of a change is read on its own, and the two alike asked alike are carried at any size.
#[test]
fn a_need_far_under_another_is_still_one_no_tensions_may_meet() {
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 2];
    let carried = |rows: [[f64; 2]; 3], change: [f64; 3]| {
        let eqs = rows.map(|r| eq(r.to_vec(), 0.0));
        let basis = Basis::of(&eqs, 2);
        let moved = crate::couple::tension_move(&basis, &links, &change);
        assert!(moved.dx.iter().all(|x| x.is_finite()), "{:?}", moved.dx);
        basis.carries(&change, &moved)
    };
    let apart = [[1.0, 0.0], [0.0, 1.0], [0.0, 1.0]];
    assert!(!carried(apart, [1e300, 1e-30, 0.0]), "two balances alike asked for 1e-30 and 0, beside one asked for 1e300");
    assert!(carried(apart, [1e300, 1e-30, 1e-30]) && carried(apart, [1e300, 0.0, 0.0]) && carried(apart, [0.0, 1e-30, 1e-30]));
    let sharing = [[1.0, 1.0], [0.0, 1.0], [0.0, 1.0]];
    for big in [1e300, 1e100, 1.0, 1e-20] {
        assert!(!carried(sharing, [big, 1e-30, 0.0]), "two balances alike asked for 1e-30 and 0, beside one sharing their line asked for {big}");
        assert!(carried(sharing, [big, 1e-30, 1e-30]) && carried(sharing, [big, 0.0, 0.0]), "both asked alike beside {big}");
    }
    assert!(!carried([[1.0, 1.0], [1.0, 1.0], [1.0, 0.0]], [7.5e307, 5.5e307, 1.65e308]) && carried([[1.0, 1.0], [1.0, 1.0], [1.0, 0.0]], [6.5e307, 6.5e307, 1.65e308]));
    // Needs from the least float to the largest in one change, each read.
    assert!(carried(apart, [1.7e308, 5e-324, 5e-324]) && !carried(apart, [1.7e308, 5e-324, 0.0]));
    // Two balances that barely tell two lines apart keep one direction of them, and a need of the first alone is
    // not met by the move along it, beside a third balance, apart from both, asked for 1e300.
    let lines = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 3];
    let eqs = [eq(vec![1.0, 1.0, 0.0], 0.0), eq(vec![1.0, 1.0 + 1e-7, 0.0], 0.0), eq(vec![0.0, 0.0, 1.0], 0.0)];
    let basis = Basis::of(&eqs, 3);
    assert_eq!((basis.kept(), ties(&basis, &[0.0; 3]).len()), (2, 0));
    for (change, carries) in [([1e-30, 0.0, 1e300], false), ([0.0, 0.0, 1e300], true), ([1e-30, 1e-30 * (1.0 + 0.5e-7), 1e300], true)] {
        assert_eq!(basis.carries(&change, &crate::couple::tension_move(&basis, &lines, &change)), carries, "{change:?}");
    }
}

/// Balances [1, 1], [1, 1 + d] and [1, 1 + d] are tied one way, the two alike to each other alone; [1, 2], [3, 4] and
/// [5, 6] one way, all three in it (the first less twice the second, plus the third); two balances of two lines they
/// tell apart, no way.
#[test]
fn balances_are_tied_as_they_read_their_lines() {
    let d = 2f64.powi(-14);
    let ties = |rows: &[[f64; 2]]| ties(&Basis::of(&rows.iter().map(|r| eq(r.to_vec(), 0.0)).collect::<Vec<_>>(), 2), &vec![0.0; rows.len()]);
    let alike = ties(&[[1.0, 1.0], [1.0, 1.0 + d], [1.0, 1.0 + d]]);
    assert!(alike.len() == 1 && alike[0].0[0] == 0.0 && alike[0].0[1] == -alike[0].0[2] && alike[0].0[1] != 0.0 && alike[0].1 == [0.0, 0.0], "{alike:?}");
    let all = ties(&[[1.0, 2.0], [3.0, 4.0], [5.0, 6.0]]);
    let (tie, reads) = &all[0];
    let unit: Vec<f64> = tie.iter().map(|y| y / tie[0]).collect();
    assert!(all.len() == 1 && unit == [1.0, -2.0, 1.0] && reads == &[0.0, 0.0], "{all:?}");
    assert!(ties(&[[1.0, 1.0], [1.0, 1.0 + d]]).is_empty() && ties(&[[1.0, 0.0], [0.0, 0.0]]).len() == 1);
}

/// Balances [1, 0], [0, 1], [1, 1] and [1, 1] moved by [1e300, -1e300, 1e-30, 0]: the two alike are asked for 1e-30
/// and for nothing, so no tensions meet it. Tied through the first two (the largest coefficient of each line taken
/// out first), each of the two ties summed 1e300 and -1e300, and 1e-30 is nothing beside their rounding: it passed
/// as carried. The balances asked for least are tied first, to each other, in whatever order they come, whatever
/// their sizes (one three times the other is tied to it exactly, where a third of it is not a float), and
/// whichever is asked for more.
#[test]
fn balances_alike_asked_apart_are_not_hidden_behind_balances_asked_for_more() {
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 2];
    let carried = |rows: &[[f64; 2]], change: &[f64]| {
        let eqs: Vec<Balance> = rows.iter().map(|r| eq(r.to_vec(), 0.0)).collect();
        let basis = Basis::of(&eqs, 2);
        let moved = crate::couple::tension_move(&basis, &links, change);
        assert!(moved.dx.iter().all(|x| x.is_finite()), "{:?}", moved.dx);
        basis.carries(change, &moved)
    };
    let orders: Vec<[usize; 4]> = (0..256).map(|i| [i % 4, i / 4 % 4, i / 16 % 4, i / 64]).filter(|o| (0..4).all(|k| o.contains(&k))).collect();
    assert_eq!(orders.len(), 24);
    let sizes = [1.0, 3.0, 0.1, 2f64.powi(40), 1e-200, 7e150];
    for (s, t) in sizes.iter().flat_map(|s| sizes.map(|t| (*s, t))) {
        let rows = [[1.0, 0.0], [0.0, 1.0], [s, s], [t, t]];
        for order in &orders {
            let at = |change: [f64; 4]| carried(&order.map(|k| rows[k]), &order.map(|k| change[k]));
            assert!(!at([1e300, -1e300, 1e-30 * s, 0.0]), "{rows:?} in order {order:?}: 1e-30 and nothing");
            assert!(!at([1e300, -1e300, 1e-30 * s, 1.5e-30 * t]), "{rows:?} in order {order:?}: 1e-30 and 1.5e-30");
            assert!(at([1e300, -1e300, 0.0, 0.0]) && at([1e300, -1e300, 1e-30 * s, 1e-30 * t]), "{rows:?} in order {order:?}: asked alike");
        }
    }
    // Two needs of 1e300 that cancel in a third balance are carried, and are not where the third is asked for more
    // than their rounding.
    let three = [[1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
    assert!(carried(&three, &[1e300, -1e300, 0.0]) && !carried(&three, &[1e300, -1e300, 1e295]));
    // The ties themselves: the two alike to each other alone, then one through the first two, which the last needs.
    let basis = Basis::of(&[[1.0, 0.0], [0.0, 1.0], [1.0, 1.0], [3.0, 3.0]].map(|r| eq(r.to_vec(), 0.0)), 2);
    let ties = ties(&basis, &[1e300, -1e300, 1e-30, 0.0]);
    assert!(ties.len() == 2 && ties.iter().all(|t| t.1 == [0.0, 0.0]), "{ties:?}");
    assert!(ties[0].0[..2] == [0.0, 0.0] && ties[0].0[2] / ties[0].0[3] == -3.0, "{:?}", ties[0]);
    assert!(ties[1].0.iter().filter(|y| **y != 0.0).count() == 3 && ties[1].0[1] != 0.0, "{:?}", ties[1]);
}

/// One moment's basis is asked of every change of its needs in turn, and keeps the ties of each order it was asked
/// in: each change, whatever was asked of it before (carried or not, the same order or another), is tied and carried
/// exactly as by a basis asked of it alone.
#[test]
fn a_basis_asked_of_many_changes_answers_each_as_alone() {
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 2];
    let b = 0.5f64.next_up();
    let eqs: Vec<Balance> = [[1.0, 0.5], [1.0, b], [1.0, b], [0.0, 1.0], [3.0, 3.0]].iter().map(|r| eq(r.to_vec(), 0.0)).collect();
    let shared = Basis::of(&eqs, 2);
    let changes = [
        [0.0, 0.0, 1.0, 1e100, 0.0],
        [1.0, 1.0, 1.0, 0.0, 3.0],
        [0.0, 1.0, 0.0, 1e100, 0.0],
        [1e100, 0.0, 1.0, 0.0, 0.0],
        [0.0, 1.0, 2.0, 1e100, 3.0],
        [1.0, 1.0, 1.0, 0.0, 3.5],
        [0.0; 5],
    ];
    let mut answers = Vec::new();
    for change in changes.iter().chain(changes.iter().rev()) {
        let alone = Basis::of(&eqs, 2);
        let carried = shared.carries(change, &crate::couple::tension_move(&shared, &links, change));
        assert_eq!(carried, alone.carries(change, &crate::couple::tension_move(&alone, &links, change)), "{change:?}");
        let need = shared.scaled(change);
        assert_eq!(ties(&shared, &need), ties(&Basis::of(&eqs, 2), &need), "{change:?}");
        answers.push(carried);
    }
    assert!(answers.contains(&true) && answers.contains(&false), "{answers:?}");
}

/// Balances [1, 0.1, 0], [0.25, 1, 0.5], [0.75, 3, 1.5] and [0, 0, 1] moved by [0, 0, 1e-30, 1e200]: the third is
/// three times the second, to the last bit, and they are asked for 1e-30 and for nothing, so no tensions meet it.
/// The first balance's coefficient taken out of both in floats, each was left its own rounding, and the tie between
/// them read the third line by 2.8e-17: times the 1e200 that line moves, 1e-30 was nothing, and the change passed
/// as carried. The balances are whole numbers over powers of two, and are tied as those: a tie that is exact reads
/// no line at all, in whatever order the balances come.
#[test]
fn balances_tied_exactly_are_tied_whatever_else_is_taken_out_of_them() {
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 3];
    let rows = [[1.0, 0.1, 0.0], [0.25, 1.0, 0.5], [0.75, 3.0, 1.5], [0.0, 0.0, 1.0]];
    let mut orders: Vec<[usize; 4]> = (0..256).map(|i| [i % 4, i / 4 % 4, i / 16 % 4, i / 64]).filter(|o| (0..4).all(|k| o.contains(&k))).collect();
    orders.sort_unstable();
    assert_eq!((orders.len(), orders[0]), (24, [0, 1, 2, 3]));
    for order in &orders {
        let eqs = order.map(|k| eq(rows[k].to_vec(), 0.0));
        let basis = Basis::of(&eqs, 3);
        let carried = |change: [f64; 4]| {
            let change = order.map(|k| change[k]);
            let moved = crate::couple::tension_move(&basis, &links, &change);
            assert!(moved.dx.iter().all(|x| x.is_finite()), "{:?}", moved.dx);
            basis.carries(&change, &moved)
        };
        assert!(!carried([0.0, 0.0, 1e-30, 1e200]), "in order {order:?}: nothing and 1e-30 beside 1e200");
        assert!(!carried([0.0, 1e-30, 0.0, 1e200]) && !carried([0.0, 1e-30, 2e-30, 1e200]), "in order {order:?}");
        assert!(carried([0.0, 0.0, 0.0, 1e200]) && carried([0.0, 1e-30, 3e-30, 1e200]), "in order {order:?}: asked alike");
        // The tie itself: the two alone, three of one against the other, reading no line.
        let ties = ties(&basis, &order.map(|k| [0.0, 0.0, 1e-30, 1e200][k]));
        let at = |k: usize| ties[0].0[order.iter().position(|o| *o == k).unwrap()];
        assert!(ties.len() == 1 && ties[0].1 == [0.0; 3] && (at(0), at(3)) == (0.0, 0.0) && at(1) / at(2) == -3.0, "in order {order:?}: {ties:?}");
    }
}

/// Two balances [0.75] moved by [7.5e307, 7.500000000020463e307]: they read their one line alike and are asked
/// apart by 2.7e-12 of what they are asked, past the 9.1e-13 a tie is held within. The tie's parts over the
/// balances' sizes came to 2.25, and 2.25 times 1e308 is past the largest float: over a power of two that is not
/// finite both needs were nothing, and the change passed as carried. A tie is summed whole, at any size.
#[test]
fn a_tie_near_the_largest_float_is_still_held() {
    let link = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }];
    let carried = |row: f64, change: [f64; 2]| {
        let eqs = [eq(vec![row], 0.0), eq(vec![row], 0.0)];
        let basis = Basis::of(&eqs, 1);
        let moved = crate::couple::tension_move(&basis, &link, &change);
        assert!(moved.dx.iter().all(|x| x.is_finite()), "{:?}", moved.dx);
        basis.carries(&change, &moved)
    };
    assert!(!carried(0.75, [7.5e307, 7.500000000020463e307]), "asked apart by 2.7e-12 of 7.5e307");
    assert!(carried(0.75, [7.5e307, 7.5e307]) && carried(0.75, [7.5e307, 7.500000000000001e307]));
    assert!(!carried(0.75, [9e307, -9e307]) && !carried(0.75, [9e307, 0.0]) && carried(0.75, [9e307, 9e307]));
    // The same change at an ordinary size, and at the least.
    assert!(!carried(0.75, [7.5, 7.500000000020463]) && carried(0.75, [7.5, 7.5]));
    assert!(!carried(0.75, [5e-324, 0.0]) && carried(0.75, [5e-324, 5e-324]));
}

/// Balances [1, 0.5], [1, b], [1, b] and [0, 1], b the float next over 0.5, moved by [0, 0, 1, 1e100]: the two alike
/// are asked for nothing and for 1, so no tensions meet it. Each of the two is within rounding of the first, and
/// was tied to it alone: what such a tie still reads of the second line, 2^-53, times the 1e100 that line moves,
/// is 1e84, which 1 is nothing beside, and the change passed as carried. A balance tied within rounding still
/// reads its lines as it does, and one that reads them exactly so is tied to it exactly, whatever the lines move
/// by and in whatever order the balances come.
#[test]
fn balances_alike_are_tied_exactly_though_each_is_within_rounding_of_another() {
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 2];
    let b = 0.5f64.next_up();
    let rows = [[1.0, 0.5], [1.0, b], [1.0, b], [0.0, 1.0]];
    let mut orders: Vec<[usize; 4]> = (0..256).map(|i| [i % 4, i / 4 % 4, i / 16 % 4, i / 64]).filter(|o| (0..4).all(|k| o.contains(&k))).collect();
    orders.sort_unstable();
    assert_eq!((orders.len(), orders[0]), (24, [0, 1, 2, 3]));
    for order in &orders {
        let basis = Basis::of(&order.map(|k| eq(rows[k].to_vec(), 0.0)), 2);
        let carried = |change: [f64; 4]| {
            let change = order.map(|k| change[k]);
            let moved = crate::couple::tension_move(&basis, &links, &change);
            assert!(moved.dx.iter().all(|x| x.is_finite()), "{:?}", moved.dx);
            basis.carries(&change, &moved)
        };
        assert!(!carried([0.0, 0.0, 1.0, 1e100]), "in order {order:?}: nothing and 1 beside 1e100");
        assert!(!carried([0.0, 1.0, 0.0, 1e100]) && !carried([0.0, 1.0, 2.0, 1e100]), "in order {order:?}");
        // Tensions of [1, 0] meet all four, and the two alike are asked alike.
        assert!(carried([1.0, 1.0, 1.0, 0.0]) && carried([0.0; 4]), "in order {order:?}: asked alike");
        // The tie itself: the two alike to each other alone, reading no line, beside those within rounding.
        let ties = ties(&basis, &order.map(|k| [0.0, 0.0, 1.0, 1e100][k]));
        let at = |tie: &[f64], k: usize| tie[order.iter().position(|o| *o == k).unwrap()];
        let alike = |(tie, reads): &(Vec<f64>, Vec<f64>)| reads == &[0.0; 2] && (at(tie, 0), at(tie, 3)) == (0.0, 0.0) && at(tie, 1) != 0.0 && at(tie, 1) == -at(tie, 2);
        assert!(ties.iter().any(alike) && ties.iter().any(|t| t.1 != [0.0; 2]), "in order {order:?}: {ties:?}");
    }
}

#[test]
fn dependent_proportional_rows_must_agree_directly() {
    let links = [Line { t0: Some(0.0), length: 1.0, held: false, link: true }; 3];
    let d = 2f64.powi(-42);
    for (a, b) in [(1.0, 1.0), (-3.0, 5.0)] {
        let rows = [[1.0, 1.0, 0.0], [1.0, 1.0 + d, 0.0], [0.0, a, 0.0], [0.0, b, 0.0], [0.0, 1.0, 1.0], [0.0, 0.0, 1.0]];
        let basis = Basis::of(&rows.map(|r| eq(r.to_vec(), 0.0)), 3);
        let carries = |y| {
            let needs = [0.5, 0.5, a, b * y, 1e100, 1e100];
            basis.carries(&needs, &crate::couple::tension_move(&basis, &links, &needs))
        };
        assert!(carries(1.0));
        assert!(!carries(2.0), "the same direction asks for both 1 and 2");
    }
}

#[test]
fn every_pair_in_a_proportional_group_must_agree_within_its_allowance() {
    // Each extreme agrees with the middle interval, but the two extremes are disjoint.
    let rows = [[6.0, -9.0], [-10.0, 15.0], [14.0, -21.0]].map(|r| Exact::together(&r));
    let agrees = |spread| crate::couple::exact_ties::proportional_needs_agree(&rows, &[3.0, -5.0 * (1.0 - spread), 7.0 * (1.0 + spread)]);
    assert!(agrees(crate::model::FLOAT * 0.75));
    assert!(!agrees(crate::model::FLOAT * 1.5));
}

/// Two independent belt mechanisms in one solve, built as a block-diagonal system: lines 0 and 1 are
/// mechanism A (balance 0), lines 2 and 3 are mechanism B (balance 1). The partition finds two
/// components; each solves on its own, and nothing of A's size (its reach, 1e18) widens B's rounding.
#[test]
fn two_independent_mechanisms_partition_into_two_components() {
    let eqs =
        [Balance { joint: "a".into(), row: vec![1e18, -1e18, 0.0, 0.0], need: 1.0, noise: 0.0, reach: 1e18, rate: Vec::new(), linked: false }, eq(vec![0.0, 0.0, 1.0, -1.0], 1.0)];
    let lines = [Line { t0: Some(0.0), length: 100.0, held: false, link: false }; 4];
    let blocks = crate::couple::Blocks::of(&eqs, lines.len());
    assert_eq!(blocks.components.len(), 2, "two mechanisms, two components");
    let (a_lines, b_lines): (Vec<usize>, Vec<usize>) = ([0, 1].to_vec(), [2, 3].to_vec());
    let mut sorted: Vec<Vec<usize>> = blocks.components.iter().map(|c| c.lines.clone()).collect();
    sorted.sort_by_key(|v| v[0]);
    assert_eq!(sorted, [a_lines, b_lines], "lines split by which balance reads them");
    // B's noise-free solve must match B solved alone, bit for bit: block-diagonal SVD gives each block its
    // own singular values, so A's 1e18 reach is not what grows B's scale.
    let bt = crate::couple::tensions_blocks(&blocks, &eqs, &lines, &|l| format!("line {l}"));
    let b_alone =
        crate::couple::tensions(&crate::couple::Basis::of(&[eq(vec![1.0, -1.0], 1.0)], 2), &[eq(vec![1.0, -1.0], 1.0)], &[lines[2], lines[3]], &|l| format!("line {l}")).unwrap();
    assert_eq!(bt.x[2..], b_alone.0, "B's tensions match B alone");
    assert_eq!(bt.scale[2..], b_alone.2, "B's rounding scale matches B alone, unaffected by A's 1e18 reach");
}

/// Mechanism A is slack (a one-way belt whose motion asks it to push); mechanism B is a plain belt that
/// settles. `tensions_blocks` refuses A and leaves B untouched: B's tensions come out as if solved alone,
/// and A's outcome carries the refusal reason. The key promise the component split makes.
#[test]
fn a_refused_component_leaves_the_other_untouched() {
    // A: a bearing (balance 0) alone on line 0 asks it to push by 5 N. Line 0 is a one-way line (no link,
    // no held pretension to lift it), so A is refused.
    // B: a plain belt around a 500 N·mm pulley (balance 1 on lines 1, 2).
    let eqs = [eq(vec![1.0, 0.0, 0.0], -5.0), eq(vec![0.0, 10.0, -10.0], 500.0)];
    let lines = [
        Line { t0: Some(0.0), length: 100.0, held: false, link: false },
        Line { t0: Some(40.0), length: 100.0, held: false, link: false },
        Line { t0: Some(40.0), length: 100.0, held: false, link: false },
    ];
    let blocks = crate::couple::Blocks::of(&eqs, lines.len());
    assert_eq!(blocks.components.len(), 2, "one slack line, one pulley: two components");
    let bt = crate::couple::tensions_blocks(&blocks, &eqs, &lines, &|l| format!("line {l}"));
    let refused: Vec<_> = bt.outcomes.iter().filter_map(|o| o.refused.clone().map(|w| (o.lines.clone(), w))).collect();
    assert_eq!(refused.len(), 1, "one component refused: {refused:?}");
    assert!(refused[0].1.contains("push"), "A's one-way line is refused for pushing: {}", refused[0].1);
    assert!(refused[0].0 == vec![0], "the refused component is A alone: {:?}", refused[0].0);
    // B's tensions match B solved on its own, bit for bit: block-diagonal SVD does not read one line's refusal into another's solve.
    let b_alone =
        crate::couple::tensions(&crate::couple::Basis::of(&[eq(vec![10.0, -10.0], 500.0)], 2), &[eq(vec![10.0, -10.0], 500.0)], &[lines[1], lines[2]], &|l| format!("line {l}"))
            .unwrap();
    assert_eq!(&bt.x[1..], &b_alone.0[..], "B's tensions match B alone");
    assert!(bt.scale[1].is_finite() && bt.scale[2].is_finite(), "B's scales stay finite: {:?}", &bt.scale[1..]);
    assert!(bt.scale[0].is_infinite(), "A's scale is marked infinite");
}

/// Two balances reading one shared coupling line (a belt whose pulley loads two shafts' bearings in a
/// row): they land in the same component. If that one component is refused, its lines go with it; the
/// test is that the partition does not split them.
#[test]
fn mechanisms_sharing_a_line_stay_in_one_component() {
    let eqs = [
        // Balance 0 reads lines 0, 1 (its belt's two spans).
        eq(vec![10.0, -10.0, 0.0], 500.0),
        // Balance 1 reads line 1 (shared with balance 0) and line 2: its bearing carries both.
        eq(vec![0.0, 5.0, -5.0], 100.0),
    ];
    let lines = [Line { t0: Some(40.0), length: 100.0, held: false, link: false }; 3];
    let blocks = crate::couple::Blocks::of(&eqs, lines.len());
    assert_eq!(blocks.components.len(), 1, "one shared line ties the two balances");
    assert_eq!(blocks.components[0].balances, vec![0, 1]);
    assert_eq!(blocks.components[0].lines, vec![0, 1, 2]);
}

/// A mass perturbation on balance 0 (component A's bodies) moves component A's lines but not component
/// B's; one on balance 2 (component B's bodies) moves B's lines but not A's.
#[test]
fn a_components_mass_perturbation_does_not_widen_another_components_band() {
    let eqs = [
        // A: a belt over a pulley with a reaction.
        eq(vec![10.0, -10.0, 0.0, 0.0], 0.0),
        // A's second balance: the shaft's bearing reads one of its spans.
        eq(vec![1.0, 0.0, 0.0, 0.0], 0.0),
        // B: another belt, independent.
        eq(vec![0.0, 0.0, 7.0, -7.0], 0.0),
        // B's second balance: its own bearing.
        eq(vec![0.0, 0.0, 0.0, 1.0], 0.0),
    ];
    let lines = [Line { t0: Some(40.0), length: 100.0, held: false, link: false }; 4];
    let blocks = crate::couple::Blocks::of(&eqs, lines.len());
    assert_eq!(blocks.components.len(), 2);
    let a_move = crate::couple::tension_move_blocks(&blocks, &lines, &[1.0, 0.0, 0.0, 0.0]);
    assert!(a_move.dx[0] != 0.0 || a_move.dx[1] != 0.0, "A's lines move for A's perturbation: {:?}", a_move.dx);
    assert_eq!(a_move.dx[2], 0.0, "B's first line is unchanged by A's perturbation");
    assert_eq!(a_move.dx[3], 0.0, "B's second line is unchanged by A's perturbation");
    assert_eq!(a_move.off[2], 0.0, "B's rounding is unchanged by A's perturbation");
    assert_eq!(a_move.off[3], 0.0, "B's rounding is unchanged by A's perturbation");
    let b_move = crate::couple::tension_move_blocks(&blocks, &lines, &[0.0, 0.0, 1.0, 0.0]);
    assert_eq!(b_move.dx[0], 0.0, "A's first line is unchanged by B's perturbation");
    assert_eq!(b_move.dx[1], 0.0, "A's second line is unchanged by B's perturbation");
    assert!(b_move.dx[2] != 0.0 || b_move.dx[3] != 0.0, "B's lines move for B's perturbation: {:?}", b_move.dx);
    assert_eq!(b_move.off[0], 0.0);
    assert_eq!(b_move.off[1], 0.0);
}

/// A 2-axis pin's Y column is left free whenever no balance reads it (a pin between two bodies that both
/// translate only along X): `undetermined_blocks` flags the Y line regardless of whether X or Y is scanned
/// first, and `Blocks::closure` reports the pin's component as not fixed. Order-independent.
#[test]
fn a_two_axis_pin_with_an_all_zero_y_column_is_flagged_in_either_line_order() {
    let link = Line { t0: Some(0.0), length: 1.0, held: false, link: true };
    let lines = [link, link];
    // One balance on the pin: fixes X, Y column is all-zero.
    let eqs = [eq(vec![1.0, 0.0], 0.0)];
    let blocks = crate::couple::Blocks::of(&eqs, lines.len());
    // Two components: one with the X line and the balance, one singleton for the Y line.
    assert_eq!(blocks.components.len(), 2, "X with its balance and Y on its own");
    let undetermined = crate::couple::undetermined_blocks(&blocks, &lines, &|l| format!("line {l}"));
    assert!(undetermined.is_some(), "Y is undetermined regardless of line order");
    let (free, _) = undetermined.unwrap();
    assert!(free.contains(&1), "Y line is flagged as free: {free:?}");
    let closure = blocks.closure(&eqs, &lines, 0.0);
    let singleton = closure.components.iter().find(|c| c.rows.is_empty()).expect("Y's singleton component");
    assert!(!singleton.fixed, "Y's singleton is not fixed: nothing holds it");
    // Reverse line order (Y first): same outcome. The balance now reads [0, 1] with Y as line 0 and X as line 1.
    let eqs_rev = [eq(vec![0.0, 1.0], 0.0)];
    let blocks_rev = crate::couple::Blocks::of(&eqs_rev, lines.len());
    assert_eq!(blocks_rev.components.len(), 2);
    let (free_rev, _) = crate::couple::undetermined_blocks(&blocks_rev, &lines, &|l| format!("line {l}")).expect("free under reverse");
    assert!(free_rev.contains(&0), "Y line (now index 0) is flagged: {free_rev:?}");
}

/// A perturbation (`dneed`) whose balance touches only the healthy component: `Blocks::carries` returns
/// `true` even when a sibling component has NaN coefficients. Only the components a change touches are
/// read, so a dead component cannot poison an isolated perturbation.
#[test]
fn a_mass_perturbation_isolates_from_a_nan_component() {
    let eqs = [eq(vec![f64::NAN, 0.0], 0.0), eq(vec![0.0, 1.0], 0.0)];
    let lines = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 2];
    let blocks = crate::couple::Blocks::of(&eqs, lines.len());
    assert_eq!(blocks.components.len(), 2, "NaN and healthy are independent components");
    // A perturbation on only the healthy balance (index 1): carries must stay true.
    let dneed = [0.0, 1.0];
    let moved = crate::couple::tension_move_blocks(&blocks, &lines, &dneed);
    assert!(blocks.carries(&dneed, &moved), "healthy perturbation is isolated from the NaN component");
}

/// Two independent row blocks beside each other: the small block [1, 0] / [1, 2^-15] (singular value
/// 2.16e-5, past its own local cutoff 1.41e-5 under KEPT = 1e-5) stays fixed when the big block's nine
/// identical unit rows set the global max to 9. Each component carries its own rank cutoff.
#[test]
fn a_small_block_passes_its_local_rank_even_beside_a_big_block() {
    let d: f64 = 2f64.powi(-15);
    let small_a = eq(vec![1.0, 0.0, 0.0], 0.0);
    let small_b = eq(vec![1.0, d, 0.0], 0.0);
    let big = eq(vec![0.0, 0.0, 1.0], 0.0);
    // Nine identical big rows on the third line: their max singular value is sqrt(9) = 3.
    let eqs: Vec<_> = vec![small_a.clone(), small_b.clone()].into_iter().chain((0..9).map(|_| big.clone())).collect();
    let link = Line { t0: Some(0.0), length: 1.0, held: false, link: true };
    let lines = [link; 3];
    let blocks = crate::couple::Blocks::of(&eqs, lines.len());
    // Two components: the small (lines 0 and 1) and the big (line 2).
    assert_eq!(blocks.components.len(), 2);
    let closure = blocks.closure(&eqs, &lines, 0.0);
    let small_comp = closure.components.iter().find(|c| c.rows.len() == 2).expect("the small block");
    let big_comp = closure.components.iter().find(|c| c.rows.len() == 9).expect("the big block");
    assert!(small_comp.fixed, "small block is fixed on its own local cutoff");
    assert!(big_comp.fixed, "big block is fixed too");
    // The closure does not report a fold on a stationary interval: both blocks keep their rank.
    assert!(!closure.may_fold_before(&closure), "stationary closure cannot fold");
}

/// `Blocks::noise` reads each balance's `noise` field from the passed equations, not the stored originals:
/// a loaded solve with friction (balance's noise rises from 0 to 1) must come through with the loaded noise.
#[test]
fn blocks_noise_reads_the_passed_equations_current_noise() {
    let eqs = [eq(vec![1.0, 0.0], 0.0), eq(vec![0.0, 1.0], 0.0)];
    let lines = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 2];
    let blocks = crate::couple::Blocks::of(&eqs, lines.len());
    let lossless = blocks.noise(&eqs);
    assert_eq!(lossless, vec![0.0, 0.0], "no friction, no noise");
    // Raise the first balance's noise to 1 (as friction would) and confirm the loaded noise comes through.
    let loaded = [Balance { noise: 1.0, ..eqs[0].clone() }, eqs[1].clone()];
    let got = blocks.noise(&loaded);
    assert!(got[0] > 0.9, "loaded noise reached line 0: {:?}", got);
}

/// Two linked rows with matrix [[1, a(t)], [a(t), 1]] and a(t) = 4t(1-t) on [0, 1].
/// At both endpoints the values are diagonal (a(0) = a(1) = 0), so a partition on values alone splits
/// them into two singleton components and `may_fold_before` compares two scalar [1] blocks that never
/// fold. But the midpoint (a(0.5) = 1) is rank-1: the rates a'(0) = 4 and a'(1) = -4 carry the fold.
/// `partition` must union on rates so the closure keeps both lines in one 2×2 block that spans the midpoint.
#[test]
fn a_closure_whose_values_split_at_the_endpoints_couples_through_its_rates() {
    let link = Line { t0: Some(0.0), length: 1.0, held: false, link: true };
    let lines = [link, link];
    // At t = 0 values are [[1, 0], [0, 1]] with rates [[0, 4], [4, 0]]. Without rate-based unioning,
    // partition produces two singleton components and the midpoint rank-1 fold is missed.
    let at_zero = [
        Balance { joint: "a".into(), row: vec![1.0, 0.0], need: 0.0, noise: 0.0, reach: 1.0, rate: vec![0.0, 4.0], linked: true },
        Balance { joint: "b".into(), row: vec![0.0, 1.0], need: 0.0, noise: 0.0, reach: 1.0, rate: vec![4.0, 0.0], linked: true },
    ];
    // At t = 1 values are the same but rates have flipped sign.
    let at_one = [
        Balance { joint: "a".into(), row: vec![1.0, 0.0], need: 0.0, noise: 0.0, reach: 1.0, rate: vec![0.0, -4.0], linked: true },
        Balance { joint: "b".into(), row: vec![0.0, 1.0], need: 0.0, noise: 0.0, reach: 1.0, rate: vec![-4.0, 0.0], linked: true },
    ];
    let blocks_zero = crate::couple::Blocks::of(&at_zero, lines.len());
    let blocks_one = crate::couple::Blocks::of(&at_one, lines.len());
    assert_eq!(blocks_zero.components.len(), 1, "rates couple the rows at t=0: one component");
    assert_eq!(blocks_one.components.len(), 1, "rates couple the rows at t=1: one component");
    assert_eq!(blocks_zero.components[0].lines, vec![0, 1]);
    // The closures at the two endpoints: Hermite's cubic their values and rates fix sweeps the midpoint
    // a(0.5) = 1 where the 2×2 drops to rank 1. `may_fold_before` must see it.
    let c0 = blocks_zero.closure(&at_zero, &lines, 0.0);
    let c1 = blocks_one.closure(&at_one, &lines, 1.0);
    assert!(c0.may_fold_before(&c1), "the midpoint rank-1 fold must be caught across the step");
}

/// A multi-line coupling whose Y line is isolated (no balance reads it) must be
/// solved and refused atomically. Without line-group unioning, the Y line lands in its own singleton
/// (refused, "nothing fixes") while the X line's component solves X = 1, and the healthy X tension
/// leaks back into reactions as if the pin were partially up. `of_grouped` with the pin's own lines
/// unions them so either line's failure refuses the whole pin atomically, regardless of line order.
#[test]
fn a_couplings_lines_are_one_component_even_when_a_sister_is_isolated() {
    let link = Line { t0: Some(0.0), length: 1.0, held: false, link: true };
    let lines = [link, link];
    // Balance 0 fixes X (line 0); Y (line 1) has no balance reading it. Ungrouped: two components.
    let eqs = [eq(vec![1.0, 0.0], 1.0)];
    let ungrouped = crate::couple::Blocks::of(&eqs, lines.len());
    assert_eq!(ungrouped.components.len(), 2, "without grouping, Y is a singleton");
    // Pass the pin's own lines as a group: now X and Y are one component.
    let groups = [vec![0usize, 1usize]];
    let grouped = crate::couple::Blocks::of_grouped(&eqs, lines.len(), &groups);
    assert_eq!(grouped.components.len(), 1, "a coupling's lines are one component with grouping");
    assert_eq!(grouped.components[0].lines, vec![0, 1]);
    assert_eq!(grouped.components[0].balances, vec![0]);
    // `undetermined_blocks` still flags the Y line, and because both lines are now in one component,
    // `tensions_blocks` refuses the component as a whole: a downstream caller cannot pick up X = 1.
    let undet = crate::couple::undetermined_blocks(&grouped, &lines, &|l| format!("line {l}")).expect("Y is undetermined");
    assert!(undet.0.contains(&1), "Y line is flagged: {:?}", undet.0);
    let bt = crate::couple::tensions_blocks(&grouped, &eqs, &lines, &|l| format!("line {l}"));
    assert!(
        bt.outcomes.iter().any(|o| o.refused.is_some() && o.lines.contains(&0)),
        "the pin's component is refused as a whole: {:?}",
        bt.outcomes.iter().map(|o| (o.lines.clone(), o.refused.clone())).collect::<Vec<_>>()
    );
    // Reverse line order (Y first): same outcome regardless.
    let eqs_rev = [eq(vec![0.0, 1.0], 1.0)];
    let grouped_rev = crate::couple::Blocks::of_grouped(&eqs_rev, lines.len(), &groups);
    assert_eq!(grouped_rev.components.len(), 1, "order-independent: still one component");
}

/// Two closures with the same block shape (two 1x1 scalar `[1]` blocks) but with swapped
/// balance-line membership (`[[1, 0], [0, 1]]` at t=0 vs `[[0, 1], [1, 0]]` at t=1). Linear
/// interpolation sweeps through the midpoint `[[0.5, 0.5], [0.5, 0.5]]` (rank 1), so the step may
/// have folded. Pairing the two closures by position alone matched the two scalar `[1]` blocks
/// and missed the fold; pairing by exact (balances, lines) membership catches it.
#[test]
fn may_fold_before_requires_exact_component_membership() {
    let link = Line { t0: Some(0.0), length: 1.0, held: false, link: true };
    let lines = [link, link];
    let at_zero = [eq(vec![1.0, 0.0], 0.0), eq(vec![0.0, 1.0], 0.0)];
    let at_one = [eq(vec![0.0, 1.0], 0.0), eq(vec![1.0, 0.0], 0.0)];
    let blocks_zero = crate::couple::Blocks::of(&at_zero, lines.len());
    let blocks_one = crate::couple::Blocks::of(&at_one, lines.len());
    assert_eq!(blocks_zero.components.len(), 2, "diagonal rows split into two scalar components");
    assert_eq!(blocks_one.components.len(), 2, "swapped rows also split into two scalar components");
    let c0 = blocks_zero.closure(&at_zero, &lines, 0.0);
    let c1 = blocks_one.closure(&at_one, &lines, 1.0);
    assert!(c0.may_fold_before(&c1), "swapped component membership between the two closures must flag as possibly folded");
    // Baseline: identical membership and no rate turning its lines over stays unfolded.
    let c0_again = blocks_zero.closure(&at_zero, &lines, 1.0);
    assert!(!c0.may_fold_before(&c0_again), "identical membership on a stationary interval does not fold");
}

/// Ungrouped variant: without `of_grouped`, the test that
/// previously showed two components (`a_two_axis_pin_with_an_all_zero_y_column_is_flagged_in_either_line_order`)
/// remains the back-compat baseline — the grouping is opt-in so downstream callers can choose it.
#[test]
fn of_grouped_with_empty_groups_matches_of() {
    let eqs = [eq(vec![1.0, 0.0, 0.0, 0.0], 0.0), eq(vec![0.0, 0.0, 1.0, -1.0], 0.0)];
    let lines = [Line { t0: Some(0.0), length: 1.0, held: false, link: false }; 4];
    let a = crate::couple::Blocks::of(&eqs, lines.len());
    let b = crate::couple::Blocks::of_grouped(&eqs, lines.len(), &[]);
    assert_eq!(a.components.len(), b.components.len());
    let a_lines: Vec<Vec<usize>> = a.components.iter().map(|c| c.lines.clone()).collect();
    let b_lines: Vec<Vec<usize>> = b.components.iter().map(|c| c.lines.clone()).collect();
    assert_eq!(a_lines, b_lines, "empty groups is a no-op");
}
