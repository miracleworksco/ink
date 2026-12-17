use super::*;

// A plate with a tab on its top edge, relieved either side: the outline a folded sheet's tab is cut from.
const TABBED: [[f64; 2]; 12] =
    [[0.0, -30.0], [80.0, -30.0], [80.0, 0.0], [32.0, 0.0], [32.0, -6.5], [30.0, -6.5], [30.0, 20.0], [10.0, 20.0], [10.0, -6.5], [8.0, -6.5], [8.0, 0.0], [0.0, 0.0]];

fn written(pts: &[[f64; 2]]) -> String {
    let corners: Vec<String> = pts.iter().map(|p| format!("(vec {:?} {:?})", p[0], p[1])).collect();
    format!("(def f (polygon (vec {})))", corners.join(" "))
}

#[test]
fn a_polygon_built_exactly_as_written_takes_no_allowance() {
    // Every edge along an axis: either way round, and at corners no sum of floats lands on.
    let backwards: Vec<[f64; 2]> = TABBED.iter().rev().copied().collect();
    let odd = TABBED.map(|p| [p[0] * 0.1 + 0.3, p[1] / 3.0 - 7.7]);
    for pts in [&TABBED[..], &backwards, &odd] {
        let d = load(&written(pts)).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(d.allowances.is_empty(), "{pts:?}: {:?}", d.allowances);
    }
    // One corner off its axis by a float, an arc, a rounded corner: built within an allowance.
    let mut leaning = TABBED;
    leaning[6][0] = 30.0f64.next_up();
    for src in [
        written(&leaning),
        "(def f (polygon (vec (vec 0 0) (vec 4 0 0.2) (vec 4 3) (vec 0 3))))".into(),
        "(def f (polygon (vec (vec 0 0) (vec 4 0 0 0.5) (vec 4 3) (vec 0 3))))".into(),
    ] {
        let d = load(&src).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(d.allowances.len(), 1, "{src}");
    }
}

#[test]
fn only_the_tree_of_the_polygon_written_is_exact() {
    let flat = |pts: &[[f64; 2]]| -> Vec<[f64; 3]> { pts.iter().map(|p| [p[0], p[1], 0.0]).collect() };
    let input = flat(&TABBED);
    // The hull-and-pockets tree draws slanted lines between corners, which round: within its allowance of the
    // polygon, not it. The largest rectangles are.
    assert!(!exact_on_axes(&polygon(&input).unwrap(), &input));
    let tree = rectangles(&input).unwrap();
    assert!(exact_on_axes(&tree, &input));
    // The tab's side written a float further out: a sliver 26.5 long that the tree lacks.
    let mut wider = input.clone();
    (wider[7][0], wider[8][0]) = (10.0f64.next_down(), 10.0f64.next_down());
    assert!(!exact_on_axes(&tree, &wider) && !exact_on_axes(&rectangles(&wider).unwrap(), &input));
    assert!(exact_on_axes(&rectangles(&wider).unwrap(), &wider));
    // The plate without its tab, the plate less one of its rectangles, and under a line no axis runs along.
    let plate = flat(&[[0.0, -30.0], [80.0, -30.0], [80.0, 0.0], [0.0, 0.0]]);
    assert!(exact_on_axes(&polygon(&plate).unwrap(), &plate), "a rectangle's hull is its edges");
    assert!(!exact_on_axes(&polygon(&plate).unwrap(), &input));
    let T::Min(parts) = &tree else { panic!("{tree:?}") };
    assert!(parts.len() > 1 && (0..parts.len()).all(|k| !exact_on_axes(&T::Min(parts.iter().enumerate().filter(|x| x.0 != k).map(|x| x.1.clone()).collect()), &input)));
    assert!(!exact_on_axes(&T::Max(vec![tree.clone(), T::Lin(0.6, 0.8, -90.0, None)]), &input));
    assert!(!exact_on_axes(&T::Max(vec![tree.clone(), T::Disc(40.0, 0.0, 500.0, None)]), &input));
    // Written twice round, the winding inside is 2: which of two fills is meant is not the tree's to say.
    let twice: Vec<[f64; 3]> = input.iter().chain(&input).copied().collect();
    assert!(!exact_on_axes(&tree, &twice));
    // Corners too far out to step off: no point is strictly beyond the grid.
    let far: Vec<[f64; 3]> = plate.iter().map(|p| [p[0] * 1e306, p[1] * 1e306, 0.0]).collect();
    assert!(rectangles(&far).is_none() && !exact_on_axes(&tree, &far));
    // Inside, the rectangles leave no 0: each point is strictly within one of them.
    for p in [[20.0, -3.0], [5.0, -3.0], [31.0, -10.0], [20.0, 0.0], [20.0, -6.5], [40.0, -29.0]] {
        assert!(ev(&tree, p[0], p[1]) < 0.0, "{p:?}");
    }
}

