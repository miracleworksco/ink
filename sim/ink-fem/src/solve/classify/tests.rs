use super::*;
use crate::{Fix, Held, Setup};
use ink_core::graph::{BinOp, Graph, UnOp, Var};
use ink_core::tape::Tape;

#[test]
fn thin_hold_sliver_beside_wanted_cell_splits_once() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    // Box [0, 2] x [0, 2.01] x [0, 2] on h = 0.5: a sliver layer in y ∈ [2.0, 2.5].
    let one = g.constant(1.0);
    let y_mid = g.constant(1.005);
    let y_half = g.constant(1.005);
    let dx = {
        let t = g.bin(BinOp::Sub, x, one);
        let a = g.un(UnOp::Abs, t);
        g.bin(BinOp::Sub, a, one)
    };
    let dy = {
        let t = g.bin(BinOp::Sub, y, y_mid);
        let a = g.un(UnOp::Abs, t);
        g.bin(BinOp::Sub, a, y_half)
    };
    let dz = {
        let t = g.bin(BinOp::Sub, z, one);
        let a = g.un(UnOp::Abs, t);
        g.bin(BinOp::Sub, a, one)
    };
    let dxy = g.bin(BinOp::Max, dx, dy);
    let root = g.bin(BinOp::Max, dxy, dz);
    // Held slab x ∈ [0.60, 0.90], thinner than THIN cells: `thin_hold` in the sliver and the cell below it.
    let x0 = g.constant(0.75);
    let half_w = g.constant(0.15);
    let rx = g.bin(BinOp::Sub, x, x0);
    let arx = g.un(UnOp::Abs, rx);
    let fix = g.bin(BinOp::Sub, arx, half_w);

    let setup = Setup {
        fixes: vec![Fix {
            boundary: Boundary::Support,
            name: "slab".into(),
            region: RegionSel::Field(Arc::new(Tape::new(&g, fix))),
            dofs: [true, false, false],
            value: [Held::Number(0.0), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![],
            rigid: false,
        }],
        ..Setup::heat(Arc::new(Tape::new(&g, root)), Arc::new(Tape::new(&g, one)), Some(1.0), [0.0; 3], [2.0, 2.01, 2.0], 0.5)
    };
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (classified, _, _, missed) = classify(&st).unwrap();
    let has_sliver = classified.iter().any(|c| c.frac < MIN_FRACTION);
    assert!(has_sliver, "setup should produce at least one sliver cell");

    let (refined, _, _, _, _) = refine(&st, classified, &[], missed.branches).unwrap();
    assert!(refined.iter().any(|c| c.idx == [2, 5, 1] && c.level > 0), "thin-hold sliver should split");
    assert!(refined.iter().any(|c| c.idx == [3, 5, 1] && c.level > 0), "sliver beside wanted cell should split");
    assert!(refined.iter().filter(|c| c.idx == [4, 5, 1]).all(|c| c.level == 0), "sliver beside only a sliver-split cell must not cascade");

    // A cell's pieces partition its samples: double-queued children would overlap.
    let mut seen = std::collections::HashMap::new();
    for c in &refined {
        let k = key(c);
        let prev = seen.entry(k).or_insert(0u64);
        assert_eq!(*prev & c.mask, 0, "duplicate/overlapping child piece at cell {k:?} (mask {:#018x}, already had {:#018x})", c.mask, *prev);
        *prev |= c.mask;
    }
}
