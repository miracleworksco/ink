use super::*;
use crate::element::shape_n;
use crate::occupancy::at_xi;
use crate::solve::tests::half_space;
use crate::surface::{CUT_DEPTH, facet_cut_tape};
use crate::{Fix, Held, Load, Physics, Setup};
use ink_core::eval;
use ink_core::graph::{BinOp, Graph, UnOp, Var};
use ink_core::tape::Tape;
use std::sync::Arc;

mod clip;
mod contact;

fn make_box_setup(fixes: Vec<Fix>, heat: Arc<Tape>) -> Setup {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (ax, ay, az) = (g.un(UnOp::Abs, x), g.un(UnOp::Abs, y), g.un(UnOp::Abs, z));
    let (c2, c1) = (g.constant(2.0), g.constant(1.0));
    let (dx, dy, dz) = (g.bin(BinOp::Sub, ax, c2), g.bin(BinOp::Sub, ay, c1), g.bin(BinOp::Sub, az, c1));
    let dxy = g.bin(BinOp::Max, dx, dy);
    let root = g.bin(BinOp::Max, dxy, dz);
    let shape = Arc::new(Tape::new(&g, root));
    let one = Arc::new(Tape::new(&g, c1));
    Setup {
        fixes,
        loads: vec![Load { name: "hot".into(), region: RegionSel::Field(heat), total: [1.0, 0.0, 0.0], total_t: None, pressure: None, torque: None }],
        ..Setup::heat(shape, one, Some(1.0), [-2.0, -1.0, -1.0], [2.0, 1.0, 1.0], 1.0)
    }
}

#[test]
fn a_hold_reads_each_samples_material_where_it_is() {
    // Held over x > 1.5, the cut cell's held samples read k at their material centroid
    // x 1.55 (taken in mm, the cell centre read 5.6% short).
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (zero, one, end, half) = (g.constant(0.0), g.constant(1.0), g.constant(1.6), g.constant(1.5));
    let faces =
        [g.bin(BinOp::Sub, x, end), g.bin(BinOp::Sub, zero, x), g.bin(BinOp::Sub, y, one), g.bin(BinOp::Sub, zero, y), g.bin(BinOp::Sub, z, one), g.bin(BinOp::Sub, zero, z)];
    let shape = faces[1..].iter().fold(faces[0], |m, &f| g.bin(BinOp::Max, m, f));
    let slope = g.constant(99.0);
    let rise = g.bin(BinOp::Mul, slope, x);
    let k = g.bin(BinOp::Add, one, rise);
    let held = g.bin(BinOp::Sub, half, x);
    let setup = Setup {
        fixes: vec![field_fix("held", Arc::new(Tape::new(&g, held)))],
        ..Setup::heat(Arc::new(Tape::new(&g, shape)), Arc::new(Tape::new(&g, k)), None, [0.0; 3], [2.0, 1.0, 1.0], 1.0)
    };
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (cur, _, _, _) = super::super::classify::classify(&st).unwrap();
    let cells = super::super::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
    let mut held_parts = Vec::new();
    let tables = field_holds(&st, &cells, &[0], &mut held_parts).expect("field_holds must succeed");
    let ci = cells.classified.iter().position(|c| v3::norm(v3::sub(place(&st.grid, c).0, [1.5, 0.5, 0.5])) < 1e-9).expect("the cut cell");
    assert!((cells.classified[ci].frac - 0.6).abs() < 1e-9);
    let held = tables[&ci].pieces.iter().find(|p| p.0 == 1).expect("its held piece").1[0];
    let want = 0.8 * (1.0 + 99.0 * 1.55);
    assert!((held / want - 1.0).abs() < 1e-9, "held {held} for {want}");
}

