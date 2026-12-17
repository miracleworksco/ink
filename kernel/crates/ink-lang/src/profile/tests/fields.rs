use super::*;

#[test]
fn a_drafted_wall_reads_its_plane() {
    let f = field("(polygon (vec (vec -5 -5) (vec 5 -5) (vec 5 5) (vec -5 5)) -45 0 2)");
    for (p, want) in [([3.8, 0.0, 1.0], -0.2 * 0.5f64.sqrt()), ([3.5, 0.0, 1.0], -0.5 * 0.5f64.sqrt()), ([4.5, 4.5, 1.0], 0.5 * 0.5f64.sqrt())] {
        let v = f(p);
        assert!((v - want).abs() < 1e-9, "at {p:?}: {v}, the distance {want}");
    }
    let f = field("(polygon (vec (vec -5 -5) (vec 5 -5) (vec 5 5) (vec -5 5)) 1 0 10)");
    let a = 1f64.to_radians();
    let want = (5.8 - (5.0 + 5.0 * a.tan())) * a.cos();
    let v = f([5.8, 5.8, 5.0]);
    assert!((v - want).abs() < 1e-9, "past the corner: {v}, the nearer wall's plane {want}");
}

#[test]
fn a_drafted_field_reads_the_distance_to_its_walls() {
    let (p, d, z0, z1) = mpm_plate();
    let tape = tape_of(&format!("(def f {})", drafted_src(&p, &d, z0, z1)));
    assert!(tape.len() <= 4000, "{} instructions", tape.len());
    let w = drafted_walls(&p, &d);
    let dist = wall_distance(&w, z0, z1);
    let mut rng = Rng(5);
    for z in [0.0, 0.1, 0.15] {
        let (sec, _) = w.solve(z).unwrap();
        let mut pts = Vec::new();
        while pts.len() < 60 {
            let (x, y) = (rng.range(-24.0, 33.0), rng.range(-52.0, 43.0));
            let e = exact(&sec, x, y);
            if e.abs() < 0.3 && e.abs() > 0.005 {
                pts.push(([x, y, z], e.signum()));
            }
        }
        let gs = crate::eval::eval_grads(&tape, &at_rest(), &pts.iter().map(|p| p.0).collect::<Vec<_>>());
        let mut ratios: Vec<f64> = pts
            .iter()
            .zip(&gs)
            .map(|(&([x, y, z], side), g)| {
                let (v, t) = (g[0], dist(x, y, z));
                assert!(v * side >= 0.1 * t && v.abs() <= t * (1.0 + 1e-9) + 1e-9, "({x}, {y}, {z}): {v} against {t} from the walls");
                assert!(g[1].hypot(g[2]).hypot(g[3]) <= 1.0 + 1e-9, "({x}, {y}, {z}): slope {g:?}");
                v * side / t
            })
            .collect();
        ratios.sort_by(f64::total_cmp);
        assert!(ratios[30] >= 0.9, "at z = {z}: the median {} of the distance", ratios[30]);
    }
    let v = crate::eval::eval_point(&tape, &at_rest(), [0.0, -45.0, 0.0]);
    assert!(v < -0.15, "6.4 deep: {v}");
}

#[test]
fn a_drafted_field_s_slope_is_at_most_1_where_its_construction_changes() {
    let (p, d, z0, z1) = mpm_plate();
    let tape = tape_of(&format!("(def f {})", drafted_src(&p, &d, z0, z1)));
    let at = |z: f64| crate::eval::eval_interval(&tape, &at_rest(), [29.0, 23.0, z].map(ink_core::interval::I::point), None);
    let (a, b) = (at(-0.168249779095), at(-0.168249779091));
    let apart = (b.lo - a.hi).max(a.lo - b.hi).max(0.0);
    assert!(apart <= (-0.168249779091f64 - -0.168249779095f64), "{a:?} {b:?}");
}

