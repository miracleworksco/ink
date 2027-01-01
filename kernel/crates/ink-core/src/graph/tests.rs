use super::{BinOp, Fingerprint, Graph, Node, NodeId, UnOp, Var, bin_f64, dun, un_f64};

#[test]
fn a_number_known_within_bounds_is_read_over_them() {
    use crate::eval::{Ctx, eval_interval, eval_point};
    use crate::interval::I;
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let k = g.within(1.0, 2.0, 1.5, 1);
    let two = g.constant(2.0);
    let k2 = g.mul(k, two);
    let f = g.sub(x, k2);
    let t = crate::tape::Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    let p = I::point(0.0);
    assert_eq!(eval_interval(&t, &ctx, [p, p, p], None), I::new(-4.0, -2.0));
    assert_eq!(eval_point(&t, &ctx, [0.0; 3]), -3.0);
    let d = g.diff(f, Var::X);
    assert_eq!(g.as_const(d), Some(1.0));
    assert_eq!(g.within(1.0, 1.0, 1.0, 2), g.constant(1.0));
}

#[test]
fn numbers_known_within_the_same_bounds_are_two_numbers() {
    use crate::eval::{Ctx, eval_interval};
    use crate::interval::I;
    let mut g = Graph::new();
    let (a, b) = (g.within(1.0, 2.0, 1.5, 1), g.within(1.0, 2.0, 1.5, 2));
    assert_eq!(g.within(1.0, 2.0, 1.5, 1), a);
    assert_ne!(a, b);
    let d = g.sub(a, b);
    assert_eq!(g.as_const(d), None);
    let t = crate::tape::Tape::new(&g, d);
    let p = I::point(0.0);
    assert_eq!(eval_interval(&t, &Ctx::new(0.0, vec![]), [p, p, p], None), I::new(-1.0, 1.0));
    let z = g.sub(a, a);
    assert_eq!(g.as_const(z), Some(0.0));
}

#[test]
fn sealed_names_change_the_fingerprint() {
    let print = |sealed: bool| {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let r = if sealed { g.tag_opaque("f", x) } else { g.tag("f", x) };
        let mut fp = Fingerprint::default();
        g.fingerprint(&[r], &[], true, &mut fp);
        fp.value()
    };
    assert_ne!(print(true), print(false));
}

#[test]
fn a_sum_of_two_params_has_one_key_whatever_their_order() {
    let key = |q_first: bool| {
        let mut g = Graph::new();
        let (p, q) = if q_first {
            let q = g.var(Var::Param(1));
            (g.var(Var::Param(0)), q)
        } else {
            let p = g.var(Var::Param(0));
            (p, g.var(Var::Param(1)))
        };
        let (sp, sq) = if q_first {
            let sq = g.un(UnOp::Sin, q);
            (g.un(UnOp::Sin, p), sq)
        } else {
            let sp = g.un(UnOp::Sin, p);
            (sp, g.un(UnOp::Sin, q))
        };
        let sum = g.add(sp, sq);
        let root = g.sub(p, sum);
        let tape = crate::tape::Tape::new(&g, root);
        let ctx = crate::eval::Ctx::new(0.0, vec![0.25, 0.5]);
        let names = crate::tape::Names::of(&[&tape], &ctx);
        let mut fp = Fingerprint::default();
        tape.fingerprint(&mut fp, &names);
        fp.value()
    };
    assert_eq!(key(false), key(true));
}

#[test]
fn a_sum_of_two_unread_params_has_one_key_whatever_their_order() {
    let key = |q_first: bool| {
        let mut g = Graph::new();
        let (kp, kq) = if q_first { (1, 0) } else { (0, 1) };
        g.name_param(kp, "p");
        g.name_param(kq, "q");
        let (sp, sq) = if q_first {
            let q = g.var(Var::Param(kq));
            let sq = g.un(UnOp::Sin, q);
            let p = g.var(Var::Param(kp));
            (g.un(UnOp::Sin, p), sq)
        } else {
            let p = g.var(Var::Param(kp));
            let sp = g.un(UnOp::Sin, p);
            let q = g.var(Var::Param(kq));
            (sp, g.un(UnOp::Sin, q))
        };
        let root = g.add(sp, sq);
        let tape = crate::tape::Tape::new(&g, root);
        let mut values = vec![0.0; 2];
        (values[kp as usize], values[kq as usize]) = (0.25, 0.5);
        let ctx = crate::eval::Ctx::new(0.0, values);
        let names = crate::tape::Names::of(&[&tape], &ctx);
        let mut fp = Fingerprint::default();
        tape.fingerprint(&mut fp, &names);
        assert!(ctx.fingerprint(&mut fp, &names));
        fp.value()
    };
    assert_eq!(key(false), key(true));
}

