use crate::eval::{Ctx, eval_interval_clamped, eval_point};
use crate::graph::{BinOp, Graph, UnOp, Var};
use crate::interval::I;
use crate::tape::{BOTH, Op, Sheet, Tape};

/// A field over a constant above 0 has its numerator's sign and zeros: `cone-z` divides its faces' values by
/// their lengths.
#[test]
fn a_quotient_by_a_constant_above_0_is_its_numerators_sheet() {
    let ctx = Ctx::new(0.0, vec![]);
    let bx = [I::new(-0.1, 0.1), I::new(-0.1, 0.1), I::new(4.8, 5.0)];
    let read = |by: f64| {
        let mut g = Graph::new();
        let (x, z) = (g.var(Var::X), g.var(Var::Z));
        let (five, k) = (g.constant(5.0), g.constant(by));
        let under = g.sub(z, five);
        let m = g.max(under, x);
        let f = g.bin(BinOp::Div, m, k);
        let t = Tape::new(&g, f);
        assert!(matches!(t.ssa[t.len() - 1].op, Op::Bin(BinOp::Div)), "the quotient is kept one");
        let mut ch = vec![BOTH; t.len()];
        crate::eval::eval_interval(&t, &ctx, bx, Some(&mut ch));
        let grads = crate::eval::eval_interval_grad_every(&t, &ctx, bx);
        (t.sheet_way(&ch, &grads, None, [1.0, 0.0, 0.0]), t.zeros_thin(&grads))
    };
    // Under z = 5 the field is x's: below 0, then not, along x, though its rate may be 0.
    assert_eq!(read(3.0), ((Sheet::One, 1), true));
    // Over a constant below 0 the sign turns over: its zeros are as thin, its way is not read.
    assert_eq!(read(-3.0), ((Sheet::Unknown, 0), true));
}

/// What a box's bounds show of a field: its way along x, whether its zeros have no volume, and whether the
/// box is solid.
fn shown(g: &Graph, f: crate::graph::NodeId, bx: [I; 3]) -> ((Sheet, i8), bool, bool) {
    let (t, ctx) = (Tape::new(g, f), Ctx::new(0.0, vec![]));
    let mut ch = vec![BOTH; t.len()];
    crate::eval::eval_interval(&t, &ctx, bx, Some(&mut ch));
    let grads = crate::eval::eval_interval_grad_every(&t, &ctx, bx);
    (t.sheet_way(&ch, &grads, None, [1.0, 0.0, 0.0]), t.zeros_thin(&grads), crate::sign::solid(&t, &ctx, bx))
}

/// `within` nearer than 1 to the x = 0 plane and `beyond` past that.
fn stepped(g: &mut Graph, within: f64, beyond: f64) -> crate::graph::NodeId {
    let x = g.var(Var::X);
    let [one, within, beyond] = [1.0, within, beyond].map(|v| g.constant(v));
    let ax = g.un(UnOp::Abs, x);
    let near = g.sub(ax, one);
    g.select(near, within, beyond)
}

/// Anything over an infinity is 0, and an infinity over one too (docs/IR.md, Value rules): a slab of air
/// in a field below 0 either side of it. A quotient is its numerator's sheet only over bounds that end.
#[test]
fn a_quotient_by_what_may_be_infinite_is_not_its_numerators_sheet() {
    let bx = [I::new(-2.0, 2.0), I::new(-0.5, 0.5), I::new(-0.5, 0.5)];
    let ctx = Ctx::new(0.0, vec![]);
    for (over, far) in [(-1.0, f64::INFINITY), (f64::NEG_INFINITY, f64::INFINITY), (1.0, f64::NEG_INFINITY)] {
        let mut g = Graph::new();
        let (n, d) = (g.constant(over), stepped(&mut g, far, 1.0f64.copysign(far)));
        let f = g.bin(BinOp::Div, n, d);
        let t = Tape::new(&g, f);
        let read = [-2.0, 0.0, 2.0].map(|x| eval_point(&t, &ctx, [x, 0.0, 0.0]));
        assert!(read[0] < 0.0 && read[1] == 0.0 && read[2] < 0.0, "{over} over {far}: {read:?}");
        let ((_, way), thin, solid) = shown(&g, f, bx);
        assert!(way != 2 && !thin && !solid, "{over} over {far}: way {way}, thin {thin}, solid {solid}");
    }
    // x over it is 0 all through the slab: zeros with volume, where x's own have none.
    for far in [f64::INFINITY, f64::NEG_INFINITY] {
        let mut g = Graph::new();
        let (x, d) = (g.var(Var::X), stepped(&mut g, far, 1.0f64.copysign(far)));
        let f = g.bin(BinOp::Div, x, d);
        let ((held, _), thin, _) = shown(&g, f, bx);
        assert!(held != Sheet::One && !thin, "x over {far}: {held:?}, thin {thin}");
    }
}