#[test]
fn a_drafted_line_is_read_about_its_middle() {
    let outline = |drafts: &str| format!("(polygon (vec (vec 0 0 -2.9e-09 0.02) (vec 10 0 0 0.02) (vec 10 10 0 0.02) (vec 0 10 0 0.02)) (vec {drafts}) 0 0.5)");
    let ctx = at_rest();
    for (src, p) in [
        (outline("45 45 45 45"), [10.494142347710815, -0.4941423507183473, 0.5]),
        (outline("-17 7 23 -11"), [0.005857652285083452, 0.005857652319153936, 0.0]),
        (outline("-17 7 23 -11"), [0.032487754636732445, 0.047742755832634313, 0.137]),
        (outline("-17 7 23 -11"), [0.10304780685314548, 0.1587229936052508, 0.5]),
    ] {
        let t = tape_of(&format!("(def f {src})"));
        let v = crate::eval::eval_interval(&t, &ctx, p.map(ink_core::interval::I::point), None);
        assert!(v.lo > 0.0, "{src} at {p:?}: [{:e}, {:e}] spans 0, 3e-7 outside", v.lo, v.hi);
    }
}

#[test]
fn a_drafted_profile_prunes_to_a_short_formula_in_small_cells() {
    use ink_core::interval::I;
    let src = "(polygon (vec (vec -10 -0.2) (vec -10 10) (vec 10 10) (vec 10 -0.4) (vec 0 -0.4 -0.2) (vec -0.5 -0.2)) -45 -0.2 0.2)";
    let ctx = at_rest();
    let root = std::sync::Arc::new(tape_of(&format!("(def f {src})")));
    let mut cells = vec![([-12.0, -7.0, -12.0], 24.0, root)];
    let mut rng = Rng(0x9e3779b97f4a7c15);
    let (mut widest, mut lens) = (0.0f64, Vec::new());
    for level in 1..=12 {
        let mut next = Vec::new();
        for (o, s, t) in &cells {
            let h = 0.5 * s;
            for k in 0..8 {
                let a: [f64; 3] = std::array::from_fn(|j| o[j] + if k >> j & 1 == 1 { h } else { 0.0 });
                let mut ch = vec![crate::tape::BOTH; t.len()];
                let v = crate::eval::eval_interval(t, &ctx, a.map(|x| I::new(x, x + h)), Some(&mut ch));
                if v.lo <= 0.0 && v.hi >= 0.0 {
                    if level == 12 {
                        widest = widest.max((v.hi - v.lo) / (h * 3f64.sqrt()));
                        lens.push(t.simplify(&ch).len());
                    }
                    next.push((a, h, std::sync::Arc::new(t.simplify(&ch))));
                }
            }
        }
        while next.len() > 64 {
            let i = (rng.f() * next.len() as f64) as usize;
            next.swap_remove(i);
        }
        cells = next;
    }
    lens.sort();
    let median = lens[lens.len() / 2];
    assert!(widest <= 1.0 + 1e-9 && median <= 32, "widest {widest} of a cell's diagonal, median {median} instructions");
}

// Double-double (~32 digits) to detect ULP-level slope excess.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
struct Dd(f64, f64);

impl Dd {
    fn k(v: f64) -> Dd {
        Dd(v, 0.0)
    }
    fn norm(hi: f64, lo: f64) -> Dd {
        let s = hi + lo;
        Dd(s, lo - (s - hi))
    }
    fn add(self, o: Dd) -> Dd {
        let s = self.0 + o.0;
        let bb = s - self.0;
        let e = (self.0 - (s - bb)) + (o.0 - bb);
        Dd::norm(s, e + self.1 + o.1)
    }
    fn neg(self) -> Dd {
        Dd(-self.0, -self.1)
    }
    fn mul(self, o: Dd) -> Dd {
        let p = self.0 * o.0;
        Dd::norm(p, self.0.mul_add(o.0, -p) + self.0 * o.1 + self.1 * o.0)
    }
    fn div(self, o: Dd) -> Dd {
        let q = self.0 / o.0;
        let r = self.add(o.mul(Dd::k(q)).neg());
        Dd::norm(q, r.0 / o.0)
    }
    fn sqrt(self) -> Dd {
        if self.0 <= 0.0 {
            return Dd::k(0.0);
        }
        let x = self.0.sqrt();
        let r = self.add(Dd::k(x).mul(Dd::k(x)).neg());
        Dd::norm(x, r.0 / (2.0 * x))
    }
}

