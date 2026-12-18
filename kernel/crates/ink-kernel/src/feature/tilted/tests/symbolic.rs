use super::super::{Exact, Form, coplanar, parallel};
use super::{circle, takes_shortcut};
use crate::test_fields::B;
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, Var};
use ink_core::interval::I;
use ink_core::interval::{cross_o, dot_o};
use std::sync::Arc;

/// The form a x + b y + c z.
fn form(c: [f64; 3]) -> Form {
    Form { exact: c.map(|c| Exact::constant(c).unwrap()), bound: c.map(I::point) }
}

#[test]
/// S1: a form is off an axis or a plane exactly or not at all, however little it is off and
/// however its bounds round.
fn a_hair_off_is_told_exactly() {
    let holds_zero = |i: I| i.lo <= 0.0 && 0.0 <= i.hi;
    let [x_less_y, x_and_y, z] = [[1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(form);
    let axis = [0.4, -0.3, 0.8];
    assert!(parallel(&form(axis.map(|c| 4.0 * c)), &form(axis)));
    assert!(!parallel(&form([4.0 * axis[0] + 1e-14, 4.0 * axis[1], 4.0 * axis[2]]), &form(axis)));
    assert!(coplanar(&x_less_y, &z, &form([3.0, -3.0, 0.5])));

    // (1 + u)^2 - (1 + 2u) = u^2 = 2^-104, which a product rounded to a float loses.
    let u = f64::EPSILON;
    assert!(!parallel(&form([1.0 + u, 1.0 + 2.0 * u, 0.0]), &form([1.0, 1.0 + u, 0.0])));

    // With d = 2^-54, (x - y) + d x is off the plane square to x + y by d, and
    // (x + y) + d x off the axis by d. 1 + d is no float: its bounds are [1, 1 + 2^-52], and
    // each test on bounds holds 0.
    let d = form([2f64.powi(-54), 0.0, 0.0]);
    let (profile, span) = (x_less_y.sum(&d, false).unwrap(), x_and_y.sum(&d, false).unwrap());
    assert!(profile.bound[0].lo < profile.bound[0].hi && span.bound[0].lo < span.bound[0].hi);
    assert!(holds_zero(dot_o(&profile.bound, &x_and_y.bound)) && cross_o(&span.bound, &x_and_y.bound).into_iter().all(holds_zero));
    assert!(!parallel(&span, &x_and_y), "a span a hair off the axis");
    assert!(!coplanar(&profile, &x_less_y, &z), "a profile a hair off its plane");
    assert!(coplanar(&profile, &z, &profile) && parallel(&span, &span));
}

#[test]
/// S1b: no bit of a product is dropped, across all the floats there are.
fn a_sum_of_products_keeps_every_bit() {
    // f . g = 4 + 2^-126 - 2^-126 = 4, and over the 2^126 its small terms are counted
    // in the 4 takes 129 bits.
    let e = 2f64.powi(-63);
    let (f, g) = (form([2.0, e, e]), form([2.0, e, -e]));
    let dot = (0..3).try_fold(Exact::default(), |s, k| s.sum(&f.exact[k].product(&g.exact[k])?, false)).unwrap();
    assert!(dot.0 == Exact::constant(4.0).unwrap().0);
    // The same sum as a determinant: p x q = -2 g, so |f p q| = -2 f . g = -8.
    let (p, q) = (form([e, -2.0, 0.0]), form([e, 0.0, 2.0]));
    assert!(!coplanar(&f, &p, &q));
    assert!(coplanar(&p.sum(&q, false).unwrap(), &p, &q));
    assert!(!parallel(&f, &g));

    let (big, small) = (f64::MAX, f64::MIN_POSITIVE);
    assert!(parallel(&form([big, small, 0.0]), &form([0.5 * big, 0.5 * small, 0.0])));
    assert!(!parallel(&form([big, small, 0.0]), &form([0.5 * big, (0.5 * small).next_up(), 0.0])));
    assert!(!parallel(&form([big, 5e-324, 0.0]), &form([big, 1e-323, 0.0])));
}

#[test]
/// S4: the time guard must detect distinct endpoints even when no float midpoint exists.
fn adjacent_float_time_span_detected() {
    let lo = 1.0f64;
    let hi = lo.next_up();
    assert!(lo < hi, "endpoints are distinct");
    let mid = ink_core::eval::span_mid((lo, hi));
    assert!(!(lo < mid && mid < hi), "no representable midpoint");
    let tape = {
        let mut b = B::new();
        let t = b.v(Var::T);
        let c = b.c(1.0);
        let f = b.bin(BinOp::Sub, t, c);
        b.tape(f)
    };
    let mut ctx = Ctx::new(0.0, vec![]);
    ctx.t = lo;
    ctx.t_span = Some((lo, hi));
    assert!(crate::scope::spans_t(&tape, &ctx), "S4: adjacent-float time span must be detected");
}

#[test]
/// S4: `read_params` and `spans_t` must scan forms recursively, not just one level deep.
fn grandchild_forms_scanned_for_params_and_t() {
    let simple_tape = |var: Var| {
        let mut b = B::new();
        let a = b.v(var);
        let c = b.c(0.0);
        let f = b.bin(BinOp::Sub, a, c);
        b.tape(f)
    };

    // Neither the top tape nor its direct form reads the ranged input.
    let nested_tape = |var| {
        let mut middle = simple_tape(Var::X);
        middle.forms.push(Arc::new(simple_tape(var)));
        let mut top = simple_tape(Var::X);
        top.forms.push(Arc::new(middle));
        top
    };
    let top = nested_tape(Var::T);
    let mut ctx = Ctx::new(0.0, vec![]);
    ctx.t_span = Some((0.0, 1.0));
    assert!(crate::scope::spans_t(&top, &ctx), "S4: spans_t must find Var::T in a grandchild form");

    let top_p = nested_tape(Var::Param(0));
    let mut ctx_p = Ctx::new(0.0, vec![0.5]);
    ctx_p.p_spans = ink_core::eval::ParamSpans::new([(0, (0.0, 1.0))]);
    assert!(!crate::scope::read_params(&top_p, &ctx_p).is_empty(), "S4: read_params must find Param(0) in a grandchild form");
}

#[test]
fn repeated_squaring_keeps_monomials_bounded() {
    let mut b = B::new();
    let mut a = b.0.within(0.5, 1.0, 0.75, 1);
    for _ in 0..30 {
        a = b.bin(BinOp::Mul, a, a);
        // Check each prefix so a regression stops at the first oversized key.
        let t = b.tape(a);
        let l = super::super::Linear::of(&t).unwrap();
        assert!(l.value.last().unwrap().as_ref().unwrap().exact.0.keys().all(|m| m.len() <= Exact::DEGREE));
    }
}

#[test]
fn affine_offsets_exhaust_the_query_wide_symbolic_budget() {
    let mut b = B::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let mut s = b.bin(BinOp::Add, x, y);
    let a = b.c(1.0f64.next_up());
    let d = b.c(f64::from_bits(1.0f64.to_bits() + 3));
    for _ in 0..76 {
        s = b.bin(BinOp::Mul, s, a);
        s = b.bin(BinOp::Div, s, d);
    }
    let one = b.c(1.);
    for id in 0..6 {
        let atom = b.0.within(1., 1.0f64.next_up(), 1., id);
        let factor = b.bin(BinOp::Add, one, atom);
        s = b.bin(BinOp::Mul, s, factor);
    }
    let prefix = super::super::Linear::of(&b.tape(s)).unwrap();
    for c in &prefix.form.last().unwrap().as_ref().unwrap().exact[..2] {
        assert_eq!(c.0.len(), 64);
        assert!(c.0.values().all(|q| q.numer().bits().min(q.denom().bits()) >= 3900));
    }
    let offset = b.c(2f64.powi(-20));
    for i in 1..=10_000 {
        s = b.bin(BinOp::Add, s, offset);
        if i == 32 {
            // Catch an unbounded implementation before it tries to retain the full chain.
            assert!(super::super::Linear::of(&b.tape(s)).is_none());
        }
    }
    let u = b.bin(BinOp::Sub, x, y);
    let (profile, caps) = (circle(&mut b, u, z, 0., 0., 1.), b.slab(s, 0., 64.));
    let f = b.bin(BinOp::Emax, profile, caps);
    let t = Arc::new(b.tape(f));
    assert!(t.len() >= 10_000);
    assert!(!takes_shortcut(&t, [-2.; 3], [2.; 3], 16.));
}