#[test]
fn nested_ties_are_ordered_from_the_inside_out() {
    let key = |zz_first: bool| {
        let mut g = Graph::new();
        for (k, n) in ["p", "zz", "q", "r"].iter().enumerate() {
            g.name_param(k as u32, n);
        }
        let (p, zz) = if zz_first {
            let zz = g.var(Var::Param(1));
            (g.var(Var::Param(0)), zz)
        } else {
            let p = g.var(Var::Param(0));
            (p, g.var(Var::Param(1)))
        };
        let (q, r) = (g.var(Var::Param(2)), g.var(Var::Param(3)));
        let pz = g.add(p, zz);
        let qr = g.add(q, r);
        let (a, b) = (g.un(UnOp::Sin, pz), g.un(UnOp::Sin, qr));
        let sum = g.add(a, b);
        let x = g.var(Var::X);
        let root = g.sub(x, sum);
        let tape = crate::tape::Tape::new(&g, root);
        let ctx = crate::eval::Ctx::new(0.0, vec![0.1, 0.2, 0.3, 0.4]);
        let names = crate::tape::Names::of(&[&tape], &ctx);
        let mut fp = Fingerprint::default();
        tape.fingerprint(&mut fp, &names);
        assert!(ctx.fingerprint(&mut fp, &names));
        fp.value()
    };
    assert_eq!(key(false), key(true));
}

/// glibc's libm differs in the last bit here by CPU: 1e16 (sin p + 0.3775...)
/// would be 0 or -0.56, proving a model empty on one machine only.
#[test]
fn library_functions_are_the_same_on_every_machine() {
    let p = -21.60398819379739;
    assert_eq!(un_f64(UnOp::Sin, p), -0.3775604968083285);
    assert_eq!(un_f64(UnOp::Sin, -1499.931286), 0.9839855162426463);
    assert_eq!(un_f64(UnOp::Cos, -1499.877923), -0.23047820418116294);
    assert_eq!(un_f64(UnOp::Tan, -1499.88304), -4.320450143326324);
    assert_eq!(bin_f64(BinOp::Atan2, -1499.548242, 1.0), -1.5701294593852633);
    assert_eq!(un_f64(UnOp::Exp, -2.142849832857143), 0.11732002370048947);
    assert_eq!(un_f64(UnOp::Ln, 1499.959064), 7.313193096051238);
    assert_eq!(dun(UnOp::Sin, -1499.931286).0, 0.9839855162426463);
    let mut g = Graph::default();
    let c = g.constant(-1499.931286);
    let s = g.un(UnOp::Sin, c);
    assert_eq!(g.as_const(s), Some(0.9839855162426463));
    let r = crate::interval::un(UnOp::Exp, crate::interval::I::point(-2.142849832857143));
    assert_eq!(r, crate::interval::widen(crate::interval::I::point(0.11732002370048947), 4));
}

#[test]
fn a_rewrite_keeps_a_promise_only_where_it_still_holds() {
    use crate::eval::{Ctx, eval_interval_grad};
    use crate::interval::{I, lipschitz};
    let slope = |g: &Graph, f: NodeId| {
        let t = crate::tape::Tape::new(g, f);
        lipschitz(&eval_interval_grad(&t, &Ctx::new(0.0, vec![0.5]), [I::new(-1.0, 1.0); 3]))
    };
    let mut g = Graph::new();
    let (x, p, t) = (g.var(Var::X), g.var(Var::Param(0)), g.var(Var::T));
    let (one, k) = (g.constant(1.0), g.constant(1000.0));
    let d = g.sub(x, p);
    let f = g.lipschitz(d, one);
    let kx = g.mul(k, x);
    let warped = g.subst(f, &[(Var::Param(0), kx)]);
    let replaced = g.replace(f, &[(p, kx)].into());
    assert!(slope(&g, warped) >= 999.0 && slope(&g, replaced) >= 999.0);
    let (c, s) = (g.un(UnOp::Cos, p), g.un(UnOp::Sin, p));
    let (c2, s2) = (g.un(UnOp::Square, c), g.un(UnOp::Square, s));
    let sum = g.add(c2, s2);
    let e = g.mul(x, sum);
    let f2 = g.lipschitz(e, one);
    let swapped = g.replace(f2, &[(c2, k)].into());
    assert!(slope(&g, swapped) >= 1000.0);
    let two = g.constant(2.0);
    let (x2, t2) = (g.mul(two, x), g.mul(two, t));
    for w in [g.subst(f, &[(Var::X, x2)]), g.subst(f, &[(Var::Param(0), t2)]), g.replace(f, &[(x, x2)].into())] {
        assert!(matches!(g.nodes[w as usize], Node::Lipschitz(..)));
    }
}

