use super::wgsl::lit;
use super::*;

fn ball() -> Changing {
    let s = |op, a, b, c, v| Step { op, a, b, c, v };
    Changing::new(vec![
        s(1, 0, 0, 0, 0.0),    // 0 x
        s(2, 0, 0, 0, 0.0),    // 1 y
        s(3, 0, 0, 0, 0.0),    // 2 z
        s(4, 0, 0, 0, 0.0),    // 3 t
        s(16, 0, 3, 0, 0.0),   // 4 x - t
        s(8, 4, 0, 0, 0.0),    // 5
        s(8, 1, 0, 0, 0.0),    // 6
        s(8, 2, 0, 0, 0.0),    // 7
        s(15, 5, 6, 0, 0.0),   // 8
        s(15, 8, 7, 0, 0.0),   // 9
        s(7, 9, 0, 0, 0.0),    // 10 |p - (t,0,0)|
        s(0, 0, 0, 0, 2.0),    // 11
        s(15, 11, 3, 0, 0.0),  // 12 2 + t: a moment's number
        s(16, 10, 12, 0, 0.0), // 13
    ])
}

#[test]
fn a_formula_of_shared_steps_is_made_without_its_pieces() {
    let s = |op, a, b, c, v| Step { op, a, b, c, v };
    let mut code = vec![s(1, 0, 0, 0, 0.0), s(4, 0, 0, 0, 0.0), s(15, 0, 1, 0, 0.0)];
    for k in 0..30 {
        code.push(s(19, k + 2, k + 2, 0, 0.0));
    }
    let at = std::time::Instant::now();
    let f = Changing::new(code);
    assert!(at.elapsed().as_secs_f64() < 2.0, "made in {:?}", at.elapsed());
    assert_eq!(*f.values(0.5, [1.5, 0.0, 0.0]).last().unwrap(), 2.0);
    assert_eq!(f.frontier, vec![1]);
}

#[test]
fn a_formula_read_from_disk_never_reads_ahead() {
    let s = |op, a, b| Step { op, a, b, c: 0, v: 0.0 };
    let read = |code| Changing::read(code, Arc::new(Vec::new()));
    assert!(read(vec![s(1, 0, 0), s(15, 0, 2), s(2, 0, 0)]).is_err(), "a later step");
    assert!(read(vec![s(1, 0, 0), s(19, 1, 0)]).is_err(), "itself");
    assert!(read(vec![s(5, 9, 0)]).is_err(), "past the end");
    assert!(read(vec![s(1, 0, 0), s(15, 0, 0)]).is_ok());
}

#[test]
fn a_step_of_constants_is_its_value() {
    let s = |op, a, b, c, v| Step { op, a, b, c, v };
    let given = vec![s(3, 0, 0, 0, 0.0), s(0, 0, 0, 0, 2.0), s(0, 0, 0, 0, 3.0), s(17, 1, 2, 0, 0.0), s(9, 3, 0, 0, 0.0), s(16, 0, 4, 0, 0.0)];
    let f = Changing::new(given.clone());
    assert_eq!(f.given().as_ref(), given.as_slice());
    assert_eq!(f.code[3], s(0, 0, 0, 0, 6.0));
    let e6 = ink_core::graph::un_f64(ink_core::graph::UnOp::Exp, 6.0);
    assert_eq!(f.code[4], s(0, 0, 0, 0, e6));
    assert!(f.wgsl("p", &|_| String::new()).contains(&format!("{:?}", e6 as f32)));
}

#[test]
fn the_moments_numbers_are_the_steps_that_read_only_t() {
    let f = ball();
    assert_eq!(f.kinds[3], 1);
    assert_eq!(f.kinds[12], 1);
    assert_eq!(f.kinds[11], 0);
    assert_eq!(f.kinds[13], 2);
    assert_eq!(f.frontier, vec![3, 12]);
    assert_eq!(f.moment(0.5), vec![0.5, 2.5]);
    assert!((f.at(0.5, [3.5, 0.0, 0.0]) - 0.5).abs() < 1e-12);
    let w = f.wgsl("shape0", &|k| format!("moment[{k}u]"));
    assert!(w.contains("moment[0u]") && w.contains("moment[1u]"), "{w}");
    assert_eq!(f.space_steps(), 11);
}

