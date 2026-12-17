use super::*;
use ink_core::graph::{BinOp, Graph, UnOp, Var};

#[test]
fn several_read_through_blocks_narrowed_once_are_each_as_read_alone() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let a = g.bin(BinOp::Atan2, y, x);
    let mut dots = None;
    for i in 0..16 {
        let c = g.constant(-3.0 + 0.4 * i as f64);
        let (da, dz) = (g.bin(BinOp::Sub, a, c), g.bin(BinOp::Sub, z, c));
        let (sa, sz) = (g.un(UnOp::Square, da), g.un(UnOp::Square, dz));
        let s = g.bin(BinOp::Add, sa, sz);
        let r = g.un(UnOp::Sqrt, s);
        let w = g.constant(0.15);
        let dot = g.bin(BinOp::Sub, r, w);
        dots = Some(dots.map_or(dot, |m| g.bin(BinOp::Min, m, dot)));
    }
    let dots = dots.unwrap();
    let roots: Vec<_> = [(0.9, 0.1), (0.2, 0.7), (0.5, 0.25)]
        .into_iter()
        .map(|(i, o)| {
            let (i, o) = (g.constant(i), g.constant(o));
            g.select(dots, i, o)
        })
        .collect();
    let channels: Vec<Arc<Tape>> = roots.iter().map(|&r| Arc::new(Tape::new(&g, r))).collect();
    let many = Arc::new(Tape::many(&channels.iter().map(|t| &**t).collect::<Vec<_>>()));
    let ctx = Ctx::new(0.0, vec![]);
    let pts: Vec<V3> = (0..4000).map(|k| [4.0 * (k as f64 * 0.37).sin(), 4.0 * (k as f64 * 0.11).cos(), -3.0 + 6.0 * (k as f64 / 4000.0)]).collect();
    let (origin, size) = ([-4.0, -4.0, -3.0], 0.25);
    let local = Local::new(&many, &ctx, origin, size);
    let read = local.eval_many(&pts);
    let alone: Vec<Vec<f64>> = channels.iter().map(|t| Local::new(t, &ctx, origin, size).eval(&pts)).collect();
    assert_eq!(read.len(), 3 * pts.len());
    assert!((0..pts.len()).all(|p| (0..3).all(|j| read[3 * p + j].to_bits() == alone[j][p].to_bits())), "a value differs from its channel's own");
    assert!(read.contains(&0.9) && read.contains(&0.1), "points on and off the dots");
}

/// Balls a quarter apart along a line: a block's tape holds those within its reach, hundreds of
/// instructions, a finer block's a few of them.
fn beads() -> Arc<Tape> {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (yy, zz) = (g.un(UnOp::Square, y), g.un(UnOp::Square, z));
    let off = g.bin(BinOp::Add, yy, zz);
    let mut f = None;
    for i in 0..400 {
        let c = g.constant(0.25 * i as f64);
        let dx = g.bin(BinOp::Sub, x, c);
        let xx = g.un(UnOp::Square, dx);
        let s = g.bin(BinOp::Add, xx, off);
        let r = g.un(UnOp::Sqrt, s);
        let w = g.constant(0.2);
        let ball = g.bin(BinOp::Sub, r, w);
        f = Some(f.map_or(ball, |m| g.bin(BinOp::Min, m, ball)));
    }
    Arc::new(Tape::new(&g, f.unwrap()))
}

fn bead_points() -> Vec<V3> {
    (0..4000).map(|k| [100.0 * (k as f64 + 0.3) / 4000.0, 0.21 * (k as f64 * 0.37).sin(), 0.21 * (k as f64 * 0.11).cos()]).collect()
}

fn bits(values: &[f64]) -> Vec<u64> {
    values.iter().map(|x| x.to_bits()).collect()
}

#[test]
fn points_read_on_finer_blocks_read_and_count_as_on_their_blocks() {
    let (tape, ctx) = (beads(), Ctx::new(0.0, vec![]));
    let pts = bead_points();
    let (origin, size) = ([-1.0, -1.0, -1.0], 8.0);
    let whole = Local::new(&tape, &ctx, origin, size);
    let (values, grads) = (whole.eval(&pts), whole.grads(&pts));
    let local = Local::new(&tape, &ctx, origin, size);
    // The blocks counted are made by the reads, in one order: finer ones are not counted.
    local.eval(&pts);
    let (work, blocks) = (local.work(), local.blocks_work());
    local.dense(&pts, 1);
    assert!(local.fine.read().unwrap().len() > 8, "finer blocks were made");
    let finer = |p: &V3| local.made(-FINER, p.map(|x| local.fine_key((x - origin[0]) / size))).expect("a point's finest block").len();
    let lens: Vec<(usize, usize)> = pts.iter().map(|p| (finer(p), local.tape_over(&p.map(I::point)).len())).collect();
    let (fine, own) = lens.iter().fold((0, 0), |s, l| (s.0 + l.0, s.1 + l.1));
    assert!(lens.iter().all(|l| l.1 >= FINE_OVER && l.0 < l.1) && 2 * fine < own, "{fine} instructions on the finer blocks' tapes, {own} on the blocks'");
    assert_eq!(bits(&local.eval(&pts)), bits(&values), "a value differs from its block's");
    assert_eq!(bits(local.grads(&pts).as_flattened()), bits(grads.as_flattened()), "a gradient differs from its block's");
    assert_eq!((local.work(), local.blocks_work()), (work + whole.work(), blocks), "counted as read on the blocks' tapes, no block more made");
    assert_eq!(blocks, whole.blocks_work());
}