#[test]
fn what_a_node_reads_is_known_without_walking_it() {
    let mut g = Graph::new();
    let (x, y, z, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z), g.var(Var::T));
    let (p, q) = (g.var(Var::Param(0)), g.var(Var::Param(1)));
    let (one, two) = (g.constant(1.0), g.constant(2.0));
    let xp = g.mul(x, p);
    let yt = g.add(y, t);
    let pq = g.sub(p, q);
    let s = g.select(pq, xp, yt);
    let l = g.lipschitz(s, two);
    let d = g.diff(xp, Var::X);
    // A corner's x, y and z are its frame's: a corner of t and p reads them; one of x, x only where it is.
    let tp = g.mul(t, p);
    let c1 = g.corner_reach(tp, one, two, one);
    let c2 = g.corner_reach(x, q, one, two);
    let zq = g.add(z, q);
    let c3 = g.corner_reach(zq, y, xp, t);
    let r = g.real(pq);
    let dt = g.diff(yt, Var::T);
    let all = [x, y, z, t, p, q, one, xp, yt, pq, s, l, d, tp, c1, c2, zq, c3, r, dt];
    let preds: [&dyn Fn(Var) -> bool; 7] = [
        &|v| matches!(v, Var::X | Var::Y | Var::Z),
        &|v| v == Var::T,
        &|v| matches!(v, Var::X | Var::Y | Var::Z | Var::T),
        &|v| v == Var::Param(0),
        &|v| v == Var::Param(1),
        &|v| matches!(v, Var::T | Var::Param(_)),
        &|v| v == Var::Y,
    ];
    for &n in &all {
        for (i, pred) in preds.iter().enumerate() {
            assert_eq!(g.depends_on(n, pred), g.reads_dyn(n, pred, true), "node {n} {:?}, pred {i}", g.nodes[n as usize]);
            assert_eq!(g.value_depends_on(n, pred), g.reads_dyn(n, pred, false), "node {n} {:?}, pred {i}", g.nodes[n as usize]);
        }
        assert_eq!(g.depends_on_spatial(n), g.reads_dyn(n, preds[0], true));
        assert_eq!(g.depends_on_t(n), g.reads_dyn(n, preds[1], true));
        assert_eq!(g.depends_on_spatial_or_t(n), g.reads_dyn(n, preds[2], true));
        let read: Vec<u32> = (0..3).filter(|&k| g.depends_on(n, |v| v == Var::Param(k))).collect();
        assert_eq!(g.params_depended_on(n), read, "node {n} {:?}", g.nodes[n as usize]);
    }
    // A corner of y, moved, reads its frame's y alone: p, not q.
    let c4 = g.corner_reach(y, one, one, one);
    let (yp, xq) = (g.add(y, p), g.add(x, q));
    let moved = g.subst(c4, &[(Var::X, xq), (Var::Y, yp)]);
    assert!(matches!(g.nodes[moved as usize], Node::CornerReach(..)));
    assert!(g.depends_on(moved, |v| v == Var::Param(0)) && !g.depends_on(moved, |v| v == Var::Param(1)));
    assert_eq!(g.params_depended_on(moved), [0]);
    // A node pushed past `intern` is walked.
    let raw = g.nodes.len() as NodeId;
    g.nodes.push(Node::Bin(BinOp::Add, x, t));
    assert!(g.depends_on_t(raw) && g.depends_on_spatial(raw) && !g.depends_on(raw, |v| matches!(v, Var::Param(_))));
    assert!(g.params_depended_on(raw).is_empty());
    let raw_p = g.nodes.len() as NodeId;
    g.nodes.push(Node::Bin(BinOp::Add, xp, q));
    assert_eq!(g.params_depended_on(raw_p), [0, 1]);
}