#[test]
fn a_holds_stiffness_is_never_read_in_air() {
    // A sample whose solid-point search finds none reads its piece's coefficient (k 10),
    // not air's 999 at its centre; a piece with none reads its cell's own.
    let (shape, setup) = half_space();
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).expect("study");
    let mut pts = vec![[0.75, 0.0, 0.0]; 64];
    pts[0] = [0.0; 3];
    let mut occ = vec![(0.0, [0.0; 3], [0.0; 6]); 64];
    occ[0] = (0.2, st.xis[0], [0.0; 6]);
    occ[1] = (1.0, st.xis[1], [0.0; 6]);
    let c = Classified {
        idx: [0; 3],
        frac: 0.3,
        coef: 10.0,
        nu: 0.0,
        moments: Some([0.0; 27]),
        tape: None,
        mask: 0b11,
        partial: 0,
        thin: 0,
        resolved: 0,
        unconfirmed_material: false,
        level: 0,
        sub: [0; 3],
        thinnest: None,
        lam: None,
        gap: None,
    };
    let at = st.material_pts(&shape, 1.0, &pts, &st.xis, &occ, Some(c.mask));
    assert!(at[0].is_some(), "{:?}", at[0]);
    let co = sample_coefs(&st, &c, &at);
    assert!(co[..2].iter().all(|&k| k == 10.0), "{:?}", &co[..2]);
    let alone = Classified { mask: 0b1, coef: 7.0, ..c };
    let co = sample_coefs(&st, &alone, &st.material_pts(&shape, 1.0, &pts, &st.xis, &occ, Some(alone.mask)));
    assert_eq!(co[0], 7.0);
}

fn face(shape: &Arc<Tape>, normal: V3) -> RegionSel {
    RegionSel::Face { shape: shape.clone(), tag: 0, normal: Some(normal), depth: 0.05 }
}

fn support(name: &str, region: RegionSel, dofs: [bool; 3]) -> Fix {
    Fix {
        boundary: Boundary::Support,
        name: name.into(),
        region,
        dofs,
        value: [Held::Number(0.0), Held::Number(0.0), Held::Number(0.0)],
        film: None,
        normal: false,
        free: vec![],
        rigid: false,
    }
}

fn field_fix(name: &str, tape: Arc<Tape>) -> Fix {
    support(name, RegionSel::Field(tape), [true, false, false])
}

fn normal_contact(name: &str, region: RegionSel) -> Fix {
    Fix { normal: true, ..support(name, region, [true; 3]) }
}

fn temperature(name: &str, region: RegionSel, degrees: f64) -> Fix {
    Fix { value: [Held::Number(degrees), Held::Number(0.0), Held::Number(0.0)], ..support(name, region, [true, false, false]) }
}

fn film(name: &str, region: RegionSel, ambient: f64, h: f64) -> Fix {
    Fix { boundary: Boundary::Unspecified, film: Some(h), ..temperature(name, region, ambient) }
}

fn plane_x_le(x0: f64, scale: f64) -> Arc<Tape> {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let c = g.constant(x0);
    let d = g.bin(BinOp::Sub, x, c);
    let k = g.constant(scale);
    let root = g.bin(BinOp::Mul, k, d);
    Arc::new(Tape::new(&g, root))
}

fn plane_x_ge(x0: f64, scale: f64) -> Arc<Tape> {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let c = g.constant(x0);
    let d = g.bin(BinOp::Sub, c, x);
    let k = g.constant(scale);
    let root = g.bin(BinOp::Mul, k, d);
    Arc::new(Tape::new(&g, root))
}

