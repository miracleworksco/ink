use super::read::Read;
use super::sets::{Ids, Set};
use super::volume::{UNIT, clip, cube, least, measure, most};
use super::*;
use ink_core::graph::UnOp;
use ink_core::graph::{Graph, NodeId, Var};

mod blends;
mod rounding;

const SIZE: f64 = 0.25;

/// lo <= v <= hi.
fn band(g: &mut Graph, v: NodeId, lo: f64, hi: f64) -> NodeId {
    let (a, b) = (g.constant(lo), g.constant(hi));
    let (l, u) = (g.sub(a, v), g.sub(v, b));
    g.max(l, u)
}

/// What is told of the sample at `mid`, counted as the field's own readings count it or as `share`.
fn told(g: &Graph, root: NodeId, mid: V3, share: Option<f64>) -> Option<V3> {
    let tape = Arc::new(Tape::new(g, root));
    let ctx = Ctx::new(0.0, Vec::new());
    let xis = [[0.0; 3]];
    let mut occ = occupied_spread(&tape, &ctx, &[mid], &xis, SIZE);
    if let Some(share) = share {
        occ[0].0 = share;
    }
    uncounted_in(&tape, &tape, &ctx, SIZE, &[mid], &xis, &occ).layer
}

/// A part above z = 0 and a layer 0.004 thick under it, its field a thousand times steeper:
/// no reading in the part or in the air below follows it.
fn parts(g: &mut Graph) -> (NodeId, NodeId) {
    let z = g.var(Var::Z);
    let layer = band(g, z, -0.004, 0.0);
    let steep = g.constant(1000.0);
    (g.neg(z), g.mul(steep, layer))
}

const MID: V3 = [0.3, 0.2, 0.02];

fn in_layer(p: Option<V3>) -> bool {
    p.is_some_and(|p| -0.004 < p[2] && p[2] < 0.0)
}

#[test]
fn a_layer_under_a_face_is_told_however_its_union_is_written() {
    let mut g = Graph::new();
    let (part, layer) = parts(&mut g);
    assert!(told(&g, part, MID, None).is_none(), "the part alone");
    let plain = g.min(part, layer);
    assert!(in_layer(told(&g, plain, MID, None)), "a union");
    let (np, nl) = (g.neg(part), g.neg(layer));
    let both = g.max(np, nl);
    let de_morgan = g.neg(both);
    assert!(in_layer(told(&g, de_morgan, MID, None)), "a union as the complement of an intersection");
    let by = g.constant(1e-6);
    let grown = g.sub(plain, by);
    assert!(in_layer(told(&g, grown, MID, None)), "a union grown");
    let (x, two, tenth) = (g.var(Var::X), g.constant(2.0), g.constant(0.1));
    let (slope, _) = (g.mul(tenth, x), ());
    let scale = g.add(two, slope);
    let scaled = g.mul(scale, plain);
    assert!(in_layer(told(&g, scaled, MID, None)), "a union scaled by a field above 0");
    let inner = g.constant(-5.0);
    let hollow = g.sub(inner, plain);
    let shell = g.max(plain, hollow);
    assert!(in_layer(told(&g, shell, MID, None)), "a union read twice, as a shell's two faces");
    let z = g.var(Var::Z);
    let (thick, one) = (g.constant(0.004), g.constant(-1.0));
    let below = g.add(z, thick);
    let between = g.mul(z, below);
    let steep = g.constant(1000.0);
    let product = g.mul(steep, between);
    let by_product = g.min(part, product);
    assert!(in_layer(told(&g, by_product, MID, None)), "a layer as a product of its faces");
    let within = band(&mut g, z, -0.004, 0.0);
    let selected = g.select(within, one, part);
    assert!(in_layer(told(&g, selected, MID, None)), "a layer a select fills");
    // min(a, b) - k/4 max(0, 1 - |a - b| / k)^2, k = 0.0005: std's smooth-union.
    let (k, quarter, unit, zero) = (g.constant(0.0005), g.constant(0.000125), g.constant(1.0), g.constant(0.0));
    let apart = g.sub(part, layer);
    let apart = g.un(UnOp::Abs, apart);
    let apart = g.bin(BinOp::Div, apart, k);
    let w = g.sub(unit, apart);
    let w = g.max(zero, w);
    let w = g.un(UnOp::Square, w);
    let w = g.mul(quarter, w);
    let blend = g.sub(plain, w);
    let smooth = g.min(plain, blend);
    assert!(in_layer(told(&g, smooth, MID, None)), "a smooth union");
}

