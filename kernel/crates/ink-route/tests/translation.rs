//! The grid used to thread these wires stays put when the whole assembly moves.
use ink_core::eval::Ctx;
use ink_core::graph::{Graph, Var};
use ink_core::tape::Tape;
use ink_route::loose::{Cut, Kind, Loose};
use ink_route::{Bunch, Port, path_length};
use std::sync::Arc;

fn block(lo: [f64; 3], hi: [f64; 3]) -> Arc<Tape> {
    let mut g = Graph::new();
    let mut faces = Vec::new();
    for (i, axis) in [Var::X, Var::Y, Var::Z].into_iter().enumerate() {
        let x = g.var(axis);
        let (a, b) = (g.constant(lo[i]), g.constant(hi[i]));
        faces.extend([g.sub(a, x), g.sub(x, b)]);
    }
    let solid = faces.into_iter().reduce(|a, b| g.max(a, b)).unwrap();
    Arc::new(Tape::new(&g, solid))
}

fn pair(dx: f64, length: f64) -> (Bunch, Vec<Arc<Tape>>) {
    let x = 0.2 + dx;
    let kind = Kind { radius: 0.515, bend: 3.09, ei: 66.94, weight: 2.27 };
    let wires = [0., 2.5].map(|i| Loose {
        a: Port { point: [x + i, 0., 0.], exit: [0., 0., 1.], lead: 0.7, row: [1., 0., 0.] },
        b: Port { point: [x + i + 8., 0., 30.], exit: [0., 0., -1.], lead: 0.7, row: [0., -1., 0.] },
        kind,
        length: Cut::To(length),
        stops: vec![],
        enters: vec![(0, 0.7 + ink_route::rim(kind.radius))],
    });
    let socket = block([-6. + dx, -4., -2.], [6. + dx, 4., 0.9]);
    let post = block([-3. + dx, -1., 10.], [4. + dx, 1., 13.]);
    let pair = Bunch { wires: wires.to_vec(), ends: vec![[true; 2]; 2], unsaid: vec![], eased: vec![], ties: vec![], down: [0., 0., -1.], gap: 0. };
    (pair, vec![socket, post])
}

fn board_exit(y: f64, height: f64, index: usize) -> (Loose, Arc<Tape>) {
    let kind = Kind { radius: 0.515, bend: 3.09, ei: 66.94, weight: 2.27 };
    let board = block([-4., y - 2., -4.], [4., y, 1.5]);
    let height = y + height;
    let wire = Loose {
        a: Port { point: [0., height, 0.], exit: [0., 0., 1.], lead: 0.7, row: [1., 0., 0.] },
        b: Port { point: [20., height - 20., 25.], exit: [0., 0., -1.], lead: 0.7, row: [1., 0., 0.] },
        kind,
        length: Cut::To(40.),
        stops: vec![],
        enters: vec![(index, 0.7 + ink_route::rim(kind.radius))],
    };
    (wire, board)
}

fn check_pair(dx: f64, length: f64) {
    let (pair, parts) = pair(dx, length);
    let laid = pair.settle(parts, &Ctx::new(0., vec![]), &|| false).unwrap_or_else(|no| panic!("at dx = {dx}: {:?}", no.trouble));
    assert_eq!(laid.paths.len(), 2);
    assert!(laid.paths.iter().all(|p| (path_length(p) - length).abs() < 1e-6));
}

#[test]
fn a_pair_that_fits_still_fits_one_mm_to_the_right() {
    // Two positions where the lattice left the wires crossed in one plane.
    for dx in [-1., 0., 0.6875] {
        check_pair(dx, 36.);
    }
}

#[test]
#[ignore = "wire-rest-after-translation: the longer pair can still catch at the socket"]
fn a_longer_pair_fits_after_the_same_move() {
    for dx in [-0.75, 0.25] {
        check_pair(dx, 38.);
    }
}

#[test]
fn the_bend_off_a_board_clears_it_at_the_end_of_the_socket() {
    let lay = |height| {
        let (wire, board) = board_exit(0., height, 0);
        let group = Bunch { wires: vec![wire], ends: vec![[true; 2]], unsaid: vec![], eased: vec![], ties: vec![], down: [0., 0., -1.], gap: 0. };
        group.settle(vec![board], &Ctx::new(0., vec![]), &|| false)
    };
    let laid = lay(0.48).unwrap_or_else(|no| panic!("{:?}", no.trouble));
    assert!((path_length(&laid.paths[0]) - 40.).abs() < 1e-6);
    // Over the rim the tightest legal bend can lift the wire less than
    // 0.097 mm. From 0.4 mm above the board that cannot clear its radius.
    assert!(lay(0.4).is_err());
}

#[test]
fn a_board_contact_leaves_another_pair_free_to_uncross_and_slide() {
    let (mut group, mut parts) = pair(0.6875, 36.);
    let (wire, board) = board_exit(40., 0.48, parts.len());
    group.wires.push(wire);
    group.ends.push([true; 2]);
    parts.push(board);
    let laid = group.settle(parts, &Ctx::new(0., vec![]), &|| false).unwrap_or_else(|no| panic!("{:?}", no.trouble));
    assert_eq!(laid.paths.len(), 3);
    for (path, length) in laid.paths.iter().zip([36., 36., 40.]) {
        assert!((path_length(path) - length).abs() < 1e-6);
    }
}