/// What a value's bounds over `bx` say its rounding comes to at most (`Tape::rounding`), with what it reads
/// at `p`.
fn rounded(g: &Graph, f: crate::graph::NodeId, bx: [I; 3], p: [f64; 3]) -> (Option<f64>, f64) {
    let (t, ctx) = (Tape::new(g, f), Ctx::new(0.0, vec![]));
    let grads = crate::eval::eval_interval_grad_every(&t, &ctx, bx);
    (t.rounding(t.len() - 1, &|j| Some(grads[j].v)), eval_point(&t, &ctx, p))
}

/// A bound on a value's rounding is at least what it rounds by, or none. 1 / (2^600 + ((2^610 + x) - 2^610))
/// reads 2^-600 at x = 2^557, which the sum about 2^610 rounds away: 2^-643 from the real number. A quotient's
/// old rule squared its denominator, past the largest double, and called that 2^-652. The lower bound
/// on the rounded denominator avoids squaring it.
#[test]
fn a_bound_on_rounding_is_never_under_what_a_value_rounds_by() {
    let two = |e: i32| 2f64.powi(e);
    let x_at = two(557);
    let bx = [I::new(0.0, two(558)), I::new(-1.0, 1.0), I::new(-1.0, 1.0)];
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let [one, near, far] = [1.0, two(600), two(610)].map(|v| g.constant(v));
    let up = g.add(far, x);
    let back = g.sub(up, far);
    let den = g.add(near, back);
    let f = g.bin(BinOp::Div, one, den);
    // 2^600 + 2^557 is a double, and its reciprocal the real number to a part in 2^53.
    let real = 1.0 / (two(600) + x_at);
    let (bound, read) = rounded(&g, f, bx, [x_at, 0.0, 0.0]);
    assert_eq!(read, two(-600));
    assert!(read - real > two(-644), "{:e}", read - real);
    assert!(bound.is_none_or(|e| e >= read - real), "{bound:?} under {:e}", read - real);
    // The sum it divides by is off by 2^557, bounded as 2^558 and a little.
    let (bound, read) = rounded(&g, den, bx, [x_at, 0.0, 0.0]);
    assert_eq!(read, two(600));
    assert!(bound.is_some_and(|e| (x_at..4.0 * x_at).contains(&e)), "{bound:?}");
    // A product that may pass the largest double has no bound. One under the least has its own rounding's:
    // x^2 m, m the least double, reads 0 at 0.5, a quarter of m off, though nothing it reads is rounded.
    let m = f64::from_bits(1);
    let scaled = |k: f64, wide: f64, at: f64| {
        let mut g = Graph::new();
        let (x, k) = (g.var(Var::X), g.constant(k));
        let xx = g.un(UnOp::Square, x);
        let f = g.mul(xx, k);
        rounded(&g, f, [I::new(0.0, wide), I::new(-1.0, 1.0), I::new(-1.0, 1.0)], [at, 0.0, 0.0])
    };
    assert_eq!(scaled(two(1000), two(200), two(200)), (None, f64::INFINITY));
    let (bound, read) = scaled(m, 1.0, 0.5);
    assert!(read == 0.0 && bound.is_some_and(|e| e >= m), "{bound:?}, reading {read:e}");
    // Within(0..2, rep = 0) with a tighter real-value bound [1, 1] has point error 1, not 0.
    let mut wg = Graph::new();
    let w = wg.within(0.0, 2.0, 0.0, 42);
    let wt = Tape::new(&wg, w);
    let w_idx = wt.len() - 1;
    let c_idx = wt.ssa[w_idx].c as usize;
    let tighter = wt.rounding(w_idx, &|j| {
        if j == w_idx {
            Some(I::point(1.0))
        } else if j == c_idx {
            Some(I::point(0.0))
        } else {
            Some(I::new(0.0, 2.0))
        }
    });
    assert!(tighter.is_some_and(|e| e >= 1.0), "Within error must cover rep to tightened bound: {tighter:?}");
    // Missing (non-live) operand bounds must return None rather than reading zero-filled slots.
    assert_eq!(wt.rounding(w_idx, &|j| (j == w_idx).then_some(I::point(1.0))), None);
}