#[test]
fn a_layer_is_told_only_where_the_count_leaves_it_out() {
    let mut g = Graph::new();
    let (part, layer) = parts(&mut g);
    let root = g.min(part, layer);
    // The box runs from z = -0.01125 to 0.05125: the part fills 0.82 of it, the layer 0.064 more.
    assert!(in_layer(told(&g, root, MID, Some(0.82))), "the part alone counted");
    assert!(in_layer(told(&g, root, MID, Some(0.85))), "half the layer counted");
    assert!(told(&g, root, MID, Some(0.884)).is_none(), "all counted");
}

#[test]
fn a_region_where_the_field_is_zero_is_air() {
    let mut g = Graph::new();
    let z = g.var(Var::Z);
    let (part, layer, zero) = (g.neg(z), band(&mut g, z, -0.004, 0.0), g.constant(0.0));
    let held = g.max(zero, layer);
    let held = g.un(UnOp::Sqrt, held);
    let root = g.min(part, held);
    assert!(told(&g, root, MID, None).is_none());
}

#[test]
fn a_body_a_sample_thick_is_no_layer() {
    let mut g = Graph::new();
    let z = g.var(Var::Z);
    let (part, slab, steep) = (g.neg(z), band(&mut g, z, -1.0, 0.0), g.constant(1000.0));
    let slab = g.mul(steep, slab);
    let root = g.min(part, slab);
    assert!(told(&g, root, MID, None).is_none(), "a slab under the face");
    // A strip 0.03 wide and as thick as the layer, tall as a rib: left to what the walk finds it joins.
    let x = g.var(Var::X);
    let (wide, tall) = (band(&mut g, x, 0.29, 0.32), band(&mut g, z, -0.2, 0.0));
    let rib = g.max(wide, tall);
    let rib = g.mul(steep, rib);
    let root = g.min(part, rib);
    assert!(told(&g, root, MID, None).is_none(), "a rib standing on the face");
}

#[test]
fn a_wire_too_fine_for_the_bounds_is_landed_on() {
    // 0.0002 across, along x in the air under the part: its round is too tight for the bounds
    // to be sure of any of it, and no reading is in it.
    let mut g = Graph::new();
    let (y, z) = (g.var(Var::Y), g.var(Var::Z));
    let (at_y, at_z, radius, steep) = (g.constant(0.2), g.constant(-0.01), g.constant(0.0001), g.constant(1000.0));
    let (dy, dz) = (g.sub(y, at_y), g.sub(z, at_z));
    let (yy, zz) = (g.un(UnOp::Square, dy), g.un(UnOp::Square, dz));
    let rr = g.add(yy, zz);
    let r = g.un(UnOp::Sqrt, rr);
    let wire = g.sub(r, radius);
    let wire = g.mul(steep, wire);
    let part = g.neg(z);
    let root = g.min(part, wire);
    let tape = Arc::new(Tape::new(&g, root));
    let ctx = Ctx::new(0.0, Vec::new());
    let xis = [[0.0; 3]];
    let occ = occupied_spread(&tape, &ctx, &[MID], &xis, SIZE);
    let told = uncounted_in(&tape, &tape, &ctx, SIZE, &[MID], &xis, &occ);
    assert!(told.apart.iter().any(|p| (p[1] - 0.2).hypot(p[2] + 0.01) < 0.0001), "{:?}", told.apart);
    let occ = occupied_spread(&tape, &ctx, &[MID], &xis, SIZE);
    let bare = Arc::new(Tape::new(&g, part));
    assert!(uncounted_in(&bare, &bare, &ctx, SIZE, &[MID], &xis, &occ).apart.is_empty(), "the part alone");
}