#[test]
fn held_free_at_uses_exact_sign_for_flat_scaled_plateaus() {
    // 1e-90 * min(x, 0.1): zero gradient, strictly positive past 0.1, so free.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let cap = g.constant(0.1);
    let plateau = g.bin(BinOp::Min, x, cap);
    let k = g.constant(1e-90);
    let root = g.bin(BinOp::Mul, k, plateau);
    let fix_pos_plateau = Arc::new(Tape::new(&g, root));

    // 1e-90 * max(x, -0.1): zero gradient, strictly negative below -0.1, so held.
    let mut g2 = Graph::new();
    let x2 = g2.var(Var::X);
    let floor = g2.constant(-0.1);
    let neg_plateau = g2.bin(BinOp::Max, x2, floor);
    let k2 = g2.constant(1e-90);
    let root2 = g2.bin(BinOp::Mul, k2, neg_plateau);
    let fix_neg_plateau = Arc::new(Tape::new(&g2, root2));

    let setup = make_box_setup(vec![field_fix("pos_plateau", fix_pos_plateau), field_fix("neg_plateau", fix_neg_plateau)], plane_x_ge(1.0, 1.0));
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let holds = Holds {
        clamps: vec![],
        cross: vec![],
        film_points: vec![],
        held_parts: vec![held_part(st.ne, 0, 0, vec![]), held_part(st.ne, 1, 1, vec![])],
        field: vec![0, 1],
        shared_free: vec![0, 0],
        tables: std::collections::HashMap::new(),
        surface_gathers: vec![],
        notes: vec![],
    };
    assert_eq!(holds.held_free_at(&st, 0, 0, [0.5, 0.0, 0.0]), Some(0), "positive flat plateau 1e-91 must be free");
    assert_eq!(holds.held_free_at(&st, 0, 0, [0.0, 0.0, 0.0]), None, "zero is held");
    assert_eq!(holds.held_free_at(&st, 0, 0, [-0.5, 0.0, 0.0]), None, "negative is held");
    assert_eq!(holds.held_free_at(&st, 1, 0, [-0.5, 0.0, 0.0]), None, "negative flat plateau -1e-91 must be held");
    assert_eq!(holds.held_free_at(&st, 1, 0, [0.5, 0.0, 0.0]), Some(1), "positive side of neg_plateau is free");
}

#[test]
fn field_holds_rejects_distant_downscaled_fixes_and_guards_mask_capacity() {
    // 33 downscaled fixes at x >= 1.6 must not reach left cells, and on right cells must
    // not overflow the mask.
    let mut fixes = vec![field_fix("local", plane_x_le(-1.0, 1.0))];
    for k in 0..33 {
        fixes.push(field_fix(&format!("far_{k}"), plane_x_ge(1.6, 1e-90)));
    }
    let setup = make_box_setup(fixes, plane_x_ge(-0.5, 1.0));
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (cur, _, _, _) = super::super::classify::classify(&st).unwrap();
    let cells = super::super::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
    let field: Vec<usize> = (0..setup.fixes.len()).collect();
    let mut held_parts = Vec::new();
    let tables = field_holds(&st, &cells, &field, &mut held_parts).expect("33 downscaled distant + 1 local fix must succeed");

    let mut saw_left = false;
    let mut saw_right = false;
    for (ci, table) in &tables {
        let (ctr, _) = place(&st.grid, &cells.classified[*ci]);
        if ctr[0] < -1.0 {
            saw_left = true;
            assert_eq!(table.fixes, vec![0], "distant downscaled fixes leaked into left cell at {ctr:?}: {:?}", table.fixes);
        } else if ctr[0] > 1.0 {
            saw_right = true;
            assert_eq!(table.fixes.len(), 33, "all 33 local right fixes must be tracked cleanly in cell {ctr:?}");
        }
    }
    assert!(saw_left && saw_right, "expected both left and right held cells");

    let too_many: Vec<Fix> = (0..=MAX_CELL_FIXES).map(|k| field_fix(&format!("f_{k}"), plane_x_le(-1.0, 1.0))).collect();
    let setup_over = make_box_setup(too_many, plane_x_ge(1.0, 1.0));
    let st_over = Study::new(&setup_over, &ctx).unwrap();
    let (cur_over, _, _, _) = super::super::classify::classify(&st_over).unwrap();
    let cells_over = super::super::settle::settle(&st_over, cur_over, false, false, &[], &[]).unwrap();
    let field_over: Vec<usize> = (0..setup_over.fixes.len()).collect();
    let mut parts_over = Vec::new();
    let err = field_holds(&st_over, &cells_over, &field_over, &mut parts_over).err().expect("exceeding MAX_CELL_FIXES must return an error");
    assert!(err.to_string().contains("supported in one cell"), "unexpected error: {err}");
}

#[test]
fn field_holds_guards_many_distinct_crossing_planes_in_one_sample() {
    // 33 distinct crossing planes in one sample must error, not enumerate 2^33 subsets.
    let mut fixes = vec![field_fix("local", plane_x_le(-1.0, 1.0))];
    for k in 0..33 {
        fixes.push(field_fix(&format!("step_{k}"), plane_x_ge(1.5 + 0.001 * k as f64, 1.0)));
    }
    let setup = make_box_setup(fixes, plane_x_ge(-0.5, 1.0));
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (cur, _, _, _) = super::super::classify::classify(&st).unwrap();
    let cells = super::super::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
    let field: Vec<usize> = (0..setup.fixes.len()).collect();
    let mut held_parts = Vec::new();
    let err = field_holds(&st, &cells, &field, &mut held_parts).err().expect("33 distinct crossing planes in one sample must return a clean error");
    assert!(err.to_string().contains("distinct field-fix boundaries"), "unexpected error: {err}");
}