/// A field is proven as a real number (docs/IR.md, Value rules): -(m + m x^2) / 2, m the least double, is
/// below 0 everywhere, and is said to keep that sign, though as computed it rounds to 0 for x within 0.7 of
/// 0. A 0 read is no sign, here as under a product by 0.5: bounds settle it, and these, rounded outward, reach
/// 0, so the box is not said solid and the sample is returned undecided.
#[test]
fn a_quotient_that_rounds_to_0_is_read_by_its_bounds_as_a_product_is() {
    let m = f64::from_bits(1);
    let bx = [I::new(-1.0, 1.0), I::new(-0.5, 0.5), I::new(-0.5, 0.5)];
    let ctx = Ctx::new(0.0, vec![]);
    let field = |halve: &dyn Fn(&mut Graph, crate::graph::NodeId) -> crate::graph::NodeId| {
        let mut g = Graph::new();
        let (x, k) = (g.var(Var::X), g.constant(m));
        let xx = g.un(UnOp::Square, x);
        let mxx = g.mul(k, xx);
        let sum = g.add(k, mxx);
        let n = g.neg(sum);
        let f = halve(&mut g, n);
        (g, f)
    };
    let fields = [
        field(&|g, n| {
            let two = g.constant(2.0);
            g.bin(BinOp::Div, n, two)
        }),
        field(&|g, n| {
            let half = g.constant(0.5);
            g.mul(n, half)
        }),
    ];
    for (g, f) in &fields {
        let t = Tape::new(g, *f);
        let pts = [[-1.0, 0.0, 0.0], [0.0; 3], [1.0, 0.0, 0.0]];
        let mut read = Vec::new();
        crate::eval::eval_points(&t, &ctx, &pts, &mut read);
        assert_eq!(read, [-m, 0.0, -m]);
        assert_eq!(shown(g, *f, bx), ((Sheet::One, 2), true, false));
        assert!(!crate::eval::eval_interval(&t, &ctx, bx, None).all_inside());
        assert_eq!(crate::sign::at(&t, &ctx, pts[1], read[1]), None);
        assert_eq!(crate::sign::drawn(&t, &ctx, &pts, &mut read, None), [pts[1]]);
    }
}

#[test]
fn emax_rate_rounds_outward_through_subnormals() {
    // emax(x+1, x+2) at x = 0 has true x-derivative (x+1 + x+2)/sqrt((x+1)^2 + (x+2)^2)
    // = 3/sqrt(5). Along direction [u, 1, 0] with u = f64::from_bits(1) the exact rate is
    // 3u/sqrt(5) ~= 1.342u, which rounds to the next subnormal above u (2u). A scalar
    // sqrt(2) * u product rounds back to u in subnormal arithmetic, leaving the reported
    // rate upper bound at u and undershooting the true derivative; the scaling must use
    // outward interval multiplication so the endpoint widens to at least 2u.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let (one, two) = (g.constant(1.0), g.constant(2.0));
    let a = g.add(x, one);
    let b = g.add(x, two);
    let f = g.bin(BinOp::Emax, a, b);
    let tape = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    let bx = [I::point(0.0); 3];
    let mut ch = vec![BOTH; tape.len()];
    crate::eval::eval_interval(&tape, &ctx, bx, Some(&mut ch));
    let grads = crate::eval::eval_interval_grad_every(&tape, &ctx, bx);
    let live = tape.live(&ch);
    let sheets = tape.sheets_live(&ch, &grads, live);
    let u = f64::from_bits(1);
    let rate = sheets.rate([u, 1.0, 0.0]);
    assert!(rate.hi >= 2.0 * u, "emax rate must round outward past exact 3u/sqrt(5), got hi={} (u={u})", rate.hi);
}