fn dd_grad(t: &crate::tape::Tape, p: [f64; 3]) -> (Dd, [Dd; 3]) {
    use crate::graph::{BinOp, UnOp, Var};
    use crate::tape::Op;
    let z = Dd::k(0.0);
    let mut v: Vec<(Dd, [Dd; 3])> = Vec::with_capacity(t.ssa.len());
    for ins in &t.ssa {
        let (a, b) = (ins.a as usize, ins.b as usize);
        let lin = |f: &dyn Fn(Dd, Dd) -> Dd, (x, dx): (Dd, [Dd; 3]), (y, dy): (Dd, [Dd; 3])| (f(x, y), [0, 1, 2].map(|k| f(dx[k], dy[k])));
        let r = match ins.op {
            Op::Const(c) => (Dd::k(c), [z; 3]),
            Op::Within(_) => (v[ins.c as usize].0, [z; 3]),
            Op::Var(Var::X | Var::Y | Var::Z) => {
                let j = match ins.op {
                    Op::Var(Var::X) => 0,
                    Op::Var(Var::Y) => 1,
                    _ => 2,
                };
                (Dd::k(p[j]), [0, 1, 2].map(|k| Dd::k(if k == j { 1.0 } else { 0.0 })))
            }
            Op::Tag(_) | Op::Lipschitz | Op::Real => v[a],
            Op::Frame => (z, [z; 3]),
            Op::Bin(BinOp::Add) => lin(&|x, y| x.add(y), v[a], v[b]),
            Op::Bin(BinOp::Sub) => lin(&|x, y| x.add(y.neg()), v[a], v[b]),
            Op::Bin(BinOp::Mul) => {
                let ((x, dx), (y, dy)) = (v[a], v[b]);
                (x.mul(y), [0, 1, 2].map(|k| dx[k].mul(y).add(dy[k].mul(x))))
            }
            Op::Bin(BinOp::Div) => {
                let ((x, dx), (y, dy)) = (v[a], v[b]);
                let q = x.div(y);
                (q, [0, 1, 2].map(|k| dx[k].add(dy[k].mul(q).neg()).div(y)))
            }
            Op::Bin(BinOp::Min) => {
                if v[a].0 <= v[b].0 {
                    v[a]
                } else {
                    v[b]
                }
            }
            Op::Bin(BinOp::Max) => {
                if v[a].0 >= v[b].0 {
                    v[a]
                } else {
                    v[b]
                }
            }
            Op::Bin(BinOp::Emax) => {
                let ((x, dx), (y, dy)) = (v[a], v[b]);
                if x.0 > 0.0 && y.0 > 0.0 {
                    let r = x.mul(x).add(y.mul(y)).sqrt();
                    (r, std::array::from_fn(|k| x.mul(dx[k]).add(y.mul(dy[k])).div(r)))
                } else if x.0 >= y.0 {
                    v[a]
                } else {
                    v[b]
                }
            }
            Op::Un(UnOp::Neg) => (v[a].0.neg(), v[a].1.map(Dd::neg)),
            Op::Un(UnOp::Square) => {
                let (x, dx) = v[a];
                (x.mul(x), dx.map(|d| d.mul(x).mul(Dd::k(2.0))))
            }
            Op::Un(UnOp::Sqrt) => {
                let (x, dx) = v[a];
                let r = x.sqrt();
                (r, dx.map(|d| if r.0 > 0.0 { d.div(r.mul(Dd::k(2.0))) } else { z }))
            }
            Op::Var(Var::Param(_)) => (z, [z; 3]),
            op => panic!("{op:?} in a drafted field"),
        };
        v.push(r);
    }
    v[v.len() - 1]
}

fn promise_excess(src: &str) -> Option<(Dd, [f64; 3])> {
    let doc = load(&format!("(def f {src})")).ok()?;
    let mut worst: Option<(Dd, [f64; 3])> = None;
    for node in &doc.g.nodes {
        let crate::graph::Node::Lipschitz(a, k, _) = *node else { continue };
        let k = doc.g.as_const(k).expect("a drafted promise's constant");
        let t = crate::tape::Tape::new(&doc.g, a);
        for x in [-10.0, -1.0, -0.3, 0.0, 0.004, 1.0] {
            for y in [-1.0, -0.004, 0.0, 1.0] {
                for z in [-0.02, -0.01, -0.005, 0.0, 0.005, 0.01, 0.02] {
                    let (_, g) = dd_grad(&t, [x, y, z]);
                    let over = g[0].mul(g[0]).add(g[1].mul(g[1])).add(g[2].mul(g[2])).sqrt().add(Dd::k(-k));
                    if worst.is_none_or(|w| over > w.0) {
                        worst = Some((over, [x, y, z]));
                    }
                }
            }
        }
    }
    worst
}