#[test]
fn owns_and_on_face_are_scale_invariant_on_sample_faces() {
    let g = [0.0, 1.0, 0.0, 0.0];
    let sub = 0.25;
    let q = [1.0 + 1e-15, 0.0, 0.0];
    let m_same = [1e-15, 1.0, 0.0, 0.0];
    let m_zero = [0.0, 1.0, 0.0, 0.0];
    for scale in [1e-90, 1.0, 1e90] {
        let r_same = [1e-15 * scale, scale, 0.0, 0.0];
        assert!(on_face(q, &g, &r_same, &m_same, sub), "scale {scale:e}: coincident face with float rounding must be on_face");
        let r_lip = [0.01 * scale, scale, 0.0, 0.0];
        assert!(!on_face(q, &g, &r_lip, &m_zero, sub), "scale {scale:e}: 0.01 mm free lip must not be dropped as on_face");
    }

    // Region faces x = -0.5 + 1e-13 and y = 1e-13 lie on sample faces (h 1, sub 0.25).
    let region_box = |scale: f64| -> Arc<Tape> {
        let mut gr = Graph::new();
        let (x, y) = (gr.var(Var::X), gr.var(Var::Y));
        let (cx, cy) = (gr.constant(-0.5 + 1e-13), gr.constant(1e-13));
        let (dx, dy) = (gr.bin(BinOp::Sub, x, cx), gr.bin(BinOp::Sub, y, cy));
        let m = gr.bin(BinOp::Max, dx, dy);
        let k = gr.constant(scale);
        let root = gr.bin(BinOp::Mul, k, m);
        Arc::new(Tape::new(&gr, root))
    };
    let measure = |scale: f64| -> (f64, f64) {
        let setup = make_box_setup(vec![field_fix("box", region_box(scale))], plane_x_ge(1.0, 1.0));
        let ctx = Ctx::new(0.0, vec![]);
        let st = Study::new(&setup, &ctx).unwrap();
        let (cur, _, _, _) = super::super::classify::classify(&st).unwrap();
        let cells = super::super::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
        let mut held_parts = Vec::new();
        field_holds(&st, &cells, &[0], &mut held_parts).expect("field_holds must succeed");
        let area: f64 = held_parts.iter().flat_map(|p| &p.traces).map(|t| t.w).sum();
        let vol: f64 = held_parts.iter().map(|p| p.vol).sum();
        (area, vol)
    };
    let (base_area, base_vol) = measure(1.0);
    // x = -0.5 face (2.0) + y = 0 face (3.0).
    assert!((base_area - 5.0).abs() < 1e-6, "unit-scale traced area {base_area} vs 5.0");
    assert!((base_vol - 3.0).abs() < 1e-6, "unit-scale held volume {base_vol} vs 3.0");
    for scale in [1e-90, 1e90] {
        let (area, vol) = measure(scale);
        assert!((area - base_area).abs() < 1e-9, "scale {scale:e}: traced area {area} vs {base_area}");
        assert!((vol - base_vol).abs() < 1e-9, "scale {scale:e}: held volume {vol} vs {base_vol}");
    }
}