#[test]
fn nonfinite_intermediate_poisons_rate() {
    // U = (x + inf) - inf has a non-finite value enclosure under the graph's value rules.
    // F = max(min(U, x+1), x-1) is constant 0 on (-1, 1), so its true x-rate there is 0.
    // Chain-rule evaluation on the picked min/max branches reads a strictly-positive x-rate
    // of 1 from x+1 and x-1, which would wrongly certify monotonicity. A live intermediate
    // with a non-finite value enclosure must poison the rate so it is not strictly signed.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let inf = g.constant(f64::INFINITY);
    let xi = g.add(x, inf);
    let u = g.sub(xi, inf);
    let (one, m1) = (g.constant(1.0), g.constant(-1.0));
    let xp1 = g.add(x, one);
    let xm1 = g.add(x, m1);
    let mn = g.min(u, xp1);
    let f = g.max(mn, xm1);
    let tape = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    let bx = [I::new(-0.5, 0.5), I::point(0.0), I::point(0.0)];
    let mut ch = vec![BOTH; tape.len()];
    crate::eval::eval_interval(&tape, &ctx, bx, Some(&mut ch));
    let grads = crate::eval::eval_interval_grad_every(&tape, &ctx, bx);
    let live = tape.live(&ch);
    let sheets = tape.sheets_live(&ch, &grads, live);
    let rate = sheets.rate([1.0, 0.0, 0.0]);
    assert!(!(rate.lo > 0.0 || rate.hi < 0.0), "non-finite intermediate must not read a strictly-signed rate, got {rate:?}");
}

#[test]
fn a_tape_with_vars_is_the_same_function_of_what_they_replace() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (two, five) = (g.constant(2.0), g.constant(5.0));
    let a = g.mul(x, y);
    let b = g.add(z, two);
    let sum = g.add(a, b);
    let f = g.sub(sum, five);
    let t = Tape::new(&g, f);
    let at = |n| t.ssa.iter().position(|i| matches!((i.op, n), (Op::Bin(BinOp::Mul), 0) | (Op::Bin(BinOp::Add), 1))).unwrap();
    let cut = t.with_vars(&[(at(0), Var::Z), (at(1), Var::X)]);
    assert!(cut.len() < t.len() && cut.space_read() == [true, false, true], "{:?}", cut.ssa);
    let ctx = Ctx::new(0.0, vec![]);
    for p in [[1.0, 2.0, 3.0], [-4.0, 0.5, 7.0]] {
        let (a, b) = (p[0] * p[1], p[2] + 2.0);
        assert_eq!(eval_point(&cut, &ctx, [b, 0.0, a]), eval_point(&t, &ctx, p));
    }
}

#[test]
fn appended_instructions_read_the_tape_and_give_its_value() {
    use crate::tape::Ins;
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let f = g.sub(x, y);
    let t = Tape::new(&g, f);
    let (n, root) = (t.len() as u32, t.len() as u32 - 1);
    let ins = |op, a, b| Ins { op, out: 0, a, b, c: 0 };
    let more = [ins(Op::Const(3.0), 0, 0), ins(Op::Bin(BinOp::Max), root, n)];
    let longer = t.appended(&more);
    assert_eq!(longer.len(), t.len() + 2);
    assert!(longer.fixed[n as usize] && !longer.fixed[n as usize + 1]);
    let ctx = Ctx::new(0.0, vec![]);
    assert_eq!(eval_point(&longer, &ctx, [9.0, 2.0, 0.0]), 7.0);
    assert_eq!(eval_point(&longer, &ctx, [1.0, 2.0, 0.0]), 3.0);
    let b = [I::new(0.0, 1.0), I::new(2.0, 2.0), I::point(0.0)];
    assert_eq!(eval_interval_clamped(&longer, &ctx, b, &[], &mut Vec::new()), Some(I::point(3.0)));
}