#[test]
fn a_layer_on_a_curved_face_is_bounded_by_halving_its_box() {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let (xx, yy) = (g.un(UnOp::Square, x), g.un(UnOp::Square, y));
    let rr = g.add(xx, yy);
    let r = g.un(UnOp::Sqrt, rr);
    let (radius, steep) = (g.constant(0.5), g.constant(1000.0));
    let rod = g.sub(r, radius);
    let mid = [0.49, 0.03, 0.1];
    assert!(told(&g, rod, mid, None).is_none(), "the rod alone");
    for thick in [0.002, 0.0005] {
        let sleeve = band(&mut g, r, 0.5, 0.5 + thick);
        let sleeve = g.mul(steep, sleeve);
        let root = g.min(rod, sleeve);
        let p = told(&g, root, mid, None).expect("the sleeve");
        assert!((0.5..0.5 + thick).contains(&p[0].hypot(p[1])), "{p:?}");
    }
}

/// A union's two terms about the origin: the tape, and its choices with the union taken as `bare`.
fn union_of(g: &mut Graph, bare: NodeId, other: NodeId) -> (Tape, Vec<u8>) {
    let root = g.min(bare, other);
    let (tape, own, ctx) = (Tape::new(g, root), Tape::new(g, bare), Ctx::new(0.0, Vec::new()));
    let n = tape.len();
    let ins = tape.ssa[n - 1];
    assert!(matches!(ins.op, Op::Bin(BinOp::Min)), "{:?}", ins.op);
    // Which of its terms is `bare`: the one with its values.
    let probes = [[0.137, -0.291, 0.213], [-0.3391, 0.4177, -0.0613], [0.2719, 0.0931, 0.4409]];
    let is = |j: u32| probes.iter().all(|p| eval::eval_grads_at(&tape, &ctx, &[*p], &[j as usize])[0][0][0] == eval::eval_point(&own, &ctx, *p));
    assert!(is(ins.a) != is(ins.b), "one term is the bare field");
    let mut chosen = vec![BOTH; n];
    chosen[n - 1] = if is(ins.a) { FIRST } else { SECOND };
    (tape, chosen)
}

/// (At least, at most) the share of the unit cube about the origin that is `other`'s material
/// and none of `bare`'s, of their union with its centre following `bare`.
fn beyond(g: &mut Graph, bare: NodeId, other: NodeId) -> [f64; 2] {
    let (tape, chosen) = union_of(g, bare, other);
    let (ctx, n) = (Ctx::new(0.0, Vec::new()), tape.len());
    let (lip, adds) = (vec![f64::INFINITY; n], (0..n).map(|j| matches!(tape.ssa[j].op, Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) | Op::Select)).collect::<Vec<bool>>());
    let none = vec![BOTH; n];
    Excess::of(&Follows { tape: &tape, ctx: &ctx, adds: &adds, chosen: &chosen, none: &none, cover: &[n - 1], lip: &|| &lip, reach: 0.125 }, [0.0; 3], 1.0, false, false).all
}

/// That share by the fields' own values at the middles of 48^3 boxes.
fn sampled(g: &Graph, bare: NodeId, other: NodeId) -> f64 {
    const N: usize = 48;
    let (own, more, ctx) = (Tape::new(g, bare), Tape::new(g, other), Ctx::new(0.0, Vec::new()));
    let at = |k: usize| (k as f64 + 0.5) / N as f64 - 0.5;
    let pts: Vec<V3> = (0..N * N * N).map(|k| [at(k % N), at(k / N % N), at(k / (N * N))]).collect();
    let (mut a, mut b) = (Vec::new(), Vec::new());
    eval::eval_points(&own, &ctx, &pts, &mut a);
    eval::eval_points(&more, &ctx, &pts, &mut b);
    a.iter().zip(&b).filter(|(a, b)| **b < 0.0 && **a >= 0.0).count() as f64 / pts.len() as f64
}

fn xyz(g: &mut Graph) -> [NodeId; 3] {
    [g.var(Var::X), g.var(Var::Y), g.var(Var::Z)]
}

