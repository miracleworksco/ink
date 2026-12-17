use super::*;
use crate::cache_validation_tests::Bar;
use crate::solve::sampled;
use crate::{Refinement, Setup};

/// The cells `setup` settles, as the cache would keep them.
fn settled(setup: &Setup, refinements: &[Refinement]) -> String {
    let ctx = crate::eval::Ctx::new(0.0, vec![]);
    let st = Study::new(setup, &ctx).unwrap();
    let (cells, missed_at) = sampled(&st, refinements).unwrap();
    serde_json::to_string(&Kept::of(&st, &cells, &missed_at)).unwrap()
}

/// Each cell's own field as written, the kept cells' then the left slivers'.
fn fields_of(cells: &Cells) -> Vec<Option<String>> {
    cells.classified.iter().chain(&cells.slivers.left).map(|c| c.tape.as_ref().map(|t| format!("{:?} {:?} {}", t.ssa, t.code, t.nslots))).collect()
}

#[test]
fn kept_cells_are_read_back_as_they_settled_with_each_cell_s_own_field() {
    let (mut cut, mut split, mut layered) = (0, 0, 0);
    for (bar, refined) in [(Bar::BORED, false), (Bar { fin: true, ..Bar::BORED }, false), (Bar::BORED, true), (Bar { layered: true, ..Bar::BORED }, false)] {
        let (setup, ctx) = bar.setup();
        let refinements = if refined { vec![Bar::slab()] } else { vec![] };
        let st = Study::new(&setup, &ctx).unwrap();
        let (cells, missed_at) = sampled(&st, &refinements).unwrap();
        let text = serde_json::to_string(&Kept::of(&st, &cells, &missed_at)).unwrap();
        let (back, back_missed_at) = serde_json::from_str::<Kept>(&text).unwrap().cells(&st).expect("kept cells are read back");
        assert_eq!(serde_json::to_string(&Kept::of(&st, &back, &back_missed_at)).unwrap(), text);
        assert_eq!(fields_of(&back), fields_of(&cells));
        assert_eq!(
            back.classified.iter().map(|c| c.lam.as_deref().map(|l| format!("{l:?}"))).collect::<Vec<_>>(),
            cells.classified.iter().map(|c| c.lam.as_deref().map(|l| format!("{l:?}"))).collect::<Vec<_>>()
        );
        cut += cells.classified.iter().filter(|c| c.tape.is_some() && c.level == 0).count();
        split += cells.classified.iter().filter(|c| c.tape.is_some() && c.level > 0).count();
        layered += cells.classified.iter().filter(|c| c.lam.is_some()).count();
    }
    assert!(cut > 0 && split > 0 && layered > 0, "cut cells {cut}, split cells with a field of their own {split}, laminates {layered}");
}

#[test]
fn the_cells_are_one_for_any_tolerance_and_buckling_either_way_and_another_for_what_they_sample() {
    let (setup, _) = Bar::BORED.setup();
    let cells = settled(&setup, &[]);
    // What `cached::cells_key` leaves out.
    let (mut loose, _) = Bar::BORED.setup();
    (loose.tol, loose.both_ways) = (1e-3, true);
    assert!(settled(&loose, &[]) == cells, "the cells read the tolerance or both_ways: key them by it");
    for (what, bar) in [("the shape", Bar { half: 1.7, ..Bar::BORED }), ("the cell size", Bar { h: 0.4, ..Bar::BORED }), ("the material", Bar { e: 2000.0, ..Bar::BORED })] {
        assert!(settled(&bar.setup().0, &[]) != cells, "{what}");
    }
    assert!(settled(&setup, &[Bar::slab()]) != cells, "a refinement");
}

#[test]
fn kept_cells_not_whole_or_of_another_grid_are_not_read_back() {
    let (setup, ctx) = Bar::BORED.setup();
    let st = Study::new(&setup, &ctx).unwrap();
    let (cells, missed_at) = sampled(&st, &[]).unwrap();
    let kept = || Kept::of(&st, &cells, &missed_at);
    assert!(kept().cells(&st).is_some());
    let (finer, _) = Bar { h: 0.25, ..Bar::BORED }.setup();
    assert!(kept().cells(&Study::new(&finer, &ctx).unwrap()).is_none(), "another grid's cells");
    let spoiled: [(&str, fn(&mut Kept)); 8] = [
        ("a column short", |k| _ = k.cells.sub.pop()),
        ("a cell off the grid", |k| k.cells.idx[0] = [-1, 0, 0]),
        ("a cell below the floor", |k| k.cells.flags[0][2] = MAX_DEPTH + 1),
        ("a node no cell holds", |k| k.cell_nodes[0][0] = u32::MAX),
        ("a cell without its nodes", |k| _ = k.cell_nodes.pop()),
        ("a field of its own for a cell inside the part, where the descent narrows none", |k| k.cells.flags.iter_mut().for_each(|f| f[4] = 1)),
        ("cells out of order", |k| k.cells.idx.reverse()),
        ("no cells", |k| k.cells = Columns::of(&[])),
    ];
    for (what, spoil) in spoiled {
        let mut k = kept();
        spoil(&mut k);
        assert!(k.cells(&st).is_none(), "{what}");
    }
}