/// `Tape::sample_cone` reads no box: where it finds no bound, `Tape::rounding` finds none over a box each
/// operation is at its best in, and where it finds a cone, that box has a bound. An operation one of
/// them comes to bound and the other does not fails here.
#[test]
fn a_tape_knows_without_a_box_that_none_bounds_its_rounding() {
    let ctx = Ctx::new(0.0, vec![]);
    let bx = [I::new(1.0, 2.0); 3];
    let bounded = |g: &Graph, f| {
        let t = Tape::new(g, f);
        let mut vals = Vec::new();
        eval_interval_clamped(&t, &ctx, bx, &[], &mut vals);
        let over = t.rounding(t.len() - 1, &|j| Some(vals[j])).is_some();
        let cone = t.sample_cone();
        assert_eq!(cone.is_some(), over, "{:?}", t.ssa.last().unwrap().op);
        assert_eq!(cone.is_some_and(|c| t.sample_rounding(&c, &vals).0.is_finite()), over);
        over
    };
    let mut unbounded = Vec::new();
    for op in UnOp::ALL {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let f = g.un(op, x);
        if !bounded(&g, f) {
            unbounded.push(format!("{op:?}"));
        }
    }
    for op in [BinOp::Add, BinOp::Sub, BinOp::Mul, BinOp::Div, BinOp::Min, BinOp::Max, BinOp::Atan2, BinOp::Pow, BinOp::Emax] {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let f = g.bin(op, x, y);
        if !bounded(&g, f) {
            unbounded.push(format!("{op:?}"));
        }
    }
    assert_eq!(unbounded, ["Exp", "Ln", "Tan", "Pow"]);
    // An atan2 of an operand a sum rounded is bounded here, right of its cut, and is told from one of
    // operands as read; a floor's value is an integer, exact, whatever its operand's rounding.
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let sum = g.add(x, y);
    let turned = g.bin(BinOp::Atan2, sum, x);
    assert!(bounded(&g, turned));
    let whole = g.un(UnOp::Floor, sum);
    let stepped = g.bin(BinOp::Atan2, whole, x);
    let as_read = g.bin(BinOp::Atan2, y, x);
    for (f, rounded) in [(turned, true), (stepped, false), (as_read, false)] {
        let t = Tape::new(&g, f);
        assert_eq!(t.sample_cone().map(|cone| t.sample_turned(&cone)), Some(rounded));
    }
    // A corner's reach has none, nor has what reads it; a select between it and a sum has none either.
    let one = g.constant(1.0);
    let guard = g.constant(-1.0);
    let reach = g.corner_reach(x, y, one, guard);
    let past = g.add(reach, x);
    assert!(!bounded(&g, reach) && !bounded(&g, past));
    let picked = g.select(x, past, sum);
    assert!(!bounded(&g, picked));
}