#[test]
fn a_floats_ratio_is_its_exact_value_in_lowest_terms() {
    use crate::exact::Ratio;
    let mut vs = vec![
        0.0,
        -0.0,
        1.0,
        -1.0,
        0.1,
        0.5,
        3.0,
        1e-300,
        5e-324,
        -5e-324,
        2.2250738585072014e-308,
        1e30,
        1e38,
        1.7e38,
        1e300,
        f64::MAX,
        f64::MIN_POSITIVE,
        f64::NAN,
        f64::INFINITY,
        -f64::INFINITY,
    ];
    let mut s = 0x9e3779b97f4a7c15u64;
    for _ in 0..20000 {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        vs.push(f64::from_bits(s));
        vs.push((s % 100000) as f64 / 64.0);
        vs.push((s % 1000) as f64 * 1e-3);
    }
    vs.extend([2.0f64.powi(-75), 2.0f64.powi(-74), -2.0f64.powi(127), 2.0f64.powi(127)]);
    // Scale the float itself to an integer and let Ratio::new reduce it by gcd.
    let by_gcd = |v: f64| {
        if v == 0.0 {
            return Ratio::new(0, 1);
        }
        let shift = 1075u32.saturating_sub((v.abs().to_bits() >> 52) as u32);
        let d = 1i128.checked_shl(shift).filter(|&d| d > 0)?;
        let n = v * d as f64;
        let limit = 2.0f64.powi(127);
        if (-limit..limit).contains(&n) { Ratio::new(n as i128, d) } else { None }
    };
    for v in vs {
        assert_eq!(Ratio::of_f64(v), by_gcd(v), "{v:e}");
    }
}

#[test]
fn the_node_index_finds_each_node_by_its_key_through_collisions_and_growth() {
    use super::index::NodeIndex;
    // Keys stand in by id; `h` collides every id on four hashes, two sharing the
    // top half that places and tells them apart.
    let hashes = [0x00u64, 1 << 57, 0x8000_0000_0000_0000, 0x10];
    let h = |id: NodeId| hashes[id as usize % 4];
    let mut ix = NodeIndex::default();
    for id in 0..1000 {
        assert_eq!(ix.get(h(id), |m| m == id), None);
        assert_eq!(ix.get_or_insert(h(id), id, |m| m == id), None, "{id} new");
        assert_eq!(ix.get_or_insert(h(id), 5000, |m| m == id), Some(id), "{id} found, not put again");
    }
    assert_eq!(ix.len(), 1000);
    let copy = ix.clone();
    for id in 0..1000 {
        assert_eq!(ix.get(h(id), |m| m == id), Some(id));
        assert_eq!(copy.get(h(id), |m| m == id), Some(id));
    }
    assert_eq!(ix.get(h(1000), |m| m == 1000), None);
    // A tag that differs never asks `same`.
    assert_eq!(ix.get(1 << 60, |_| panic!("compared a node whose tag differs")), None);
}

#[test]
fn the_graph_index_keeps_one_node_per_key_and_exact_real_and_aliased_nodes_apart() {
    use crate::exact::{Exact, Ratio};
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let neg_zero = g.constant(-0.0);
    let zero = g.constant(0.0);
    assert_eq!(neg_zero, zero, "-0 is 0's node");
    assert_eq!(g.constant_value(zero).map(f64::to_bits), Some(0));
    let exact_zero = g.exact_number(-0.0);
    assert_ne!(exact_zero, zero, "an exact 0 is its own node");
    assert!(g.is_exact(exact_zero) && !g.is_exact(zero));
    assert_eq!(g.exact_number(0.0), exact_zero);
    assert_eq!(g.constant(0.0), zero, "the plain 0 is still found");
    let third = g.constant(1.0 / 3.0);
    let real = g.real_constant(third, Exact::of(Ratio { n: 1, d: 3 }));
    assert_ne!(real, third, "a real constant is its own node");
    assert_eq!(g.real_constant(third, Exact::of(Ratio { n: 1, d: 3 })), real);
    assert_eq!(g.constant(1.0 / 3.0), third);
    let p = g.var(Var::Param(0));
    let xp = g.add(x, p);
    let aliased = g.with_reads_of(x, p);
    assert_ne!(aliased, x, "x reading the param's motion is an alias");
    assert_eq!(g.var(Var::X), x, "an alias is never found by its key");
    assert_eq!(g.var_node(Var::X), Some(x));
    assert_eq!(g.var_node(Var::Y), None);
    assert_eq!(g.add(x, p), xp);
    let made = g.nodes.len();
    let mut ids = Vec::new();
    for k in 0..50_000 {
        let c = g.constant(k as f64 + 0.5);
        ids.push(g.mul(x, c));
    }
    let copy = g.clone();
    for k in 0..50_000 {
        let c = g.constant(k as f64 + 0.5);
        assert_eq!(g.mul(x, c), ids[k]);
    }
    assert_eq!(g.nodes.len(), made + 100_000, "every node found again, none made");
    let mut copy = copy;
    let c = copy.constant(7.5);
    assert_eq!(copy.mul(x, c), ids[7]);
    assert_eq!(copy.nodes.len(), g.nodes.len());
}