#[test]
fn a_drafted_profiles_promises_hold_in_real_numbers() {
    for src in [
        "(polygon (vec (vec -96.70866030515135 -0.41653411565695303) (vec -96.70866030515135 96.70866030515135) (vec 96.70866030515135 96.70866030515135) (vec 96.70866030515135 -0.8330682313139061) (vec 0.0 -0.8330682313139061 -0.2939028637685043) (vec -2.5553740565951535 -0.41653411565695303)) (vec -2.6115328216160507 0 -2.6115328216160507 -2.6115328216160507 -2.6115328216160507 -2.6115328216160507) -0.1277687028297577 0.1277687028297577)",
        "(polygon (vec (vec -112.21413049019851 -0.12157340354488907) (vec -112.21413049019851 112.21413049019851) (vec 112.21413049019851 112.21413049019851) (vec 112.21413049019851 -0.24314680708977815) (vec 0.0 -0.24314680708977815 -0.23441377092754592) (vec -0.17593704088099904 -0.12157340354488907)) -0.9288834944677701 -0.008796852044049952 0.008796852044049952)",
        "(polygon (vec (vec -0.016565269827376064 -3.174596157293424e-06) (vec -0.016565269827376064 0.016565269827376064) (vec 0.016565269827376064 0.016565269827376064) (vec 0.016565269827376064 -6.349192314586848e-06) (vec 0.0 -6.349192314586848e-06 -0.5341988189136128) (vec -2.799769430685777e-05 -3.174596157293424e-06)) -18.48080005810317 -1.3998847153428887e-06 1.3998847153428887e-06)",
    ] {
        let (over, at) = promise_excess(src).expect("promised leaves");
        assert!(over.0 <= 1e-28, "a promise exceeded by {} at {at:?}", over.0);
    }
}

#[test]
fn a_drafted_profiles_planes_and_cones_slope_at_most_1() {
    let t = tape_of("(def f (polygon (vec (vec 0 0) (vec 3 4) (vec 0 4)) 0 0 1))");
    for x in [-1.0, 0.5, 1.5, 2.0, 3.5] {
        for y in [-1.0, 1.0, 2.25, 3.0, 4.5] {
            for z in [0.25, 0.5, 0.75] {
                let (_, g) = dd_grad(&t, [x, y, z]);
                let slope = g[0].mul(g[0]).add(g[1].mul(g[1])).add(g[2].mul(g[2])).sqrt();
                assert!(slope <= Dd::k(1.0 + 1e-28), "sloped {} + {} at {:?}", slope.0, slope.1, [x, y, z]);
            }
        }
    }
    let (over, at) = promise_excess("(polygon (vec (vec -4 0 1) (vec 4 0 1)) 0.00000001 -1 1)").expect("promised leaves");
    assert!(over.0 <= 1e-28, "a promise exceeded by {} at {at:?}", over.0);
}

#[test]
fn a_filled_round_keeps_its_profile_in_its_box() {
    let src = "(def f (polygon (vec (vec 0 0) (vec 2 0) (vec 2 1) (vec 1 1 0 0.3) (vec 1 2) (vec 0 2))))";
    let tape = tape_of(src);
    let ctx = at_rest();
    let i = ink_core::interval::I::new;
    for b in [[i(3.0, 1e6), i(-1e6, 1e6)], [i(-1e6, 1e6), i(3.0, 1e6)], [i(-1e6, -1.0), i(-1e6, 1e6)]] {
        let v = crate::eval::eval_interval(&tape, &ctx, [b[0], b[1], i(0.0, 0.0)], None);
        assert!(v.lo > 0.0, "{b:?}: {v:?}");
    }
    let v = crate::eval::eval_point(&tape, &ctx, [1.05, 1.05, 0.0]);
    assert!(v < 0.0, "the fill: {v}");
}

#[test]
fn a_fill_is_held_to_its_corner() {
    let src = "(def f (polygon (vec (vec 0.8666265877365439 -0.02900635094611581) (vec 1.0 -0.06474364905389207 0 0.12) (vec 1.0 -0.1875) (vec 2.0 -0.1875) (vec 2.0 0.1875) (vec 1.0 0.1875) (vec 1.0 0.06474364905389207 0 0.12) (vec 0.8666265877365439 0.02900635094611581))))";
    let tape = tape_of(src);
    let ctx = at_rest();
    for (p, outside) in [([0.98, -0.12], true), ([0.98, 0.12], true), ([0.99, -0.08], false), ([0.96, 0.0], false)] {
        let v = crate::eval::eval_point(&tape, &ctx, [p[0], p[1], 0.0]);
        assert_eq!(v > 0.0, outside, "{p:?}: {v}");
    }
}

