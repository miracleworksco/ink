use super::*;
use crate::graph::{BinOp, Graph, Var};

#[test]
fn a_parameter_switch_is_a_seam_only_while_it_can_switch() {
    let mut g = Graph::new();
    let (p, x, a, b) = (g.var(Var::Param(0)), g.var(Var::X), g.constant(1.0), g.constant(2.0));
    let radius = g.select(p, a, b);
    let f = g.sub(x, radius);
    let t = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![0.0]);
    let mut ch = vec![crate::tape::BOTH; t.len()];
    for (c, r) in [(&ctx, 2.0), (&Ctx::new(0.0, vec![-0.0]), 2.0), (&Ctx::new(0.0, vec![-1.0]), 1.0)] {
        eval_interval(&t, c, [I::new(-3.0, 3.0); 3], Some(&mut ch));
        assert!(!t.switches(&ch));
        assert_eq!(crate::eval::eval_point(&t.simplify(&ch), c, [0.0; 3]), -r);
    }
    eval_interval(&t, &ctx.with_band(0, (-1.0, 0.0)), [I::new(-3.0, 3.0); 3], Some(&mut ch));
    assert!(t.switches(&ch));
}

/// Clamps given in any order, several on one instruction and some past the tape, bound
/// each value alike: within every clamp on it, bit for bit as in any other order.
#[test]
fn clamps_bound_alike_in_any_order() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (xy, c) = (g.bin(BinOp::Mul, x, y), g.constant(0.25));
    let s = g.bin(BinOp::Sub, xy, z);
    let f = g.bin(BinOp::Max, s, c);
    let tape = Tape::new(&g, f);
    let n = tape.len();
    let ctx = Ctx::new(0.0, vec![]);
    let b = [I::new(-1.0, 2.0), I::new(-0.5, 1.5), I::new(-2.0, 1.0)];
    let mut state = 7u64;
    let mut next = |m: u64| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) % m
    };
    let bits = |v: &[I]| v.iter().map(|x| (x.lo.to_bits(), x.hi.to_bits())).collect::<Vec<_>>();
    let (mut held, mut ruled_out) = (0, 0);
    for _ in 0..400 {
        let clamps: Vec<(usize, I)> = (0..next(6))
            .map(|_| {
                let (a, w) = (next(9) as f64 * 0.5 - 2.0, next(6) as f64 * 0.5);
                (next(n as u64 + 2) as usize, I::new(a, a + w))
            })
            .collect();
        let mut reversed = clamps.clone();
        reversed.reverse();
        let within: Vec<(usize, I)> = clamps.iter().copied().filter(|c| c.0 < n).collect();
        for rounded in [false, true] {
            let eval = |clamps: &[(usize, I)]| {
                let mut vals = Vec::new();
                let out = match rounded {
                    true => eval_interval_rounded_while(&tape, &ctx, b, clamps, &mut vals, || Ok::<(), ()>(())).unwrap(),
                    false => eval_interval_clamped(&tape, &ctx, b, clamps, &mut vals),
                };
                (out.map(|v| (v.lo.to_bits(), v.hi.to_bits())), bits(&vals))
            };
            let (out, vals) = eval(&clamps);
            assert_eq!(eval(&reversed), (out, vals.clone()), "{clamps:?}");
            assert_eq!(eval(&within), (out, vals.clone()), "{clamps:?}: past the tape, a clamp bounds nothing");
            match out {
                Some(_) => {
                    held += 1;
                    for &(i, c) in &within {
                        let v = I::new(f64::from_bits(vals[i].0), f64::from_bits(vals[i].1));
                        assert!(c.lo <= v.lo && v.hi <= c.hi, "{clamps:?}: {v:?} at {i} past {c:?}");
                    }
                }
                None => ruled_out += 1,
            }
        }
    }
    assert!(held > 100 && ruled_out > 100, "{held} held, {ruled_out} ruled out");
}

/// `Tape::abs` lists each abs instruction, in a tape and in one simplified from
/// it, and a run that records choices hands each abs's back as `BOTH`, whatever
/// the buffer held: a run with no jump and one with a floor's jump alike.
#[test]
fn a_run_hands_each_abs_choice_back_as_both() {
    use crate::graph::UnOp;
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (ax, ay) = (g.un(UnOp::Abs, x), g.un(UnOp::Abs, y));
    let one = g.constant(1.0);
    let s = g.bin(BinOp::Sub, ax, one);
    let plain = g.bin(BinOp::Max, s, ay);
    let fz = g.un(UnOp::Floor, z);
    let jumped = g.bin(BinOp::Min, plain, fz);
    let ctx = Ctx::new(0.0, vec![]);
    for (root, jumps) in [(plain, false), (jumped, true)] {
        let tape = Tape::new(&g, root);
        assert_eq!(!tape.jumps.is_empty(), jumps);
        let listed: Vec<u32> = (0..tape.len() as u32).filter(|&i| matches!(tape.code[i as usize].op, Op::Un(UnOp::Abs))).collect();
        assert_eq!(tape.abs, listed);
        assert_eq!(tape.abs.len(), 2);
        for b in [[I::new(1.0, 2.0), I::new(-3.0, -2.0), I::new(1.0, 2.0)], [I::new(-1.0, 2.0), I::new(-0.5, 0.5), I::new(-1.0, 1.0)]] {
            let mut ch = vec![crate::tape::SECOND; tape.len()];
            let mut s = Vec::new();
            let v = eval_interval_plain_in(&tape, &ctx, b, Some(&mut ch), &mut s);
            assert_eq!(v, eval_interval_plain_in(&tape, &ctx, b, None, &mut s), "recorded or not, one bound");
            for &i in &tape.abs {
                assert_eq!(ch[i as usize], crate::tape::BOTH, "abs {i} handed back");
            }
            let simpler = tape.simplify(&ch);
            let kept: Vec<u32> = (0..simpler.len() as u32).filter(|&i| matches!(simpler.code[i as usize].op, Op::Un(UnOp::Abs))).collect();
            assert_eq!(simpler.abs, kept);
        }
    }
}