/// Tagged box rotated by `angle_z` about z.
fn tagged_box(lo: V3, hi: V3, angle_z: f64) -> Arc<Tape> {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (rx, ry) = if angle_z == 0.0 {
        (x, y)
    } else {
        let (c, s) = (g.constant(angle_z.cos()), g.constant(angle_z.sin()));
        let cx = g.bin(BinOp::Mul, c, x);
        let sy = g.bin(BinOp::Mul, s, y);
        let rx = g.bin(BinOp::Add, cx, sy);
        let sx = g.bin(BinOp::Mul, s, x);
        let cy = g.bin(BinOp::Mul, c, y);
        let ry = g.bin(BinOp::Sub, cy, sx);
        (rx, ry)
    };
    let mut axis_sdf = |v, a: f64, b: f64| {
        let mid = g.constant(0.5 * (a + b));
        let half = g.constant(0.5 * (b - a));
        let d = g.bin(BinOp::Sub, v, mid);
        let ad = g.un(UnOp::Abs, d);
        g.bin(BinOp::Sub, ad, half)
    };
    let dx = axis_sdf(rx, lo[0], hi[0]);
    let dy = axis_sdf(ry, lo[1], hi[1]);
    let dz = axis_sdf(z, lo[2], hi[2]);
    let m = g.bin(BinOp::Max, dx, dy);
    let root = g.bin(BinOp::Max, m, dz);
    let tagged = g.tag("bar", root);
    Arc::new(Tape::new(&g, tagged))
}

fn make_setup(physics: Physics, shape: Arc<Tape>, coef_val: f64, lo: V3, hi: V3, h: f64, fixes: Vec<Fix>, loads: Vec<Load>) -> Setup {
    let mut gc = Graph::new();
    let coef = gc.constant(coef_val);
    Setup {
        physics,
        shape,
        coef: Arc::new(Tape::new(&gc, coef)),
        coef_const: Some(coef_val),
        nu: None,
        strength: None,
        body: None,
        fixes,
        loads,
        lo,
        hi,
        h,
        pressure_grid: h,
        tol: 1e-10,
        support_margin: 0.0,
        modes: 0,
        density: None,
        transient: None,
        split_as: None,
        both_ways: false,
    }
}

#[test]
fn a_fix_is_shown_touching_by_the_cells_holding_most_as_by_every_cell() {
    // A bar from x 0 to 2 held over x > a: inside it, on a cell face, at its end face (touching by a
    // face), a rounding past it, and clear of it. Asked first of the cells holding the most, one
    // cell's overlap decides as asking every cell it reaches does.
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (zero, one, two) = (g.constant(0.0), g.constant(1.0), g.constant(2.0));
    let faces =
        [g.bin(BinOp::Sub, x, two), g.bin(BinOp::Sub, zero, x), g.bin(BinOp::Sub, y, one), g.bin(BinOp::Sub, zero, y), g.bin(BinOp::Sub, z, one), g.bin(BinOp::Sub, zero, z)];
    let shape = faces[1..].iter().fold(faces[0], |m, &f| g.bin(BinOp::Max, m, f));
    let ctx = Ctx::new(0.0, vec![]);
    for (a, touching) in [(0.25, true), (1.0, true), (1.5, true), (2.0, true), (2.0 + 1e-9, false), (2.5, false)] {
        let at = g.constant(a);
        let held = g.bin(BinOp::Sub, at, x);
        let mut setup = make_box_setup(vec![field_fix("held", Arc::new(Tape::new(&g, held)))], Arc::new(Tape::new(&g, zero)));
        (setup.shape, setup.lo, setup.hi) = (Arc::new(Tape::new(&g, shape)), [0.0; 3], [2.0, 1.0, 1.0]);
        let st = Study::new(&setup, &ctx).unwrap();
        let (cur, _, _, _) = super::super::classify::classify(&st).unwrap();
        let cells = super::super::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
        let mut held_parts = Vec::new();
        match field_holds(&st, &cells, &[0], &mut held_parts) {
            Ok(tables) => {
                let RegionSel::Field(rt) = &setup.fixes[0].region else { unreachable!() };
                let every = tables.keys().any(|&ci| {
                    let c = &cells.classified[ci];
                    let (ctr, size) = place(&st.grid, c);
                    let tape = c.tape.as_deref().unwrap_or(&setup.shape);
                    field::overlap(rt, tape, &ctx, ctr.map(|v| v - 0.5 * size), ctr.map(|v| v + 0.5 * size), size / crate::cells::K as f64 * f64::EPSILON.sqrt())
                });
                assert!(touching && every && field::touches(&st, &cells, &tables, 0), "held over x > {a}");
            }
            Err(e) => assert!(!touching && e.to_string().contains("touches no material"), "held over x > {a}: {e}"),
        }
    }
}