/// An atan2 of operands that are rounded is bounded where their bounds, widened by their errors, keep off
/// its cut (y = 0, x <= 0) and the origin, and by no less than it rounds by: `(k + y) - k` reads y to a
/// multiple of k's ulp, and the angle of two such is held against the angle of y and x themselves. Across
/// the cut the two are a turn apart, and there is no bound.
#[test]
fn an_atan2_of_rounded_operands_is_bounded_off_its_cut() {
    use crate::graph::NodeId;
    let ctx = Ctx::new(0.0, vec![]);
    let angle = |read: &dyn Fn(&mut Graph, NodeId) -> NodeId| {
        let mut g = Graph::new();
        let (y, x) = (g.var(Var::Y), g.var(Var::X));
        let (yr, xr) = (read(&mut g, y), read(&mut g, x));
        let f = g.bin(BinOp::Atan2, yr, xr);
        Tape::new(&g, f)
    };
    let through = |k: f64| {
        move |g: &mut Graph, v: NodeId| {
            let k = g.constant(k);
            let up = g.add(k, v);
            g.sub(up, k)
        }
    };
    let bound = |t: &Tape, [x, y]: [I; 2]| {
        let mut vals = Vec::new();
        eval_interval_clamped(t, &ctx, [x, y, I::point(0.0)], &[], &mut vals);
        t.rounding(t.len() - 1, &|j| Some(vals[j]))
    };
    // The farthest a read is from the real angle: over a lattice of the box, n steps a side, and at each
    // of its coordinates the midpoint of the two multiples of `ulp` about it, where a read rounds either
    // way, with the doubles beside that; of half an ulp too, a sum under k having half k's ulp.
    let worst = |t: &Tape, b: [I; 2], n: usize, ulp: f64| {
        let along = |r: I| {
            let lattice = (0..=n).map(move |i| r.lo + (r.hi - r.lo) * (i as f64 / n as f64));
            let ties = lattice.clone().flat_map(move |v| {
                [ulp, 0.5 * ulp].into_iter().flat_map(move |ulp| {
                    let tie = ((v / ulp).floor() + 0.5) * ulp;
                    [tie.next_down(), tie, tie.next_up()]
                })
            });
            lattice.chain(ties).filter(move |&v| r.contains(v)).collect::<Vec<f64>>()
        };
        let (xs, ys) = (along(b[0]), along(b[1]));
        let off = |x: f64, y: f64| (eval_point(t, &ctx, [x, y, 0.0]) - crate::graph::bin_f64(BinOp::Atan2, y, x)).abs();
        xs.iter().flat_map(|&x| ys.iter().map(move |&y| off(x, y))).fold(0.0, f64::max)
    };
    let (k, ulp) = (2f64.powi(44), 2f64.powi(-8));
    let t = angle(&through(k));
    let off_the_cut = [
        // Right of the y axis and across the x axis; above the x axis and across the y axis; below it.
        [I::new(0.5, 2.0), I::new(-1.0, 1.0)],
        [I::new(-1.0, 1.0), I::new(0.5, 2.0)],
        [I::new(-1.0, 1.0), I::new(-2.0, -0.5)],
        // Left of the y axis, beside the cut: above it, and below.
        [I::new(-2.0, -0.5), I::new(0.0625, 1.0)],
        [I::new(-2.0, -0.5), I::new(-1.0, -0.0625)],
        // Near the origin, where a step turns the angle most.
        [I::new(0.03125, 0.0625), I::new(-0.03125, 0.03125)],
    ];
    for b in off_the_cut {
        let e = bound(&t, b).unwrap_or_else(|| panic!("{b:?}: no bound"));
        let w = worst(&t, b, 32, ulp);
        assert!(w <= e, "{b:?}: bounded {e:e}, off by {w:e}");
        // A read is off by half an ulp of k at most: the angle has moved, by no turn.
        assert!(w > 1e-4 && e < 0.3, "{b:?}: bounded {e:e}, off by {w:e}");
    }
    let on_the_cut = [
        // Across the cut; about the origin; a corner at the origin.
        [I::new(-2.0, -0.5), I::new(-1.0, 1.0)],
        [I::new(-0.5, 0.5), I::new(-0.5, 0.5)],
        [I::new(0.0, 1.0), I::new(0.0, 1.0)],
        // Beside the cut by less than y's error, above and below; on it, at either zero.
        [I::new(-2.0, -0.5), I::new(ulp / 2.0, 1.0)],
        [I::new(-2.0, -0.5), I::new(-1.0, -ulp / 2.0)],
        [I::new(-2.0, -0.5), I::point(0.0)],
        [I::new(-2.0, -0.5), I::new(-0.0, 0.0)],
        // Right of the y axis by less than x's error.
        [I::new(ulp / 2.0, 1.0), I::new(-1.0, 1.0)],
    ];
    for b in on_the_cut {
        assert_eq!(bound(&t, b), None, "{b:?}");
    }
    // Why: y = -ulp / 4 is read as 0, on the cut's upper side, a turn from the real angle below it.
    let (below, read) = (crate::graph::bin_f64(BinOp::Atan2, -ulp / 4.0, -1.0), eval_point(&t, &ctx, [-1.0, -ulp / 4.0, 0.0]));
    assert!(read == std::f64::consts::PI && below < -3.0, "{read} {below}");
    // Operands as read are the real operands: bounded on the cut too, where either zero is the one zero.
    let as_read = angle(&|_, v| v);
    let library = 4.0 * (std::f64::consts::PI.next_up() - std::f64::consts::PI);
    assert_eq!(bound(&as_read, [I::new(-2.0, -0.5), I::new(-1.0, 1.0)]), Some(library));
    assert_eq!(eval_point(&as_read, &ctx, [-1.0, -0.0, 0.0]), std::f64::consts::PI);
    // Errors of 2^8: bounded only that far and more from the y axis.
    let far = angle(&through(2f64.powi(60)));
    let b = [I::new(4096.0, 8192.0), I::new(-1024.0, 1024.0)];
    let (e, w) = (bound(&far, b).unwrap(), worst(&far, b, 32, 256.0));
    assert!(w <= e && w > 1e-3 && e < 0.3, "bounded {e:e}, off by {w:e}");
    assert_eq!(bound(&far, [I::new(128.0, 8192.0), I::new(-1024.0, 1024.0)]), None);
    // Subnormal operands halved: a half of the least double rounds away, a tenth of a radian here, though
    // nothing either reads is rounded. Each product's error is the least double, and bounded so.
    let m = f64::from_bits(1);
    let halved = angle(&|g, v| {
        let half = g.constant(0.5);
        g.mul(v, half)
    });
    let b = [I::new(8.0 * m, 16.0 * m), I::new(-16.0 * m, 16.0 * m)];
    let (e, w) = (bound(&halved, b).unwrap(), worst(&halved, b, 32, 2.0 * m));
    assert!(w <= e && w > 0.05 && e < 3.0, "bounded {e:e}, off by {w:e}");
    assert_eq!(bound(&halved, [I::new(m, 16.0 * m), I::new(-16.0 * m, 16.0 * m)]), None);
}