#[test]
fn spatial_subst_skips_fixed_subtrees_and_quick_cache_stays_exact() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let p = g.var(Var::Param(0));
    let t = g.var(Var::T);
    let z0 = g.constant(0.0);
    let c1 = g.constant(1.0);
    let cm1 = g.constant(-1.0);
    assert_eq!(g.constant(-0.0), z0);
    assert_eq!(g.constant(1.0), c1);
    assert_eq!(g.constant(-1.0), cm1);
    assert_eq!(g.var(Var::X), x);
    assert_eq!(g.var(Var::T), t);

    // Fixed non-partial subtree: (p + 1) * (p - 1), tagged.
    let pp1 = g.add(p, c1);
    let pm1 = g.add(p, cm1);
    let fixed_expr = g.mul(pp1, pm1);
    let tagged_fixed = g.tag("fixed-part", fixed_expr);
    let tagged_again = g.tag("fixed-part", fixed_expr);
    assert_eq!(tagged_fixed, tagged_again);

    // Spatial-only subst leaves fixed non-partial root unchanged in O(1).
    let shift = g.add(x, c1);
    assert_eq!(g.subst(tagged_fixed, &[(Var::X, shift)]), tagged_fixed);

    // Spatial expression combining fixed subtree + spatial coords + time.
    let xt = g.add(x, t);
    let prod = g.mul(tagged_fixed, xt);
    let expr = g.add(prod, y);
    let neg_y = g.neg(y);
    let warped = g.subst(expr, &[(Var::X, shift), (Var::Y, neg_y)]);
    let tp = crate::tape::Tape::new(&g, warped);
    let ctx = crate::eval::Ctx::new(2.5, vec![3.0]);
    let got = crate::eval::eval_point(&tp, &ctx, [4.0, 5.0, 0.0]);
    let expected = ((3.0 + 1.0) * (3.0 - 1.0)) * ((4.0 + 1.0) + 2.5) + (-5.0);
    assert_eq!(got, expected);

    // Strict mode partial op under fixed subtree is NOT skipped across strictness change.
    let neg1 = g.constant(-1.0);
    g.strict = true;
    let partial_fixed = g.un(UnOp::Sqrt, neg1);
    assert!(g.may_lack_a_result(partial_fixed));
    let sub_strict = g.subst(partial_fixed, &[(Var::X, shift)]);
    assert_eq!(sub_strict, partial_fixed);
    g.strict = false;
    let sub_relaxed = g.subst(partial_fixed, &[(Var::X, shift)]);
    assert_eq!(g.constant_value(sub_relaxed), Some(0.0));
}

#[test]
fn node_index_stores_zero_and_u32_max_through_growth() {
    use super::index::NodeIndex;
    let mut idx = NodeIndex::default();
    // Both h >> 32 == 0 and non-zero tags, at the exact NodeId boundaries 0 and u32::MAX.
    let entries: Vec<(u64, NodeId)> =
        vec![(0u64, NodeId::MAX), (1u64 << 32, 0), (0x1234_5678_0000_0000, NodeId::MAX - 1)].into_iter().chain((1u32..40).map(|k| ((k as u64 + 10) << 32 | k as u64, k))).collect();
    for &(h, id) in &entries {
        assert_eq!(idx.get_or_insert(h, id, |m| m == id), None);
    }
    assert_eq!(idx.len(), entries.len());
    for &(h, id) in &entries {
        assert_eq!(idx.get(h, |m| m == id), Some(id));
        assert_eq!(idx.get_or_insert(h, id, |m| m == id), Some(id));
    }
}