#[test]
fn a_box_is_given_a_finer_blocks_tape_where_enough_boxes_share_it() {
    let (tape, ctx) = (beads(), Ctx::new(0.0, vec![]));
    let (origin, size) = ([-1.0, -1.0, -1.0], 8.0);
    let around = |x: f64| -> [I; 3] { [I::new(x - 0.01, x + 0.01), I::new(0.19, 0.21), I::new(-0.01, 0.01)] };
    // Three in one finest block, one alone in another, one across two blocks.
    let boxes = [around(10.1), around(10.3), around(10.5), around(40.3), around(15.0)];
    let local = Local::new(&tape, &ctx, origin, size);
    let over: Vec<usize> = boxes.iter().map(|b| local.tape_over(b).len()).collect();
    let shared = local.tapes_in(&boxes, 2);
    let lens: Vec<usize> = shared.iter().map(|t| t.len()).collect();
    assert!((0..3).all(|k| 2 * lens[k] < over[k]) && Arc::ptr_eq(&shared[0], &shared[2]), "{lens:?} of {over:?}");
    assert!(Arc::ptr_eq(&shared[3], &local.tape_over(&boxes[3])) && Arc::ptr_eq(&shared[4], &local.tape_over(&boxes[4])), "a box alone, and one no finer block holds");
    let each = local.tapes_in(&boxes, 1);
    assert!(2 * each[3].len() < over[3] && Arc::ptr_eq(&each[4], &shared[4]) && Arc::ptr_eq(&each[0], &shared[0]));
    // The finer tape bounds the field over the box no looser than the block's own.
    for (b, t) in boxes.iter().zip(&each) {
        let (fine, coarse) = (eval_interval(t, &ctx, *b, None), eval_interval(&local.tape_over(b), &ctx, *b, None));
        assert!(coarse.lo <= fine.lo && fine.hi <= coarse.hi && fine.lo <= fine.hi, "{fine:?} in {coarse:?}");
    }
}

#[test]
fn a_grids_signs_are_each_points_evaluating_only_near_the_surface() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let mut f = None;
    for i in 0..12 {
        let c = g.constant(-30.0 + 5.5 * i as f64);
        let dx = g.bin(BinOp::Sub, x, c);
        let dz = g.bin(BinOp::Sub, z, c);
        let (a, b, k) = (g.un(UnOp::Square, dx), g.un(UnOp::Square, y), g.un(UnOp::Square, dz));
        let s = g.bin(BinOp::Add, a, b);
        let s = g.bin(BinOp::Add, s, k);
        let r = g.un(UnOp::Sqrt, s);
        let two = g.constant(2.0);
        let ball = g.bin(BinOp::Sub, r, two);
        f = Some(f.map_or(ball, |m| g.bin(BinOp::Min, m, ball)));
    }
    let tape = Arc::new(Tape::new(&g, f.unwrap()));
    let ctx = Ctx::new(0.0, vec![]);
    let (origin, h, dims) = ([-40.0, -10.0, -40.0], 0.5, [161, 41, 161]);
    let (inside, evaluated) = grid_inside(&tape, &ctx, origin, h, dims).expect("no time limit");
    let pts: Vec<V3> = (0..inside.len())
        .map(|n| {
            let q = ink_core::grid::ijk(n, dims);
            std::array::from_fn(|a| origin[a] + h * q[a] as f64)
        })
        .collect();
    let each = ink_core::eval::eval_points_par(&tape, &ctx, &pts);
    assert!(each.iter().zip(&inside).all(|(v, i)| ink_core::sign::inside(*v) == *i), "a sign differs from the point's own");
    assert!(inside.iter().filter(|&&i| i).count() > 1000, "the balls hold points");
    assert!(evaluated * 10 < inside.len(), "{evaluated} of {} points evaluated", inside.len());
}

#[test]
fn bounded_overlapping_and_dense_level_blocks_match_unbounded_reads() {
    let (tape, ctx) = (beads(), Ctx::new(0.0, vec![]));
    let pts = bead_points();
    let (origin, hi, size) = ([-1.0, -1.0, -1.0], [101.0, 1.0, 1.0], 8.0);
    let unbounded = Local::new(&tape, &ctx, origin, size);
    let bounded = Local::new(&tape, &ctx, origin, size).with_bounds(hi);
    assert!(bounded.top < LEVELS, "bounded octree should cap height below {LEVELS}, got {}", bounded.top);
    let expected = unbounded.eval(&pts);
    let actual = bounded.eval(&pts);
    assert_eq!(bits(&actual), bits(&expected));
    assert!(bounded.blocks_work() < unbounded.blocks_work(), "bounded {} should narrow fewer parent blocks than unbounded {}", bounded.blocks_work(), unbounded.blocks_work());
    // Level -1 dense pre-narrowing keeps bit-identical evaluation.
    bounded.dense_at(&pts, -1, 8, FINE_OVER);
    assert_eq!(bits(&bounded.eval(&pts)), bits(&expected));
    // Overlapping level-0 block partition encloses every point in a straddling box.
    let straddle = [I::new(6.5, 8.5), I::new(-0.5, 0.5), I::new(-0.5, 0.5)];
    let mut hull: Option<I> = None;
    let ok = bounded.for_each_block_overlapping(&straddle, 8, |sub, sb| {
        let r = eval_interval(sub, &ctx, sb, None);
        hull = Some(match hull {
            Some(h) => I::new(h.lo.min(r.lo), h.hi.max(r.hi)),
            None => r,
        });
    });
    assert!(ok);
    let hull = hull.unwrap();
    let sample_pts: Vec<V3> = (0..=10).map(|k| [6.5 + 0.2 * k as f64, 0.1, -0.1]).collect();
    for v in bounded.eval(&sample_pts) {
        assert!(hull.lo <= v && v <= hull.hi, "{v} outside hull {hull:?}");
    }
}