#[track_caller]
fn within(got: [f64; 2], share: f64, by: f64) {
    assert!(got[0] <= got[1] && share - by <= got[0] && got[1] <= share + by, "{got:?} for {share}");
}

// S4: a product's and a quotient's sets where their terms change sign, either side asked.
#[test]
fn a_product_that_changes_sign_is_air_where_its_terms_signs_agree() {
    for div in [false, true] {
        let mut g = Graph::new();
        let [x, y, _] = xyz(&mut g);
        let (nx, ny) = (g.neg(x), g.neg(y));
        let product = if div { g.bin(BinOp::Div, x, y) } else { g.mul(x, y) };
        // Material where x > 0 and y > 0: all of it is where the product is above 0.
        let agree = g.max(nx, ny);
        within(beyond(&mut g, product, agree), 0.25, 1e-9);
        // Where x < 0 and y > 0 the product is below 0: none of it is beyond.
        let differ = g.max(x, ny);
        within(beyond(&mut g, product, differ), 0.0, 1e-9);
        // And the other side asked: the product's own material is where the signs differ.
        let air = g.neg(product);
        within(beyond(&mut g, air, agree), 0.0, 1e-9);
        within(beyond(&mut g, air, differ), 0.25, 1e-9);
    }
}

// S5: a field's zeros of volume are air, in the bounds and at a point.
#[test]
fn a_region_where_a_term_is_zero_holds_what_lies_beyond_it() {
    let mut g = Graph::new();
    let [_, y, z] = xyz(&mut g);
    let zero = g.constant(0.0);
    // min(z, 0) is 0, air, all through z > 0: the half of y < 0 there is beyond it.
    let flat = g.min(z, zero);
    within(beyond(&mut g, flat, y), 0.25, 1e-9);
    // And of its complement, 0 through z < 0.
    let nz = g.neg(z);
    let other = g.max(nz, zero);
    within(beyond(&mut g, other, y), 0.5, 1e-9);
    // A skin in that air, the centre following the zero: a point of it is one beyond.
    let mut g = Graph::new();
    let z = g.var(Var::Z);
    let (zero, steep) = (g.constant(0.0), g.constant(1000.0));
    let (flat, skin) = (g.min(z, zero), band(&mut g, z, 0.03, 0.034));
    let skin = g.mul(steep, skin);
    let root = g.min(flat, skin);
    let tape = Arc::new(Tape::new(&g, root));
    let ctx = Ctx::new(0.0, Vec::new());
    let xis = [[0.0; 3]];
    let occ = occupied_spread(&tape, &ctx, &[MID], &xis, SIZE);
    let told = uncounted_in(&tape, &tape, &ctx, SIZE, &[MID], &xis, &occ);
    assert!(told.apart.iter().any(|p| 0.03 < p[2] && p[2] < 0.034), "{:?}", told.apart);
}

// S6: each operator off its domain, by the values the core gives it there.
#[test]
fn a_logarithm_is_zero_under_its_domain() {
    let mut g = Graph::new();
    let [x, y, _] = xyz(&mut g);
    let (ln, one) = (g.un(UnOp::Ln, x), g.constant(1.0));
    // ln x + 1 is 1 through x < 0, and at least 0 from 1 / e on.
    let f = g.add(ln, one);
    within(beyond(&mut g, f, y), 0.5 * (0.5 + 0.5 - (-1.0f64).exp()), 1e-9);
    // ln x - 1 is -1 through x < 0... no: 0 - 1; and below 0 up to e: all material.
    let f = g.sub(ln, one);
    within(beyond(&mut g, f, y), 0.0, 1e-9);
    // -ln x is 0, air, through x < 0, and above 0 up to 1.
    let f = g.neg(ln);
    within(beyond(&mut g, f, y), 0.5, 1e-9);
}