pub(crate) fn timed_paint() -> (Changing, [i32; 6]) {
    let s = |op, a, b, v| Step { op, a, b, c: 0, v };
    let f = Changing::new(vec![s(4, 0, 0, 0.0), s(7, 0, 0, 0.0), s(0, 0, 0, 0.0), s(0, 0, 0, 0.5), s(17, 3, 1, 0.0)]);
    (f, [1, 4, 2, -1, 1, -1])
}

#[test]
fn timed_paint_reads_each_channels_moment() {
    let (f, roots) = timed_paint();
    let moment = f.moment_paint(0.25, &roots);
    assert_eq!(moment, [0.25, 0.5]);
    let w = f.wgsl_paint("paint", &roots, &|k| lit(moment[k]));
    assert!(w.contains("return array<f32, 6>(0.5, 0.25, 0.0, -1e30, 0.5, -1e30);"), "{w}");
}

pub(crate) fn union_reading_its_chain(extra_pieces: usize) -> Changing {
    let mut f = ball().code;
    let one = f.len() as u32;
    f.push(Step { op: 0, a: 0, b: 0, c: 0, v: 1.0 });
    let mut push = |op, a, b| {
        let i = f.len() as u32;
        f.push(Step { op, a, b, c: 0, v: 0.0 });
        i
    };
    let t_plus_one = push(15, 3, one);
    let timed_min = push(19, t_plus_one, 11);
    let a = push(19, 13, timed_min);
    let a_plus_one = push(15, a, one);
    let mut root = push(19, a, a_plus_one);
    if extra_pieces != 0 {
        let extra = push(15, 0, 11);
        for _ in 0..extra_pieces {
            root = push(19, extra, root);
        }
    }
    Changing::new(f)
}

#[test]
fn timed_pieces_keep_their_slots_when_a_piece_reads_the_union_chain() {
    for extra in [0, 31] {
        let f = union_reading_its_chain(extra);
        let (op, pieces) = f.pieces();
        assert_eq!(op, 19);
        assert_eq!(pieces.len(), extra + 4);
        assert_eq!(&pieces[extra..], &[13, 15, 11, 18]);
        assert_eq!(f.indexed(), extra > 0);
        let text = f.wgsl("shape", &|k| format!("mom[{k}u]"));
        let moment = f.moment(0.5);
        let slot = |i| f.frontier.iter().position(|&j| j == i).unwrap();
        assert_eq!(moment[slot(15)], 1.5);
        assert_eq!(moment[slot(16)], 1.5);
        assert!(text.contains(&format!("r = min(r, mom[{}u]);", slot(15))), "{text}");
        assert!(text.contains(&format!("let v17 = min(v13, mom[{}u]);", slot(16))), "{text}");
    }
}

#[test]
fn wgsl_float_literals_never_exceed_f32_max() {
    for v in [f32::MAX, -f32::MAX, f32::MAX.next_down(), -f32::MAX.next_down(), 0.0, 1.5, f32::INFINITY] {
        let s = lit(v);
        assert!(!s.contains("3.4028235e38"), "literal {s} exceeds f32::MAX");
        if !s.starts_with("bitcast<f32>(") {
            let parsed: f64 = s.parse().unwrap_or_else(|e| panic!("unparseable literal {s}: {e}"));
            assert!(parsed.abs() <= f32::MAX as f64, "literal {s} ({parsed}) exceeds f32::MAX");
        }
    }
    assert_eq!(lit(f32::MAX), format!("bitcast<f32>({}u)", f32::MAX.to_bits()));
    assert_eq!(lit(-f32::MAX), format!("bitcast<f32>({}u)", (-f32::MAX).to_bits()));
}