#[test]
fn a_large_graph_copy_interns_arithmetic_identically_and_can_grow_independently() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let angle = g.un(UnOp::Sin, x);
    let offset = g.add(angle, y);
    for i in 0..100_001 {
        g.constant(i as f64);
    }
    let mut h = g.clone();
    assert_eq!(h.nodes, g.nodes);
    assert_eq!(h.un(UnOp::Sin, x), angle);
    assert_eq!(h.add(angle, y), offset);
    let a = h.sub(angle, y);
    assert_eq!(h.nodes.len(), g.nodes.len() + 1);
    assert_eq!(g.sub(angle, y), a);
    assert_eq!(g.subst(offset, &[(Var::X, y)]), h.subst(offset, &[(Var::X, y)]));
}

#[test]
fn copies_finish_a_block_independently_and_resume_after_its_last_node() {
    let mut g = Graph::new();
    for i in 0..super::save::BLOCK - 1 {
        g.constant(i as f64);
    }
    let mut h = g.clone();
    let last = g.var(Var::X);
    assert_eq!(last, h.var(Var::Y));
    assert_ne!(g.shape(last), h.shape(last));

    let parts = g.save().unwrap();
    let mut restored = Graph::load(&|i, into| parts.get(i).map(|bytes| into.clone_from(bytes))).unwrap();
    let mut copy = restored.clone();
    assert!(std::ptr::eq(&copy.shapes[last as usize], &restored.shapes[last as usize]));
    let next = copy.var(Var::Y);
    assert_eq!(next, restored.var(Var::Z));
    assert_eq!(copy.shape(next), h.shape(last));
    assert_ne!(copy.shape(next), restored.shape(next));
}

/// A formula is known by what it says, whatever was made before it: a line added to a model changes no key of the rest.
#[test]
fn a_formula_is_known_alike_wherever_in_the_graph_it_is_made() {
    let known = |before: usize| {
        let mut g = Graph::new();
        (0..before).for_each(|i| _ = g.constant(100.5 + i as f64));
        let angle = g.constant(37.3);
        let [sin, cos] = g.turn_components(angle);
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let (a, b) = (g.bin_real(BinOp::Mul, x, cos), g.bin_real(BinOp::Mul, y, sin));
        let turned = g.bin_real(BinOp::Add, a, b);
        // Arithmetic on a number that only a varying term leaves: exact, or the band its rounding leaves.
        let same = g.sub(turned, turned);
        let third = g.constant(3.0);
        let shifted = g.add(same, third);
        let (seventh, root) = (g.constant(7.0), g.un(UnOp::Sqrt, shifted));
        let ratio = g.bin(BinOp::Div, root, seventh);
        let f = g.add(turned, ratio);
        assert!(before > 0 || g.nodes.iter().any(|n| matches!(n, Node::Within(..))));
        g.fingerprint_roots(&[f], &[], true)[0]
    };
    assert_eq!(known(0), known(5));
}

