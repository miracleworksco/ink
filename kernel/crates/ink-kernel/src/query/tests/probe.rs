use super::*;
use crate::test_fields::B;

/// A ball of radius `r` about `c`.
fn ball_at(b: &mut B, c: V3, r: f64) -> NodeId {
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let d: [NodeId; 3] = std::array::from_fn(|k| {
        let ck = b.c(c[k]);
        let dk = b.bin(BinOp::Sub, [x, y, z][k], ck);
        b.un(UnOp::Square, dk)
    });
    let rr = b.bin(BinOp::Add, d[0], d[1]);
    let rr = b.bin(BinOp::Add, rr, d[2]);
    let len = b.un(UnOp::Sqrt, rr);
    let rc = b.c(r);
    b.bin(BinOp::Sub, len, rc)
}

/// Pairs (each the intersection `max(a, b)` and the box asked over) that take a search: balls 3 um
/// apart, a pin 0.5 um under its bore, balls 20 um into each other, and balls deep in each other.
fn pairs() -> Vec<(&'static str, Arc<Tape>, V3, V3)> {
    let balls = |c: f64| {
        move |b: &mut B| {
            let (f, g) = (ball_at(b, [0.0; 3], 5.0), ball_at(b, [c, 0.0, 0.0], 5.0));
            b.bin(BinOp::Max, f, g)
        }
    };
    let pin = |b: &mut B| {
        let (pin, block, bore) = (b.cylinder_z(2.9995, 10.0, 0.0), b.cuboid([0.0; 3], [6.0, 6.0, 4.0]), b.cylinder_z(3.0, 20.0, 0.0));
        let hole = b.un(UnOp::Neg, bore);
        let plate = b.bin(BinOp::Max, block, hole);
        b.bin(BinOp::Max, pin, plate)
    };
    // Two round bars that cross, let into each other by all but as much as the accuracy: a few cells are left at the finest size, and
    // halved on.
    let bars = |b: &mut B| {
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
        let mut bar = |along: NodeId, across: NodeId, up: f64| {
            let c = b.c(up);
            let up = b.bin(BinOp::Sub, z, c);
            let (aa, uu) = (b.un(UnOp::Square, across), b.un(UnOp::Square, up));
            let rr = b.bin(BinOp::Add, aa, uu);
            let (q, r) = (b.un(UnOp::Sqrt, rr), b.c(0.2));
            let round = b.bin(BinOp::Sub, q, r);
            let (len, half) = (b.un(UnOp::Abs, along), b.c(0.5));
            let ends = b.bin(BinOp::Sub, len, half);
            b.bin(BinOp::Max, round, ends)
        };
        let (low, over) = (bar(x, y, 0.0), bar(y, x, 0.4 - 2.0 * 0.0097));
        b.bin(BinOp::Max, low, over)
    };
    let built: [(&str, &dyn Fn(&mut B) -> NodeId, V3, V3); 5] = [
        ("crossed bars", &bars, [-0.6; 3], [0.6; 3]),
        ("near", &balls(10.003), [-6.0; 3], [16.0, 6.0, 6.0]),
        ("pin under its bore", &pin, [-7.0; 3], [7.0; 3]),
        ("shallow", &balls(9.98), [-6.0; 3], [16.0, 6.0, 6.0]),
        ("deep", &balls(8.0), [-6.0; 3], [14.0, 6.0, 6.0]),
    ];
    built
        .into_iter()
        .map(|(name, build, lo, hi)| {
            let mut b = B::new();
            let f = build(&mut b);
            (name, Arc::new(b.tape(f)), lo, hi)
        })
        .collect()
}

#[test]
fn a_probe_that_ends_on_its_own_gives_the_full_budgets_answer_bit_for_bit() {
    let (ctx, tol, full) = (Ctx::new(0.0, vec![]), 0.01, 4096);
    let (mut answered_early, mut gave_up) = (false, false);
    for (name, tape, lo, hi) in pairs() {
        let whole = prove_empty_within(&tape, None, &ctx, lo, hi, None, 0.5 * tol, tol, full);
        let mut answered = false;
        for probe in [1, 4, 16, 64, 256, 384, 512, 640, 1024, full] {
            match prove_empty_unlimited_within(&tape, None, &ctx, lo, hi, None, 0.5 * tol, tol, probe) {
                Some(p) => {
                    assert_eq!(p, whole, "{name}: a probe of {probe} boxes answered unlike the full budget");
                    (answered, answered_early) = (true, answered_early || probe < full);
                }
                // A larger budget only ever runs further: once a probe answers, every larger one does.
                None => {
                    assert!(!answered, "{name}: a probe of {probe} boxes gave up after a smaller one answered");
                    gave_up = true;
                }
            }
        }
    }
    assert!(answered_early && gave_up, "the pairs should both answer within small probes and outgrow the smallest ones");
}

/// A short search and its probe share a cache key. They must start from the same bounds
/// even if the full search for this particular pair has a smaller budget than BOXES.
#[test]
fn a_probe_of_a_short_search_starts_from_its_own_bounds() {
    use crate::ranged::ProofOptions;

    let ctx = Ctx::new(0., vec![]);
    let opts = ProofOptions { res: None, finest: 0.005, depth: 8, tol: 0.01, boxes: 4096 };
    let mut answered = false;
    for (name, tape, lo, hi) in pairs() {
        if let Some(p) = prove_budgeted(&tape, None, &ctx, lo, hi, &opts, Some(1024)) {
            assert_eq!(Some(p), prove_budgeted(&tape, None, &ctx, lo, hi, &opts, None), "{name}");
            answered = true;
        }
    }
    assert!(answered);
}