/// Drafted profiles whose arcs meet walls of other drafts, so corners move on square
/// roots: the lowering reads each arc as its cone beside a straight profile of linearly
/// moving corners where it can.
fn mixed_drafts() -> Vec<(String, String)> {
    let (p, d, z0, z1) = mpm_plate();
    let mut out = vec![("the plate".to_string(), drafted_src(&p, &d, z0, z1))];
    let (p, d, z0, z1) = super::drafted::slab();
    out.push(("the slab".into(), drafted_src(&p, &d, z0, z1)));
    let (name, p, d) = profiles().remove(0);
    out.push((name.into(), drafted_src(&p, &d, -6.0, 8.0)));
    out
}

#[test]
fn a_mixed_draft_plate_reads_its_moving_lines_with_no_quotient_but_by_constants() {
    use crate::graph::BinOp;
    use crate::tape::Op;
    let (p, d, z0, z1) = mpm_plate();
    let tape = tape_of(&format!("(def f {})", drafted_src(&p, &d, z0, z1)));
    for ins in &tape.ssa {
        if let Op::Bin(BinOp::Div) = ins.op {
            assert!(matches!(tape.ssa[ins.b as usize].op, Op::Const(_)), "a quotient by a variable, as a normalised moving line reads");
        }
    }
}