/// A graph written and read again is the one it was: the same nodes, and the same found or made of them after.
#[test]
fn a_graph_read_back_is_the_one_written_and_goes_on_as_it_would() {
    let mut g = Graph::new();
    let [x, y, z, t] = [Var::X, Var::Y, Var::Z, Var::T].map(|v| g.var(v));
    let (p, m) = (g.var(Var::Param(0)), g.marker(3));
    g.name_param(0, "p");
    let tenth = g.constant(0.1);
    let tenth = g.real_constant(tenth, crate::exact::Exact::of(crate::exact::Ratio::new(1, 10).unwrap()));
    let twice = g.mul(tenth, z);
    let turn = g.constant(17.0);
    let [s, c] = g.turn_components(turn);
    let speed = g.derivative(t, Var::T);
    let mut acc = g.mul(speed, m);
    // Past two blocks, so each is unpacked at its own place.
    for i in 0..60_000 {
        let k = g.constant(i as f64 * 0.37);
        let a = g.bin([BinOp::Sub, BinOp::Max, BinOp::Atan2][i % 3], if i % 2 == 0 { x } else { acc }, k);
        acc = g.un([UnOp::Abs, UnOp::Sin, UnOp::Square][i % 3], a);
    }
    let corner = g.corner_reach(x, y, p, twice);
    let some = [s, c, tenth, corner, acc].into_iter().fold(twice, |a, b| g.select(b, a, p));
    let body = g.tag_opaque("body", some);
    let moved = g.subst(body, &[(Var::X, y), (Var::Y, tenth)]);

    let parts = g.save().unwrap();
    assert!(parts.len() > 3);
    let read = |parts: &[Vec<u8>]| Graph::load(&|i, into: &mut Vec<u8>| parts.get(i).map(|p| into.clone_from(p)));
    let mut h = read(&parts).unwrap();
    let same = |g: &Graph, h: &Graph| {
        assert_eq!(format!("{:?}", g.nodes), format!("{:?}", h.nodes));
        assert_eq!((&g.shapes, &g.flags, &g.var_mask, &g.domains.of), (&h.shapes, &h.flags, &h.var_mask, &h.domains.of));
        assert_eq!((&g.tag_names, &g.param_names, &g.opaque, &g.corners), (&h.tag_names, &h.param_names, &h.opaque, &h.corners));
        assert_eq!((g.index.len(), g.wild(), g.rules()), (h.index.len(), h.wild(), h.rules()));
        assert_eq!(
            (0..g.nodes.len() as u32).map(|n| format!("{:?}", g.motion_reads(n))).collect::<Vec<_>>(),
            (0..h.nodes.len() as u32).map(|n| format!("{:?}", h.motion_reads(n))).collect::<Vec<_>>()
        );
    };
    same(&g, &h);
    let more = |g: &mut Graph| {
        let n = g.nodes.len();
        assert_eq!(g.subst(body, &[(Var::X, y), (Var::Y, tenth)]), moved);
        assert_eq!((g.tag("body", some), g.marker(3), g.derivative(t, Var::T)), (body, m, speed));
        assert_eq!(g.nodes.len(), n, "each was made before");
        assert!(matches!(g.construction(s), Node::Un(UnOp::Sin, _)));
        let again = g.subst(body, &[(Var::Z, acc)]);
        let named = g.tag("another", again);
        g.max(named, moved)
    };
    assert_eq!(more(&mut g), more(&mut h));
    same(&g, &h);
    // A grid is known by where it stands, so a graph of one is not written.
    let grid = std::sync::Arc::new(crate::grid::GridData::new([0.0; 3], 1.0, [2; 3], vec![0.0; 8]));
    g.grid(grid, [x, y, z]);
    assert!(g.save().is_none());
    // A part cut short, or gone, is no graph.
    for i in 0..parts.len() {
        let cut = |n: usize| [&parts[..i], &[parts[i][..n].to_vec()], &parts[i + 1..]].concat();
        assert!(read(&cut(0)).is_none() && read(&cut(parts[i].len() - 1)).is_none());
    }
    assert!(read(&parts[..parts.len() - 1]).is_none());
}

/// A shape is the same in another graph, its param and its `t` numbers there.
#[test]
fn a_grafted_shape_reads_the_same() {
    use crate::eval::{Ctx, eval_point};
    let mut g = Graph::new();
    let [x, y, z, t, p] = [Var::X, Var::Y, Var::Z, Var::T, Var::Param(0)].map(|v| g.var(v));
    let (one, moved) = (g.constant(1.0), g.add(x, t));
    let squares = [moved, y, z].map(|v| g.un(UnOp::Square, v)).into_iter().reduce(|a, b| g.add(a, b)).unwrap();
    let far = g.un(UnOp::Sqrt, squares);
    let ball = g.sub(far, p);
    let corner = g.corner_reach(ball, y, one, one);
    let grid = std::sync::Arc::new(crate::grid::GridData::new([0.0; 3], 1.0, [2; 3], (0..8u8).map(f32::from).collect()));
    let read = g.grid(grid, [y, z, moved]);
    let either = g.select(z, read, ball);
    let named = g.tag("part", either);
    let mut h = Graph::new();
    h.constant(7.0);
    let made = h.graft(&g, &[named, corner], Some(0.3), &[1.5]);
    for (from, to) in [named, corner].into_iter().zip(made) {
        assert!(!h.depends_on(to, |v| matches!(v, Var::T | Var::Param(_))));
        let (from, to) = (crate::tape::Tape::new(&g, from), crate::tape::Tape::new(&h, to));
        for i in 0..200 {
            let at = [0.7, 1.3, 1.9].map(|s: f64| 3.0 * (s * f64::from(i)).sin());
            let (a, b) = (eval_point(&from, &Ctx::new(0.3, vec![1.5]), at), eval_point(&to, &Ctx::new(0.0, vec![]), at));
            assert_eq!(a, b, "at {at:?}");
        }
    }
}