#[test]
fn a_loop_lost_when_nearby_corners_merge_cannot_add_exact_material() {
    let e = 1e-8;
    let pts = [[0.0, 0.0], [-e, 0.0], [-e, -e], [0.0, -e], [0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
    let d = load(&written(&pts)).unwrap();
    assert_eq!(d.allowances.len(), 1);
    let f = crate::tape::Tape::new(&d.g, def_f(&d));
    assert!(crate::eval::eval_point(&f, &at_rest(), [-e / 2.0, -e / 2.0, 0.0]) > 0.0);
    // The original edges also catch a reversal, a non-vertex crossing and a touch in the middle of a side.
    for pts in [
        [[0., 0.], [4., 0.], [1., 0.], [1., 1.], [4., 1.], [4., 4.], [0., 4.], [0., 1.]],
        [[0., 0.], [4., 0.], [4., 4.], [2., 4.], [2., -1.], [1., -1.], [1., 1.], [0., 1.]],
        [[0., 0.], [4., 0.], [4., 4.], [2., 4.], [2., 0.], [1., 0.], [1., 4.], [0., 4.]],
    ] {
        assert!(rectangles(&pts.map(|[x, y]| [x, y, 0.0])).is_none());
    }
}

#[test]
fn an_l_keeps_its_exterior_corner_distance_when_grown_or_scaled() {
    let l = "(polygon (vec (vec 0 0) (vec 4 0) (vec 4 1) (vec 1 1) (vec 1 4) (vec 0 4)))";
    let p = [5.0, 2.0, 0.0];
    assert_eq!(field(l)(p), 2f64.sqrt());
    for grow in [format!("(- {l} 1.2)"), format!("(offset-shape {l} 1.2)")] {
        let f = field(&grow);
        assert!(f(p) > 0.0 && f([4.6, 1.8, 0.0]) < 0.0, "{grow}");
    }
    let scaled = tape_of(&format!("(import \"std\") (def f (offset-shape (scale {l} 3) 3.6))"));
    let f = |p| crate::eval::eval_point(&scaled, &at_rest(), p);
    assert!(f([15.0, 6.0, 0.0]) > 0.0 && f([13.8, 5.4, 0.0]) < 0.0);
}

#[test]
fn a_rectangles_raw_corners_stay_square_at_every_edge_length() {
    // 49 * (1 / 49) rounds below 1. Rebuilding this rectangle would round its raw corners.
    let rect = "(polygon (vec (vec 0 0) (vec 15 0) (vec 15 49) (vec 0 49)))";
    let corner = [16.0, 50.0, 0.0];
    assert_eq!(field(rect)(corner), 1.0);
    assert_eq!(field(&format!("(offset-shape {rect} 1)"))(corner), 2f64.sqrt() - 1.0);
}

#[test]
fn a_turned_staircase_has_no_wall_on_the_axis() {
    let shaft = "(revolve-z (polygon (vec (vec 0 0) (vec 6 0) (vec 6 10) (vec 4 10) (vec 4 30) (vec 0 30))))";
    let shrunk = field(&format!("(+ {shaft} 0.5)"));
    assert_eq!(shrunk([0.0, 0.0, 5.0]), -4.5);
    assert_eq!(shrunk([0.0, 0.0, 20.0]), -3.5);
    // Keep the Euclidean distance past the shoulder and the inner wall of a bored shaft.
    assert_eq!(field(shaft)([9.0, 0.0, 12.0]), 13f64.sqrt());
    let bored = field("(revolve-z (polygon (vec (vec 1 0) (vec 6 0) (vec 6 10) (vec 4 10) (vec 4 30) (vec 1 30))))");
    assert_eq!(bored([0.0, 0.0, 5.0]), 1.0);
    let grouped = field("(revolve-z (max (emax (neg x) (* -2 x)) (- x 3) (- (abs y) 5)))");
    assert_eq!(grouped([0.0, 0.0, 0.0]), -3.0);
}

#[test]
fn a_shift_inside_a_revolve_can_open_a_bore() {
    for op in ["emax", "max"] {
        let f = field(&format!("(revolve-z (max (+ ({op} (neg x) (- (abs y) 5)) 1) (- x 3)))"));
        assert_eq!(f([0.5, 0.0, 0.0]), 0.5, "{op}");
        assert_eq!(f([1.0, 0.0, 0.0]), 0.0, "{op}");
        assert_eq!(f([1.5, 0.0, 0.0]), -0.5, "{op}");
    }
    let param = tape_of("(param r 1) (def f (revolve-z (max (+ (emax (neg x) (- (abs y) 5)) r) (- x 3))))");
    assert_eq!(crate::eval::eval_point(&param, &crate::eval::Ctx::new(0.0, vec![1.0]), [0.5, 0.0, 0.0]), 0.5);
}

#[test]
fn a_staircase_past_96_corners_keeps_its_allowance() {
    for (steps, allowances) in [(47, 0), (49, 1)] {
        let width = f64::from(steps);
        let mut pts = vec![[0.0, 0.0], [width, 0.0]];
        for i in 1..=steps {
            let y = f64::from(i);
            pts.extend([[width + 1.0 - y, y], [width - y, y]]);
        }
        let d = load(&written(&pts)).unwrap();
        assert_eq!(d.allowances.len(), allowances, "{} corners", pts.len());
    }
}