#[test]
fn mixed_drafts_promises_hold_in_real_numbers_throughout() {
    use rayon::prelude::*;
    for (name, src) in mixed_drafts() {
        let doc = load(&format!("(def f {src})")).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let tape = crate::tape::Tape::new(&doc.g, def_f(&doc));
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        let mut rng = Rng(17);
        for _ in 0..20000 {
            let p = [rng.range(-60.0, 60.0), rng.range(-60.0, 60.0), rng.range(-8.0, 9.0)];
            if crate::eval::eval_point(&tape, &at_rest(), p) < 0.0 {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        let leaves: Vec<_> = doc
            .g
            .nodes
            .iter()
            .filter_map(|n| match *n {
                crate::graph::Node::Lipschitz(a, k, _) => Some((crate::tape::Tape::new(&doc.g, a), doc.g.as_const(k).expect("a drafted promise's constant"))),
                _ => None,
            })
            .collect();
        assert!(!leaves.is_empty() && lo[0] < hi[0], "{name}: promised leaves inside");
        leaves.par_iter().enumerate().for_each(|(i, (t, k))| {
            let mut rng = Rng(0x9e3779b97f4a7c15 ^ i as u64);
            for _ in 0..500 {
                let p: [f64; 3] = std::array::from_fn(|j| rng.range(lo[j] - 1.0, hi[j] + 1.0));
                let (_, g) = dd_grad(t, p);
                let over = g[0].mul(g[0]).add(g[1].mul(g[1])).add(g[2].mul(g[2])).sqrt().add(Dd::k(-k));
                assert!(over.0 <= 1e-28, "{name}: a promise exceeded by {} at {p:?}", over.0);
            }
        });
    }
}

#[test]
fn a_mixed_draft_plate_is_its_sections_at_every_height() {
    let (p, d, z0, z1) = mpm_plate();
    drafted_signs(&p, &d, z0, z1, 16, "the plate").unwrap();
}

#[test]
fn a_mixed_draft_plate_reads_its_sign_beside_every_corner() {
    // Arcs read through their walls' corners carve and add kites and wedges by planes
    // within an arc's width of that corner, which the edge probes of `drafted_signs` can
    // step past; so probe densely about every corner of the section at many heights.
    use rayon::prelude::*;
    let (p, d, z0, z1) = mpm_plate();
    let tape = tape_of(&format!("(def f {})", drafted_src(&p, &d, z0, z1)));
    let w = drafted_walls(&p, &d);
    (0..41).into_par_iter().for_each(|i| {
        let z = z0 + (z1 - z0) * (i as f64 + 0.5) / 41.0;
        let sec = w.solve(z).unwrap().0;
        let allow = 100.0 * 1e-9 * 120.0;
        let mut rng = Rng(i as u64 + 1);
        for c in &sec {
            for _ in 0..60 {
                let (x, y) = (c[0] + rng.range(-0.8, 0.8), c[1] + rng.range(-0.8, 0.8));
                let (v, e) = (crate::eval::eval_point(&tape, &at_rest(), [x, y, z]), exact(&sec, x, y));
                assert!((v < 0.0) == (e < 0.0) || e.abs() <= allow, "sign at ({x}, {y}, {z}): {v} against {e}");
                assert!(v.abs() <= e.abs() * (1.0 + 1e-9) + allow, "over the distance at ({x}, {y}, {z}): {v} against {e}");
            }
        }
    });
}

#[test]
fn a_rounded_polygon_reads_exact_side_distance_past_its_rounds_and_fillets_smoothly() {
    // Exact gusset-bracket L-profile: inside corner (6, 14) rounded R=14 (center (20, 0),
    // lower tangent end (6, 0), upper tangent end (20, 14)).
    let l_prof = "(polygon (vec (vec 0 -70) (vec 6 -70) (vec 6 14 0 14) (vec 120 14) (vec 120 20) (vec 0 20)))";
    let tape = tape_of(&format!("(def f {l_prof})"));
    let ctx = at_rest();
    // In the former 22.5-degree wedge past (6, 0): (12, -2) must read exact 6.0 (not 5.754),
    // with unit normal [1, 0, 0].
    let g = ink_core::eval::eval_grads(&tape, &ctx, &[[12.0, -2.0, 0.0], [12.0, -0.001, 0.0], [12.0, 0.001, 0.0]]);
    assert!((g[0][0] - 6.0).abs() < 1e-12, "distance at (12, -2): got {}", g[0][0]);
    assert!((g[0][1] - 1.0).abs() < 1e-12 && g[0][2].abs() < 1e-12, "normal at (12, -2): {:?}", g[0]);
    // Smooth transition across the tangent-end line y = 0: no jump in value or normal.
    assert!((g[1][0] - 6.0).abs() < 1e-12 && (g[2][0] - 6.0).abs() < 1e-7, "values across y=0: {} vs {}", g[1][0], g[2][0]);
    let dot_n = g[1][1] * g[2][1] + g[1][2] * g[2][2];
    assert!(dot_n > 0.99999, "no crease across tangent end y=0: {:?} vs {:?}", g[1], g[2]);

    // Fillet-union of a gusset rib onto the extruded rounded L-profile must have no crease across z = -1.1.
    let bracket_src = r#"(import "std")
        (def frame (gusset-y (vec (vec 0 -70) (vec 6 -70) (vec 6 14 0 14) (vec 120 14) (vec 120 20) (vec 0 20)) -25 25))
        (def tri (vec (vec 5 15) (vec 5 -62) (vec 12 -62) (vec 98 8) (vec 98 15)))
        (def gusset (gusset-y tri -3 3))
        (def f (fillet-union frame gusset 6 90))"#;
    let ft = tape_of(bracket_src);
    // Trace the fillet surface at y = 6.0 (midway along the R=6 fillet on the +y side of the gusset)
    // across z = -3..+3 in 0.05 mm steps: on the R=14 round the true tangent turns ~0.2 deg per 0.05 mm
    // step, whereas the old circle-wedge crease jumped 2.8 deg instantaneously at z ~ -1.1.
    let surf_x = |z: f64| {
        let (mut lo, mut hi) = (6.0, 20.0);
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if crate::eval::eval_point(&ft, &ctx, [mid, 6.0, z]) <= 0.0 { lo = mid } else { hi = mid }
        }
        0.5 * (lo + hi)
    };
    let mut prev_n: Option<[f64; 3]> = None;
    for k in -60..=60 {
        let z = k as f64 * 0.05;
        let x = surf_x(z);
        let gr = ink_core::eval::eval_grads(&ft, &ctx, &[[x, 6.0, z]])[0];
        let len = (gr[1] * gr[1] + gr[2] * gr[2] + gr[3] * gr[3]).sqrt();
        let n = [gr[1] / len, gr[2] / len, gr[3] / len];
        if let Some(p) = prev_n {
            let cos = (p[0] * n[0] + p[1] * n[1] + p[2] * n[2]).clamp(-1.0, 1.0);
            let deg = cos.acos().to_degrees();
            assert!(deg < 0.35, "fillet normal jumped {deg:.2} deg at z={z:.2} (x={x:.4}): {p:?} -> {n:?}");
        }
        prev_n = Some(n);
    }

    // General angles (60 deg acute -> 120 deg sweep split into 2 arcs, and 120 deg obtuse -> 60 deg sweep):
    // both exact in their wedges past each round's end and 1-Lipschitz everywhere.
    let acute = [
        [0.0, 0.0, 0.0, 0.0],
        [40.0, 0.0, 0.0, 0.0],
        [40.0, 5.0, 0.0, 0.0],
        [10.0, 5.0, 0.0, 4.0],
        [30.0, 39.64101615137755, 0.0, 0.0],
        [25.669872981077807, 42.14101615137755, 0.0, 0.0],
        [0.0, 5.0, 0.0, 0.0],
    ];
    let obtuse = [[0.0, 0.0, 0.0, 0.0], [60.0, 0.0, 0.0, 0.0], [60.0, 6.0, 0.0, 0.0], [20.0, 6.0, 0.0, 6.0], [0.0, 17.547005383792516, 0.0, 0.0], [-4.0, 24.0, 0.0, 0.0]];
    for (name, pts) in [("acute-60", &acute[..]), ("obtuse-120", &obtuse[..])] {
        let sec = drafted_walls(pts, &vec![0.0; pts.len()]).solve(0.0).unwrap().0;
        let psrc: Vec<String> = pts.iter().map(|p| format!("(vec {} {} {} {})", p[0], p[1], p[2], p[3])).collect();
        let t = tape_of(&format!("(def f (polygon (vec {})))", psrc.join(" ")));
        let mut rng = Rng(0x517cc1b727220a95);
        for _ in 0..400 {
            let x = rng.range(-5.0, 65.0);
            let y = rng.range(-5.0, 45.0);
            let gr = ink_core::eval::eval_grads(&t, &ctx, &[[x, y, 0.0]])[0];
            let gnorm = (gr[1] * gr[1] + gr[2] * gr[2]).sqrt();
            assert!(gnorm <= 1.0 + 1e-12, "{name}: Lipschitz-1 exceeded at ({x}, {y}): |grad| = {gnorm}");
            let e = exact(&sec, x, y);
            if e.abs() > 1e-4 {
                assert!((gr[0] < 0.0) == (e < 0.0), "{name}: sign mismatch at ({x}, {y}): {} vs {e}", gr[0]);
                assert!(gr[0].abs() <= e.abs() + 1e-6, "{name}: field {} exceeds exact distance {e} at ({x}, {y})", gr[0]);
            }
        }
        // Check a point in the wedge right past the horizontal wall's tangent end (y = 10, well past y = 6):
        let probe = if name == "acute-60" { [28.0, 8.0] } else { [35.0, 10.0] };
        let v = crate::eval::eval_point(&t, &ctx, [probe[0], probe[1], 0.0]);
        let e = exact(&sec, probe[0], probe[1]);
        assert!((v - e).abs() < 1e-9, "{name}: wedge distance at {probe:?} got {v} vs exact {e}");
    }

    // Adversarial control: a sharp L-profile (round = 0) still keeps a sharp corner (distance to (6, 14) is hypot).
    let sharp = tape_of("(def f (polygon (vec (vec 0 -70) (vec 6 -70) (vec 6 14) (vec 120 14) (vec 120 20) (vec 0 20))))");
    let v_sharp = crate::eval::eval_point(&sharp, &ctx, [12.0, 8.0, 0.0]);
    assert!((v_sharp - 6.0).abs() < 1e-9, "sharp L still reads straight wall distance 6.0: {v_sharp}");
}

#[test]
fn nearly_semicircular_round_preserves_the_first_tangent_far_from_the_arc() {
    let mut doc = load("(def f x)").unwrap();
    for angle in [1.1e-6_f64, 1.2e-6] {
        let round = T::Round { c: [0.0; 2], r: 1.0, n0: [1.0, 0.0], n1: [-angle.cos(), angle.sin()], drafted: vec![] };
        let f = doc.lower_profile(&round, None).unwrap();
        let t = crate::tape::Tape::new(&doc.g, f);
        let value = crate::eval::eval_point(&t, &at_rest(), [1.0, -1e6, 0.0]);
        assert!(value.abs() < 1e-12, "point on tangent read {value}");
    }
}