/// Frames set in one another at right angles multiply the bounds of a cosine that is all but 0. Past a few of them
/// the products are under what a model may say, and no question of the whole model was answered.
#[test]
fn the_bounds_of_frames_in_frames_are_not_numbers_the_model_said() {
    let mut g = Graph::new();
    let (angle, third) = (g.constant(90.0), g.constant(1.0 / 3.0));
    let [_, cos] = g.turn_components(angle);
    let slight = g.within(0.3, 0.4, 1.0 / 3.0, 7);
    let mut product = g.frame_bin(BinOp::Mul, cos, slight);
    for _ in 0..8 {
        product = g.frame_bin(BinOp::Mul, product, cos);
    }
    let (value, bound) = g.enclosed_constant(product).unwrap();
    assert!(value != 0.0 && value.abs() < 1e-120 && bound.contains(value), "{value:e} in {bound:?}");
    assert_eq!(g.wild(), None);
    let said = g.constant(1e-120);
    g.mul(said, third);
    assert_eq!(g.wild(), Some(1e-120), "one the model says still is");
}

#[test]
fn one_expression_but_for_its_params_reads_the_decimals_behind_its_floats() {
    use crate::exact::{Exact, Ratio};
    let mut g = Graph::default();
    let (x, plain) = (g.var(Var::X), g.constant(0.3));
    let [near, far] = [(3, 10), (3_000_000_000_000_000_001, 10_000_000_000_000_000_000)].map(|(n, d)| g.real_constant(plain, Exact::of(Ratio { n, d })));
    assert_eq!(g.constant_value(near), g.constant_value(far), "two decimals that are one float");
    assert!(!g.same_but_params(near, far, |_, _| true) && !g.same_but_params(near, plain, |_, _| true));
    let [a, again] = [0, 1].map(|k| {
        let u = g.var(Var::Param(k));
        g.add(x, u)
    });
    assert!(g.same_but_params(a, again, |_, _| true) && !g.same_but_params(a, again, |j, k| j == k), "its params stand for each other only where that is said");
}

/// A ball seen from a frame that moved, written there anew: a corner of it and a floor is read where the ball was, as every
/// other step is.
#[test]
fn a_corner_of_a_shape_written_anew_where_it_is_seen_from_is_the_same_corner() {
    let mut g = Graph::new();
    let [x, y, t] = [Var::X, Var::Y, Var::T].map(|v| g.var(v));
    let ball = |g: &mut Graph, at: NodeId| {
        let d = g.sub(x, at);
        let (d, h) = (g.un(UnOp::Square, d), g.un(UnOp::Square, y));
        let s = g.add(d, h);
        let s = g.un(UnOp::Sqrt, s);
        let r = g.constant(1.0);
        g.sub(s, r)
    };
    let (r, guard, zero) = (g.constant(0.5), g.constant(-1.0), g.constant(0.0));
    let here = ball(&mut g, t);
    let corner = g.corner_reach(here, y, r, guard);
    // From what rides with it, it stands.
    let there = ball(&mut g, zero);
    let gone = g.add(x, t);
    let seen = g.replace(corner, &[(x, gone), (here, there)].into());
    let (corner, seen) = (crate::tape::Tape::new(&g, corner), crate::tape::Tape::new(&g, seen));
    let mut filled = 0;
    for k in 0..200 {
        let ctx = crate::eval::Ctx::new(3.0 + 0.01 * k as f64, vec![]);
        let p = [0.6 + 0.01 * k as f64, 0.002 * k as f64, 0.0];
        let v = crate::eval::eval_point(&corner, &ctx, [p[0] + ctx.t, p[1], p[2]]);
        assert!((v - crate::eval::eval_point(&seen, &ctx, p)).abs() < 1e-12, "{p:?}");
        filled += (v > 0.0) as usize;
    }
    assert!(filled > 10 && filled < 190, "{filled}");
}