/// Every operator's set against the field's own values: what the bounds hold beyond a field
/// brackets what its values say, wherever its terms leave their domains or change sign.
#[test]
fn each_operators_bounds_hold_its_values() {
    type Make = fn(&mut Graph, [NodeId; 3]) -> NodeId;
    let cases: Vec<(&str, Make)> = vec![
        ("sqrt x - 0.5", |g, [x, ..]| {
            let (r, k) = (g.un(UnOp::Sqrt, x), g.constant(0.5));
            g.sub(r, k)
        }),
        ("sqrt x", |g, [x, ..]| g.un(UnOp::Sqrt, x)),
        ("0.3 - sqrt x", |g, [x, ..]| {
            let (r, k) = (g.un(UnOp::Sqrt, x), g.constant(0.3));
            g.sub(k, r)
        }),
        ("-sqrt x", |g, [x, ..]| {
            let r = g.un(UnOp::Sqrt, x);
            g.neg(r)
        }),
        ("ln x + 2", |g, [x, ..]| {
            let (r, k) = (g.un(UnOp::Ln, x), g.constant(2.0));
            g.add(r, k)
        }),
        ("-1 - ln x", |g, [x, ..]| {
            let (r, k) = (g.un(UnOp::Ln, x), g.constant(-1.0));
            g.sub(k, r)
        }),
        ("ln (x + 0.5) * ln (y + 0.6)", |g, [x, y, _]| {
            let (h, k) = (g.constant(0.5), g.constant(0.6));
            let (a, b) = (g.add(x, h), g.add(y, k));
            let (a, b) = (g.un(UnOp::Ln, a), g.un(UnOp::Ln, b));
            g.mul(a, b)
        }),
        ("exp x - 1.2", |g, [x, ..]| {
            let (r, k) = (g.un(UnOp::Exp, x), g.constant(1.2));
            g.sub(r, k)
        }),
        ("exp x", |g, [x, ..]| g.un(UnOp::Exp, x)),
        ("-exp x", |g, [x, ..]| {
            let r = g.un(UnOp::Exp, x);
            g.neg(r)
        }),
        ("floor (4 x)", |g, [x, ..]| {
            let k = g.constant(4.0);
            let a = g.mul(k, x);
            g.un(UnOp::Floor, a)
        }),
        ("floor (4 x) + 1", |g, [x, ..]| {
            let (k, one) = (g.constant(4.0), g.constant(1.0));
            let a = g.mul(k, x);
            let a = g.un(UnOp::Floor, a);
            g.add(a, one)
        }),
        ("0.5 - floor (4 x + y)", |g, [x, y, _]| {
            let (k, h) = (g.constant(4.0), g.constant(0.5));
            let a = g.mul(k, x);
            let a = g.add(a, y);
            let a = g.un(UnOp::Floor, a);
            g.sub(h, a)
        }),
        ("|x| - 0.25", |g, [x, ..]| {
            let (r, k) = (g.un(UnOp::Abs, x), g.constant(0.25));
            g.sub(r, k)
        }),
        ("0.25 - |x + y|", |g, [x, y, _]| {
            let a = g.add(x, y);
            let (r, k) = (g.un(UnOp::Abs, a), g.constant(0.25));
            g.sub(k, r)
        }),
        ("|x|", |g, [x, ..]| g.un(UnOp::Abs, x)),
        ("x^2 - 0.04", |g, [x, ..]| {
            let (r, k) = (g.un(UnOp::Square, x), g.constant(0.04));
            g.sub(r, k)
        }),
        ("x x - 0.04", |g, [x, ..]| {
            let (r, k) = (g.mul(x, x), g.constant(0.04));
            g.sub(r, k)
        }),
        ("-(x^2)", |g, [x, ..]| {
            let r = g.un(UnOp::Square, x);
            g.neg(r)
        }),
        ("x y", |g, [x, y, _]| g.mul(x, y)),
        ("x / y", |g, [x, y, _]| g.bin(BinOp::Div, x, y)),
        ("x / max(y, 0)", |g, [x, y, _]| {
            let zero = g.constant(0.0);
            let d = g.max(y, zero);
            g.bin(BinOp::Div, x, d)
        }),
        ("-x / max(y, 0)", |g, [x, y, _]| {
            let zero = g.constant(0.0);
            let d = g.max(y, zero);
            let q = g.bin(BinOp::Div, x, d);
            g.neg(q)
        }),
        ("x / 0", |g, [x, ..]| {
            let zero = g.constant(0.0);
            g.bin(BinOp::Div, x, zero)
        }),
        ("x^2 (y - 0.1)", |g, [x, y, _]| {
            let (sq, k) = (g.un(UnOp::Square, x), g.constant(0.1));
            let b = g.sub(y, k);
            g.mul(sq, b)
        }),
        ("atan2(x, y)", |g, [x, y, _]| g.bin(BinOp::Atan2, x, y)),
        ("-atan2(x, y)", |g, [x, y, _]| {
            let a = g.bin(BinOp::Atan2, x, y);
            g.neg(a)
        }),
        ("atan2(x, 2) - 0.1", |g, [x, ..]| {
            let (two, k) = (g.constant(2.0), g.constant(0.1));
            let a = g.bin(BinOp::Atan2, x, two);
            g.sub(a, k)
        }),
        ("emax(x, y) - 0.2", |g, [x, y, _]| {
            let k = g.constant(0.2);
            let a = g.bin(BinOp::Emax, x, y);
            g.sub(a, k)
        }),
        ("0.2 - emax(x, y)", |g, [x, y, _]| {
            let k = g.constant(0.2);
            let a = g.bin(BinOp::Emax, x, y);
            g.sub(k, a)
        }),
        ("select(x, -1, y)", |g, [x, y, _]| {
            let k = g.constant(-1.0);
            g.select(x, k, y)
        }),
        ("select(x, y, 0)", |g, [x, y, _]| {
            let k = g.constant(0.0);
            g.select(x, y, k)
        }),
        ("min(x, 0) + max(y, 0)", |g, [x, y, _]| {
            let zero = g.constant(0.0);
            let (a, b) = (g.min(x, zero), g.max(y, zero));
            g.add(a, b)
        }),
        ("sqrt(max(x,0)^2 + max(y,0)^2) + min(max(x, y), 0)", |g, [x, y, _]| {
            let zero = g.constant(0.0);
            let (px, py) = (g.max(x, zero), g.max(y, zero));
            let (sx, sy) = (g.un(UnOp::Square, px), g.un(UnOp::Square, py));
            let sum = g.add(sx, sy);
            let out = g.un(UnOp::Sqrt, sum);
            let m = g.max(x, y);
            let inner = g.min(m, zero);
            g.add(out, inner)
        }),
        ("deg x - 10", |g, [x, ..]| {
            let (r, k) = (g.un(UnOp::Deg, x), g.constant(10.0));
            g.sub(r, k)
        }),
        ("sin (5 x)", |g, [x, ..]| {
            let k = g.constant(5.0);
            let a = g.mul(k, x);
            g.un(UnOp::Sin, a)
        }),
        ("pow(x, 0.5) - 0.3", |g, [x, ..]| {
            let (h, k) = (g.constant(0.5), g.constant(0.3));
            let a = g.bin(BinOp::Pow, x, h);
            g.sub(a, k)
        }),
    ];
    let mut wrong = Vec::new();
    for (name, make) in cases {
        for air in [false, true] {
            let mut g = Graph::new();
            let at = xyz(&mut g);
            let f = make(&mut g, at);
            let f = if air { g.neg(f) } else { f };
            // Beyond the field, the slab of z under 0.1 that is not its material.
            let k = g.constant(0.1);
            let slab = g.sub(at[2], k);
            let (got, truth) = (beyond(&mut g, f, slab), sampled(&g, f, slab));
            // A face crosses at most three of the 48 boxes across.
            if !(got[0] <= got[1] && got[0] <= truth + 0.07 && truth - 0.07 <= got[1]) {
                wrong.push(format!("{name}, air {air}: {got:?} about {truth}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// S7: a gradient whose length overflows, and a tangent's reach rounded out.
#[test]
fn a_steep_terms_half_space_is_its_own() {
    let mut g = Graph::new();
    let [x, y, z] = xyz(&mut g);
    let k = g.constant(1e155);
    let (a, b) = (g.mul(k, x), g.mul(k, y));
    let f = g.add(a, b);
    within(beyond(&mut g, f, z), 0.25, 1e-9);
    let nf = g.neg(f);
    within(beyond(&mut g, nf, z), 0.25, 1e-9);
    // And one too small for its length's square.
    let k = g.constant(1e-170);
    let (a, b) = (g.mul(k, x), g.mul(k, y));
    let f = g.add(a, b);
    within(beyond(&mut g, f, z), 0.25, 1e-9);
}

// S8: a half-space's volume in a cube, to rounding, however near a face its plane.
#[test]
fn a_plane_near_a_cubes_face_cuts_what_it_cuts() {
    let cut = |p: [f64; 4]| measure(&clip(&cube(), &p), 1, UNIT);
    // x <= -0.5 + 5e-10: a slice 5e-10 thick.
    let thin = cut([0.5 - 5e-10, 1.0, 0.0, 0.0]);
    assert!((thin.v - 5e-10).abs() <= thin.err && thin.err < 1e-13, "{} +- {}", thin.v, thin.err);
    // x + 1.6e-9 y <= 0.5 - 4e-10: all but a wedge of 4.5e-10 on the +x face.
    let most = cut([-0.5 + 4e-10, 1.0, 1.6e-9, 0.0]);
    assert!((most.v - (1.0 - 4.5e-10)).abs() <= most.err && most.err < 1e-13, "{} +- {}", 1.0 - most.v, most.err);
    // The plane on the face itself, and just past it.
    assert!((cut([-0.5, 1.0, 0.0, 0.0]).v - 1.0).abs() < 1e-13);
    assert!(cut([0.5, 1.0, 0.0, 0.0]).v < 1e-13);
    assert_eq!(clip(&cube(), &[0.5 + 1e-12, 1.0, 0.0, 0.0]).len(), 0);
    // Through the fields: a slice of 5e-10 beyond a part that holds none of the cube.
    let mut g = Graph::new();
    let [x, y, z] = xyz(&mut g);
    let (far, at) = (g.constant(10.0), g.constant(-0.5 + 5e-10));
    let (none, slice) = (g.add(z, far), g.sub(x, at));
    within(beyond(&mut g, none, slice), 5e-10, 1e-12);
    let (tilt, at) = (g.constant(1.6e-9), g.constant(0.5 - 4e-10));
    let ty = g.mul(tilt, y);
    let sum = g.add(x, ty);
    let most = g.sub(sum, at);
    within(beyond(&mut g, none, most), 1.0 - 4.5e-10, 1e-12);
}

// S10: a union under a floor, and a select's arm of a constant and a coordinate.
#[test]
fn a_union_under_a_floor_and_a_selects_fixed_arm_are_followed() {
    let mut g = Graph::new();
    let (part, layer) = parts(&mut g);
    let plain = g.min(part, layer);
    let floored = g.un(UnOp::Floor, plain);
    // A floor's own slope is 0, which no count reads: counted as the part alone counts.
    assert!(in_layer(told(&g, floored, MID, Some(0.82))), "a union under a floor");
    // max(-z - t, select(z, -1, A)): A's shape above z = 0, and a foil t thick under it
    // wherever A is air, which the centre, in that air above, reads no term of.
    let mut g = Graph::new();
    let [x, _, z] = xyz(&mut g);
    let t = SIZE / K as f64 / 128.0;
    let (thick, fill, far) = (g.constant(t), g.constant(-1.0), g.constant(5.0));
    let a = g.add(x, far);
    let nz = g.neg(z);
    let under = g.sub(nz, thick);
    let arm = g.select(z, fill, a);
    let root = g.max(under, arm);
    let tape = Arc::new(Tape::new(&g, root));
    let ctx = Ctx::new(0.0, Vec::new());
    let xis = [[0.0; 3]];
    let occ = occupied_spread(&tape, &ctx, &[MID], &xis, SIZE);
    let told = uncounted_in(&tape, &tape, &ctx, SIZE, &[MID], &xis, &occ);
    assert!(told.apart.iter().chain(&told.layer).any(|p| -t < p[2] && p[2] < 0.0), "{:?} {:?}", told.apart, told.layer);
}