/// A select whose condition no rounding is bounded for (a corner's reach decides a fillet's fill) leaves
/// the tape without a bound, and with two sides that have one: the tape with the select taken each way.
/// Each point's value is one side's. A value of no bound read as a value, not only to choose, has no
/// sides, nor has a tape with more such selects than `SWITCHES`.
#[test]
fn a_tape_switched_by_what_no_rounding_bounds_has_a_side_each_way() {
    use std::borrow::Cow;
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (one, guard, least) = (g.constant(1.0), g.constant(-1.0), g.constant(1e-6));
    // A wall (x < 0) on a floor (y < 0), their corner filled to radius 1 where the reach says.
    let reach = g.corner_reach(x, y, one, guard);
    let fill = g.sub(least, reach);
    let sharp = g.min(x, y);
    let (u, v) = (g.sub(one, x), g.sub(one, y));
    let far = g.bin(BinOp::Emax, u, v);
    let round = g.sub(one, far);
    let filleted = g.select(fill, round, sharp);
    let t = Tape::new(&g, filleted);
    assert!(t.sample_cone().is_none());
    let sides = t.sample_sides().unwrap();
    assert_eq!(sides.len(), 2);
    for (side, cone) in &sides {
        assert!(matches!(side, Cow::Owned(_)) && !side.ssa.iter().any(|i| matches!(i.op, Op::CornerReach(..) | Op::Select)));
        assert_eq!(side.sample_cone().as_ref(), Some(cone));
    }
    let (mut filled, mut left) = (0, 0);
    for i in 0..=40 {
        for j in 0..=40 {
            let p = [-1.5 + 0.1 * i as f64, -1.5 + 0.1 * j as f64, 0.0];
            let (v, s) = (eval_point(&t, &ctx, p), [0, 1].map(|k| eval_point(&sides[k].0, &ctx, p)));
            let fills = eval_point(&Tape::new(&g, fill), &ctx, p) < 0.0;
            assert_eq!(v.to_bits(), s[if fills { 0 } else { 1 }].to_bits(), "{p:?}");
            filled += fills as usize;
            left += !fills as usize;
        }
    }
    assert!(filled > 100 && left > 100, "{filled} {left}");
    // A tape with a bound is its own one side, as is one whose atan2 reads a rounded operand.
    let sum = g.add(x, y);
    let turned = g.bin(BinOp::Atan2, sum, x);
    for f in [sum, turned] {
        let t = Tape::new(&g, f);
        let sides = t.sample_sides().unwrap();
        assert!(sides.len() == 1 && matches!(&sides[0].0, Cow::Borrowed(side) if std::ptr::eq(*side, &t)));
        assert_eq!(Some(&sides[0].1), t.sample_cone().as_ref());
    }
    // The reach read as a value, alone or under a select a bounded value switches: no sides.
    let past = g.add(reach, x);
    let picked = g.select(x, past, sum);
    let scaled = g.mul(filleted, reach);
    for f in [reach, past, picked, scaled] {
        assert!(Tape::new(&g, f).sample_sides().is_none());
    }
    // Any condition without a bound switches so (an exponential's); two switches are four sides,
    // three none.
    let grown = g.un(UnOp::Exp, x);
    let over = g.sub(grown, one);
    let by_growth = g.select(over, y, z);
    assert_eq!(Tape::new(&g, by_growth).sample_sides().map(|s| s.len()), Some(2));
    let other = g.corner_reach(y, z, one, guard);
    let fill_other = g.sub(least, other);
    let twice = g.select(fill_other, filleted, z);
    let t = Tape::new(&g, twice);
    let sides = t.sample_sides().unwrap();
    assert_eq!(sides.len(), 4);
    let at = [-0.2, -0.3, -0.1];
    let reads: Vec<f64> = sides.iter().map(|(side, _)| eval_point(side, &ctx, at)).collect();
    assert_eq!(reads, [1.0 - crate::graph::bin_f64(BinOp::Emax, 1.0 - at[0], 1.0 - at[1]), -0.3, -0.1, -0.1]);
    let thrice = g.select(over, twice, x);
    assert!(Tape::new(&g, thrice).sample_sides().is_none());
}