#[test]
fn publicly_edited_abs_opcode_still_returns_both() {
    use crate::graph::UnOp;
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let root = g.un(UnOp::Neg, x);
    let mut tape = Tape::new(&g, root);
    let last = tape.len() - 1;
    tape.ssa[last].op = Op::Un(UnOp::Abs);
    tape.code[last].op = Op::Un(UnOp::Abs);
    let ctx = Ctx::new(0.0, vec![]);
    let mut ch = vec![crate::tape::SECOND; tape.len()];
    let mut s = Vec::new();
    let v = eval_interval_plain_in(&tape, &ctx, [I::new(1.0, 2.0), I::point(0.0), I::point(0.0)], Some(&mut ch), &mut s);
    assert_eq!(v, I::new(1.0, 2.0));
    assert_eq!(ch[last], crate::tape::BOTH);
}

/// A moving point changes the slot that held the ranged offset. The offset
/// and its branch choice must be restored each time, including after a fork.
#[test]
fn spatial_intervals_replay_only_box_independent_work() {
    let mut g = Graph::new();
    let (x, y, t, p) = (g.var(Var::X), g.var(Var::Y), g.var(Var::T), g.var(Var::Param(0)));
    let wave = g.un(UnOp::Sin, t);
    let offset = g.max(wave, p);
    let shifted = g.add(x, offset);
    let step = g.un(UnOp::Floor, shifted);
    let signed = g.sub(step, y);
    let field = g.un(UnOp::Abs, signed);
    let tape = Tape::new(&g, field);
    let mut ctx = Ctx::new(0.0, vec![0.25]).with_band(0, (0.2, 0.3));
    ctx.t_span = Some((-0.1, 0.1));
    let mut run = SpatialIntervals::new(&tape, &ctx);
    let forks = crate::eval::forked_count();
    let boxes = [-2.0, 0.75, 0.5, 1.75, -3.5].map(|x| [I::point(x), I::point(0.5), I::point(0.0)]);
    let actual = boxes.map(|b| run.eval(b));
    assert!(crate::eval::forked_count() > forks);
    assert_eq!(actual[1], I::point(0.5));
    assert_eq!(run.fixed.iter().flatten().count(), 4);
    assert_eq!(actual, boxes.map(|b| eval_interval(&tape, &ctx, b, None)));
}

#[test]
fn spatial_intervals_keep_the_remainder_bound_and_moving_frame() {
    let mut g = Graph::new();
    let (x, y, p) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Param(0)));
    let q = g.bin(BinOp::Div, x, p);
    let step = g.un(UnOp::Floor, q);
    let product = g.mul(p, step);
    let rem = g.sub(x, product);
    let one = g.constant(1.0);
    let wall = g.lipschitz(y, one);
    let field = g.add(rem, wall);
    let tape = Tape::new(&g, field);
    assert!(!tape.remainders.is_empty());
    let ctx = Ctx::new(0.0, vec![1.5]).with_band(0, (1.5, 1.5));
    let mut run = SpatialIntervals::new(&tape, &ctx);
    assert!(run.replay);
    for x in [I::point(0.5), I::new(-5.0, 5.0), I::point(-0.0), I::point(2.5)] {
        let b = [x, x, I::point(0.0)];
        let bits = |r: I| (r.lo.to_bits(), r.hi.to_bits());
        assert_eq!(bits(run.eval(b)), bits(eval_interval(&tape, &ctx, b, None)));
    }
}

#[test]
fn a_parameter_jump_forks_again_at_the_next_point() {
    let mut g = Graph::new();
    let (x, p) = (g.var(Var::X), g.var(Var::Param(0)));
    let step = g.un(UnOp::Floor, p);
    let d = g.sub(step, x);
    let f = g.un(UnOp::Abs, d);
    let tape = Tape::new(&g, f);
    let ctx = Ctx::new(1.0, vec![1.0]).with_band(0, (0.9, 1.1));
    let mut run = SpatialIntervals::new(&tape, &ctx);
    for x in [0.25, 0.5, 0.75] {
        let b = [I::point(x), I::point(0.0), I::point(0.0)];
        assert_eq!(run.eval(b), I::new(x.min(1.0 - x), x.max(1.0 - x)));
    }
}

#[test]
fn an_obstacle_uses_the_unforked_bound_only_when_the_fork_did_not_clear_it() {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let step = g.un(UnOp::Floor, x);
    let quarter = g.constant(0.25);
    let d = g.sub(step, quarter);
    let distance = g.un(UnOp::Abs, d);
    let field = g.sub(distance, y);
    let tape = Tape::new(&g, field);
    let ctx = Ctx { t_span: Some((0., 1.)), ..Ctx::new(0.5, vec![]) };
    let bound = obstacle_bounds(&tape, &ctx);
    for reach in [0., 0.5] {
        let b = [I::new(0.9, 1.1), I::point(reach), I::point(0.)];
        let forked = eval_interval(&tape, &ctx, b, None);
        let first = crate::eval::eval_interval_scope_once(&tape, &ctx, b);
        assert_ne!(first, forked);
        let cell = crate::sign::obstacle_cells(&tape, &ctx)(b);
        assert_eq!(cell.bound, bound(b));
        assert_eq!(cell.air(), crate::sign::air(&tape, &ctx, b) || crate::sign::none_inside_where_faces_meet(&tape, &ctx, b));
        assert_eq!(bound(b), if reach == 0. { forked } else { first });
    }
}
