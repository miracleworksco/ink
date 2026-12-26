//! std's sheet metal past whole-width bends: tabs and lances that fold only their own strip, hems (closed,
//! open, teardrop), per-bend K-factors, and the rules that judge them. Sizes are hand calculations; faces are
//! found by bisecting the folded field and must land within 1e-6. 2 mm sheet, K 0.4, inside radius 2 unless
//! said, so a 90 degree bend's allowance is BA = (pi / 2)(2 + 0.8) = 4.39823 (SOLIDWORKS Help, K-Factor).

use ink::claims::{ClaimOptions, Status, run_asserts};
use ink::eval::eval_point;
use ink::lang::Value;
use ink::query::slice_checked;
use ink::tape::Tape;
use ink::view::ModelView;
use std::path::Path;
use std::sync::Arc;

const TH: f64 = 2.0;

fn ba(deg: f64, r: f64, k: f64) -> f64 {
    deg.to_radians() * (r + k * TH)
}

struct Sheet(ModelView);

fn sheet(src: &str) -> Sheet {
    let doc = ink::load_str(&format!("(import \"std\")\n{src}"), "sheet", Path::new(".")).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    Sheet(ModelView::new(doc, ctx))
}

fn refusal(src: &str) -> String {
    match ink::load_str(&format!("(import \"std\")\n{src}\n(def f (sheet-folded S))"), "sheet", Path::new(".")) {
        Ok(_) => panic!("loaded: {src}"),
        Err(e) => e.message,
    }
}

impl Sheet {
    fn tape(&self, name: &str) -> Tape {
        let Value::Field(f, _) = self.0.doc.def(name).unwrap_or_else(|| panic!("no def {name}")).clone() else { panic!("{name} is not a field") };
        Tape::new(&self.0.doc.g, f)
    }
    fn at(&self, name: &str, p: [f64; 3]) -> f64 {
        eval_point(&self.tape(name), &self.0.ctx, p)
    }
    fn inside(&self, p: [f64; 3]) -> bool {
        self.at("f", p) < 0.0
    }
    /// Where the folded part's surface crosses from `a` (one side) to `b` (the other), as the distance from `a`.
    fn face(&self, a: [f64; 3], b: [f64; 3]) -> f64 {
        let t = self.tape("f");
        let at = |s: f64| eval_point(&t, &self.0.ctx, [0, 1, 2].map(|i| a[i] + s * (b[i] - a[i])));
        let (mut lo, mut hi) = (0.0, 1.0);
        let inside = at(lo) < 0.0;
        assert_ne!(inside, at(hi) < 0.0, "no face between {a:?} and {b:?}");
        for _ in 0..80 {
            let m = 0.5 * (lo + hi);
            if (at(m) < 0.0) == inside { lo = m } else { hi = m }
        }
        let d: f64 = (0..3).map(|i| (b[i] - a[i]).powi(2)).sum::<f64>().sqrt();
        lo * d
    }
    fn claims(&mut self) -> Vec<(String, Status)> {
        run_asserts(&mut self.0, None, false, ClaimOptions::default()).unwrap().asserts.into_iter().map(|a| (a.name, a.check.status)).collect()
    }
}

fn near(got: f64, want: f64, what: &str) {
    assert!((got - want).abs() < 1e-6, "{what}: {got} against {want}");
}

fn holds(s: &mut Sheet) {
    for (n, st) in s.claims() {
        assert_eq!(st, Status::Holds, "{n}");
    }
}

fn fails(src: &str, claim: &str) {
    let got = sheet(src).claims().into_iter().find(|(n, _)| n == claim).unwrap_or_else(|| panic!("no claim {claim}")).1;
    assert_eq!(got, Status::Fails, "{claim}");
}

const RULES: &str = "(require flanges (empty (sheet-short-flanges S 4)))
(require holes (empty (sheet-holes-near-bends S 2.5)))
(require reliefs (empty (sheet-unrelieved S)))
(require collisions (empty (sheet-collisions S)))";

// An 80 x 30 plate with two 20 x 20 tabs on its top edge (x 10..30 and 50..70), each relieved 2 wide and
// 6.5 deep beside it (BA / 2 + th + r = 6.19911 the least).
const TABS: &str = "(polygon (vec (vec 0 -30) (vec 80 -30) (vec 80 0) (vec 72 0) (vec 72 -6.5) (vec 70 -6.5) (vec 70 20)
  (vec 50 20) (vec 50 -6.5) (vec 48 -6.5) (vec 48 0) (vec 32 0) (vec 32 -6.5) (vec 30 -6.5) (vec 30 20) (vec 10 20)
  (vec 10 -6.5) (vec 8 -6.5) (vec 8 0) (vec 0 0)))";

#[test]
fn one_of_two_tabs_on_an_edge_folds_and_the_other_stays_flat() {
    let h = 0.5 * ba(90.0, 2.0, 0.4);
    let mut s = sheet(&format!(
        "(def S (sheet {TABS} (vec) 2 0.4 (vec (sheet-tab (vec 10 0) (vec 30 0) 90 2))))
(def f (sheet-folded S))
(def up (sheet-frame S 20 10 -1))
(def flat (sheet-frame S 60 10 1))
(require up-behind (subset (place (probe 5 0 -0.05) up) f))
(require up-ahead (disjoint f (place (probe 5 0 0.05) up)))
(require flat-behind (subset (place (probe 0 0 -0.05) flat) f))
(require flat-ahead (disjoint f (place (probe 0 0 0.05) flat)))
{RULES}"
    ));
    // the folded tab: outside face r + th past the zone's start, inside face r past it, its end the 20 - BA / 2
    // of flat past its zone above the bend's top r + th
    near(s.face([20.0, 0.8, 10.0], [20.0, 4.0, 10.0]), r_th(2.0) - h - 0.8, "outside face, from y 0.8");
    near(s.face([20.0, 0.8, 10.0], [20.0, -3.0, 10.0]), 0.8 - (r_th(2.0) - TH - h), "inside face, from y 0.8");
    near(s.face([20.0, 0.8, 10.0], [20.0, 0.8, 30.0]), r_th(2.0) + 20.0 - h - 10.0, "top, from z 10");
    // the other tab, flat and in place; the plate between
    near(s.face([60.0, 10.0, 1.0], [60.0, 10.0, 5.0]), 1.0, "the other tab's top face");
    assert!(!s.inside([60.0, 1.0, 10.0]) && !s.inside([20.0, 10.0, 1.0]) && s.inside([40.0, -10.0, 1.0]));
    assert!(!s.inside([9.0, -3.0, 1.0]), "the relief");
    holds(&mut s);
}

#[test]
fn space_beside_a_folded_tab_proves_clear_of_the_plate_it_left() {
    // The plate keeps what the tab does not take. Cut only to the tab's sides (x 10 and 30), the cut's edge met
    // the relief's there and left a fin of zero, neither inside nor out, standing 20 high beside the folded tab:
    // no interval search proves anything crossing it clear. A box across it 11..13 out: 9.2 from the tab's
    // outside face, more from the plate. Moved to 5..7 out it is 3.2 from that face and fails.
    let mut s = sheet(&format!(
        "(def S (sheet {TABS} (vec) 2 0.4 (vec (sheet-tab (vec 10 0) (vec 30 0) 90 2))))
(def f (sheet-folded S))
(require clear-across-the-fin (clearance f (box-bounds 9 11 11 13 0 2) 5))
(require short-of-the-face (clearance f (box-bounds 9 11 5 7 0 2) 5))"
    ));
    let got = s.claims();
    assert_eq!(got.iter().find(|c| c.0 == "clear-across-the-fin").unwrap().1, Status::Holds);
    assert_eq!(got.iter().find(|c| c.0 == "short-of-the-face").unwrap().1, Status::Fails);
}

#[test]
fn a_folded_tab_leaves_no_face_where_it_lay_flat() {
    // The exact cut can read zero along a tab's old edge. Prove a whole neighborhood
    // clear on both sides, including the edge, without changing the cut.
    let clear = |s: &Sheet, p: [f64; 3]| {
        let b = p.map(|v| ink::interval::I::new(v - 0.01, v + 0.01));
        assert!(ink::sign::air(&s.tape("f"), &s.0.ctx, b), "material near {p:?}");
    };
    let h = 0.5 * ba(90.0, 2.0, 0.4);
    let s = sheet(&format!(
        "(def S (sheet {TABS} (vec) 2 0.4 (vec (sheet-tab (vec 10 0) (vec 30 0) 90 2) (sheet-tab (vec 50 0) (vec 70 0) 90 2))))
(def f (sheet-folded S))"
    ));
    for p in [[10.0, 12.0, 1.0], [30.0, 12.0, 1.0], [50.0, 5.0, 1.0], [70.0, 18.0, 1.0]] {
        clear(&s, p);
    }
    // A lance's sides and tip, cut from the plate by its slots, likewise.
    let l = sheet(&lance(20.0, 2.0));
    for p in [[30.0, 30.0, 1.0], [50.0, 30.0, 1.0], [40.0, 40.0, 1.0]] {
        clear(&l, p);
    }
    // The part's box, each face found from both sides: the plate's 80 wide, from its far edge to the tabs'
    // outside faces, and up to the tabs' ends.
    let t = ink::query::tight_box(&Arc::new(s.tape("f")), &s.0.ctx, [-50.0; 3], [130.0; 3], &[0, 1, 2], 1e-7);
    for (k, (lo, hi)) in [(0.0, 80.0), (-30.0, r_th(2.0) - h), (0.0, r_th(2.0) + 20.0 - h)].into_iter().enumerate() {
        near(t.lo[k], lo, "the box's low face");
        near(t.hi[k], hi, "the box's high face");
        assert!(t.loose()[k] < 1e-6, "axis {k} is found from both sides: {t:?}");
    }
}

fn r_th(r: f64) -> f64 {
    r + TH
}

#[test]
fn two_tabs_on_one_edge_fold_apart_each_its_own_way() {
    let h = 0.5 * ba(90.0, 2.0, 0.4);
    let mut s = sheet(&format!(
        "(def S (sheet {TABS} (vec) 2 0.4 (vec (sheet-tab (vec 10 0) (vec 30 0) 90 2) (sheet-tab (vec 50 0) (vec 70 0) -90 2))))
(def f (sheet-folded S))
{RULES}"
    ));
    near(s.face([20.0, 0.8, 10.0], [20.0, 0.8, 30.0]), r_th(2.0) + 20.0 - h - 10.0, "the up tab's top, from z 10");
    // folded down, mirrored about the sheet's middle (z = 1)
    near(s.face([60.0, 0.8, -8.0], [60.0, 0.8, -28.0]), r_th(2.0) + 20.0 - h - TH - 8.0, "the down tab's end, from z -8");
    near(s.face([60.0, 0.8, -8.0], [60.0, 4.0, -8.0]), r_th(2.0) - h - 0.8, "the down tab's outside face");
    holds(&mut s);
    // A second bend on one tab does not claim the untouched neighbor tab in lineage or sheet-frame.
    let mut s2 = sheet(&format!(
        "(def S (sheet {TABS} (vec) 2 0.4 (vec (sheet-tab (vec 10 0) (vec 30 0) 90 2)
  (sheet-bend (vec 10 10) (vec 30 10) 90 2) (sheet-tab (vec 50 0) (vec 70 0) -90 2)
  (sheet-bend (vec 50 10) (vec 70 10) 90 2))))
(def f (sheet-folded S))
(def fr (sheet-frame S 60 15 1))
(require on-second-tab (subset (place (probe 0 0 -0.05) fr) f))"
    ));
    holds(&mut s2);
    // Lineage is independent of bend declaration order even across distinct containing tabs:
    // tab U contains base bend A and its oblique child B plus spur tab D; separate tab T contains C
    // whose unclipped half-plane reaches A (tying A and B in both tab count and raw in-degree).
    let poly = "(polygon (vec (vec -10 0) (vec -2 0) (vec -2 6.5) (vec 0 6.5) (vec 0 -35) (vec 20 -35)
      (vec 20 6.5) (vec 22 6.5) (vec 22 0) (vec 34 0) (vec 34 -70) (vec 70 -70) (vec 70 50) (vec 50 50)
      (vec 50 14) (vec 37 14) (vec 37 40) (vec 35 40) (vec 35 7.5) (vec -10 7.5)))";
    let a = "(sheet-bend (vec 40 50) (vec 40 -70) 90 2)";
    let b = "(sheet-bend (vec 44 28) (vec 62 64) -45 2)";
    let t = "(sheet-tab (vec 20 0) (vec 0 0) 90 2)";
    let c = "(sheet-bend (vec 25 -5) (vec -5 -35) -45 2)";
    let u = "(sheet-tab (vec 34 55) (vec 34 -75) -20 2)";
    let d = "(sheet-tab (vec 35 25) (vec 37 25) 45 2)";
    for order in [format!("{a} {b} {t} {c} {u} {d}"), format!("{b} {a} {t} {c} {u} {d}"), format!("{c} {b} {t} {a} {d} {u}")] {
        let mut so = sheet(&format!(
            "(def S (sheet {poly} (vec) 2 0.4 (vec {order})))
(def f (sheet-folded S))
(def fr (sheet-frame S 16 -28 1))
(require on-c (subset (place (probe 0 0 -0.05) fr) f))
(require collisions (empty (sheet-collisions S)))"
        ));
        holds(&mut so);
    }
}

#[test]
fn a_tab_needs_slots_at_least_th_wide_beside_it() {
    // the plain bend would fold the second tab with the first
    fails(&format!("(def S (sheet {TABS} (vec) 2 0.4 (vec (sheet-bend (vec 10 0) (vec 30 0) 90 2))))\n{RULES}"), "reliefs");
    // a tab with an ear 1 beside it: the slot is narrower than th, so the tab tears from it
    let ear = "(polygon (vec (vec 0 -30) (vec 60 -30) (vec 60 0) (vec 45 0) (vec 45 20) (vec 31 20) (vec 31 -6.5) (vec 30 -6.5)
      (vec 30 20) (vec 10 20) (vec 10 -6.5) (vec 8 -6.5) (vec 8 0) (vec 0 0)))";
    let unrelieved = sheet(&format!("(def S (sheet {ear} (vec) 2 0.4 (vec (sheet-tab (vec 10 0) (vec 30 0) 90 2))))\n(def f (sheet-folded S))"));
    assert!(unrelieved.inside([31.5, 10.0, 1.0]), "the ear beside the narrow slot stays flat");
    fails(&format!("(def S (sheet {ear} (vec) 2 0.4 (vec (sheet-tab (vec 10 0) (vec 30 0) 90 2))))\n{RULES}"), "reliefs");
}

// An 80 x 60 plate with a 20 wide tab lanced from it: a U-shaped slot 2 wide round x 30..50, from 6.5 behind
// the bend line at y 20 to y 42; the tab folds up along y = 20 and ends l = 20 past it.
fn lance(l: f64, slot: f64) -> String {
    let (tip, top) = (20.0 + l, 20.0 + l + slot);
    format!(
        "(def S (sheet (polygon (vec (vec 0 0) (vec 80 0) (vec 80 60) (vec 0 60)))
  (vec (polygon (vec (vec 28 13.5) (vec 30 13.5) (vec 30 {top}) (vec 28 {top})))
       (polygon (vec (vec 50 13.5) (vec 52 13.5) (vec 52 {top}) (vec 50 {top})))
       (polygon (vec (vec 28 {tip}) (vec 52 {tip}) (vec 52 {top}) (vec 28 {top}))))
  2 0.4 (vec (sheet-lance (vec 30 20) (vec 50 20) 90 2 {l}))))
(def f (sheet-folded S))
{RULES}"
    )
}

#[test]
fn folding_removes_only_the_material_that_moves() {
    // The three slots overlap by 0.005 at the corners. Even a valid relief can leave
    // material closer than th/100 to both the side and the tip.
    let mut s = sheet(
        "(def S (sheet (polygon (vec (vec 0 0) (vec 80 0) (vec 80 60) (vec 0 60)))
  (vec (polygon (vec (vec 28 13.5) (vec 30 13.5) (vec 30 40.005) (vec 28 40.005)))
       (polygon (vec (vec 50 13.5) (vec 52 13.5) (vec 52 40.005) (vec 50 40.005)))
       (polygon (vec (vec 29.995 40) (vec 50.005 40) (vec 50.005 42) (vec 29.995 42))))
  2 0.4 (vec (sheet-lance (vec 30 20) (vec 50 20) 90 2 20))))
(def flat (sheet-flat S))
(def f (sheet-folded S))
(require reliefs (empty (sheet-unrelieved S)))",
    );
    holds(&mut s);
    let p = [29.99, 40.01, 1.0];
    assert!(s.at("flat", p) < 0.0 && s.inside(p), "stationary corner lost at {p:?}");

    // An unrelieved tab still leaves all the material beside it in place.
    let u = sheet(
        "(def S (sheet (polygon (vec (vec 0 0) (vec 80 0) (vec 80 60) (vec 0 60)))
  (vec) 2 0.4 (vec (sheet-tab (vec 30 20) (vec 50 20) 90 2))))
(def f (sheet-folded S))",
    );
    assert!(u.inside([29.99, 30.0, 1.0]) && u.inside([50.01, 30.0, 1.0]));
    assert!(!u.inside([30.01, 30.0, 1.0]));
}

#[test]
fn a_lanced_tab_folds_out_of_the_plate_and_leaves_the_rest_flat() {
    let h = 0.5 * ba(90.0, 2.0, 0.4);
    let mut s = sheet(&lance(20.0, 2.0));
    near(s.face([40.0, 20.8, 10.0], [40.0, 24.0, 10.0]), 20.0 - h + r_th(2.0) - 20.8, "outside face, from y 20.8");
    near(s.face([40.0, 20.8, 10.0], [40.0, 17.0, 10.0]), 20.8 - (20.0 - h + 2.0), "inside face, from y 20.8");
    near(s.face([40.0, 20.8, 10.0], [40.0, 20.8, 30.0]), r_th(2.0) + 20.0 - h - 10.0, "top, from z 10");
    assert!(!s.inside([40.0, 30.0, 1.0]), "where the tab was");
    assert!(s.inside([40.0, 50.0, 1.0]) && s.inside([20.0, 30.0, 1.0]), "the plate past its tip and beside it");
    holds(&mut s);
    let narrow = sheet(&lance(20.0, 1.0));
    assert!(narrow.inside([40.0, 41.5, 1.0]), "the plate beyond a narrow slot remains solid");
    // A 2 mm round tool cutting a 2 mm U-slot leaves rounded outer corners at the tip; reliefs must accept it.
    let mut round_u = sheet(
        "(def S (sheet (polygon (vec (vec 0 0) (vec 80 0) (vec 80 60) (vec 0 60)))
  (vec (polygon (vec (vec 28 13.5) (vec 30 13.5) (vec 30 41) (vec 28 41)))
       (polygon (vec (vec 50 13.5) (vec 52 13.5) (vec 52 41) (vec 50 41)))
       (polygon (vec (vec 29 40) (vec 51 40) (vec 51 42) (vec 29 42)))
       (move (circle-2d 1) 29 41 0) (move (circle-2d 1) 51 41 0))
  2 0.4 (vec (sheet-lance (vec 30 20) (vec 50 20) 90 2 20))))
(def f (sheet-folded S))
(require reliefs (empty (sheet-unrelieved S)))",
    );
    holds(&mut round_u);
    assert!(round_u.inside([51.9, 41.9, 1.0]) && !round_u.inside([51.5, 41.5, 1.0]));
    // An oblique child bend on the lance clips its curved zone to the lance's footprint (no plate duplicated).
    let child = sheet(
        "(def S (sheet (polygon (vec (vec 0 0) (vec 80 0) (vec 80 60) (vec 0 60)))
  (vec (polygon (vec (vec 28 13.5) (vec 30 13.5) (vec 30 42) (vec 28 42)))
       (polygon (vec (vec 50 13.5) (vec 52 13.5) (vec 52 42) (vec 50 42)))
       (polygon (vec (vec 28 40) (vec 52 40) (vec 52 42) (vec 28 42))))
  2 0.4 (vec (sheet-lance (vec 30 20) (vec 50 20) 90 2 20) (sheet-bend (vec 24 30) (vec 56 36) 45 2))))
(def f (sheet-folded S))",
    );
    // x = 25 lies outside the lance (x in 30..50) on the oblique child's line; it must not roll up at z = 12..16.
    assert!(!child.inside([25.0, 20.8, 14.0]), "neighbor plate outside lance must not roll into child zone");
}

#[test]
fn a_lanced_tab_is_cut_free_and_long_enough() {
    // its tip slot 1 wide, under th
    fails(&lance(20.0, 1.0), "reliefs");
    // 5 long: 2.80 of flange past its zone, under 4 th + r from the mold line (3 th at 90 degrees)
    fails(&lance(5.0, 2.0), "flanges");
}

#[test]
fn a_bend_s_own_k_factor_sets_its_allowance_and_the_flat_still_folds_to_its_length() {
    // An L from a 60 long strip bent along x = 30: the outside legs, less the bend deduction 2 (r + th) - BA,
    // are the strip's 60, at the bend's own K and not the sheet's 0.45.
    for (r, k) in [(0.6, 0.33), (2.0, 0.4), (8.0, 0.5), (2.0, 0.0), (2.0, 1.0)] {
        let s = sheet(&format!(
            "(def S (sheet (polygon (vec (vec 0 0) (vec 60 0) (vec 60 40) (vec 0 40))) (vec) 2 0.45
  (vec (sheet-k (sheet-bend (vec 30 40) (vec 30 0) 90 {r}) {k}))))
(def f (sheet-folded S))"
        ));
        let mid = 30.0 - 0.5 * ba(90.0, r, k) + r + 1.0;
        let leg1 = s.face([mid, 20.0, 15.0], [mid + 5.0, 20.0, 15.0]) + mid;
        let leg2 = s.face([mid, 20.0, 15.0], [mid, 20.0, 80.0]) + 15.0;
        near(leg1 + leg2 - (2.0 * r_th(r) - ba(90.0, r, k)), 60.0, &format!("r {r}, k {k}: the flat"));
    }
    // A Z whose first bend takes K 0.33 and second the sheet's 0.4: the web is flat from the first zone's end,
    // 25 + 2.08916, to the second's start, 50 - 2.19911; the top flange runs 27.80089 from x 28.91084.
    let (h1, h2) = (0.5 * ba(90.0, 2.0, 0.33), 0.5 * ba(90.0, 2.0, 0.4));
    let web = 50.0 - h2 - (25.0 + h1);
    let s = sheet(
        "(def S (sheet (polygon (vec (vec 0 0) (vec 80 0) (vec 80 30) (vec 0 30))) (vec) 2 0.4
  (vec (sheet-k (sheet-bend (vec 25 30) (vec 25 0) 90 2) 0.33) (sheet-bend (vec 50 30) (vec 50 0) -90 2))))
(def f (sheet-folded S))",
    );
    near(s.face([45.0, 15.0, 27.0], [45.0, 15.0, 35.0]), 8.0 + web - 27.0, "the top flange's top");
    near(s.face([45.0, 15.0, 27.6], [70.0, 15.0, 27.6]), 25.0 - h1 + 6.0 + 80.0 - 50.0 - h2 - 45.0, "its end");
}

// A 30 wide strip hemmed along x = 50 (folding x > 50 over its top), the return `ret` long past the zone.
fn hem(angle: f64, r: f64, ret: f64) -> (String, f64) {
    let h = 0.5 * ba(angle, r, 0.4);
    let l = 50.0 + h + ret;
    (
        format!(
            "(def S (sheet (polygon (vec (vec 0 0) (vec {l} 0) (vec {l} 30) (vec 0 30))) (vec) 2 0.4
  (vec (sheet-hem (vec 50 30) (vec 50 0) {angle} {r}))))
(def f (sheet-folded S))
(require collisions (empty (sheet-collisions S)))"
        ),
        h,
    )
}

#[test]
fn a_closed_hem_lies_its_return_on_the_sheet() {
    // r 0: BA = pi (0.8) = 2.51327; the axis is on the top face at the zone's start, x 48.74336; the 12 of
    // return lies on the top face, z 2..4, back to 36.74336; the fold's outside is th round the axis
    let (src, h) = hem(180.0, 0.0, 12.0);
    let mut s = sheet(&format!("{src}\n(require flanges (empty (sheet-short-flanges S 4)))"));
    let axis = 50.0 - h;
    near(s.face([40.0, 15.0, 3.0], [40.0, 15.0, 6.0]), 1.0, "the return's top, from z 3");
    near(s.face([40.0, 15.0, 3.0], [30.0, 15.0, 3.0]), 40.0 - (axis - 12.0), "the return's end");
    near(s.face([axis + 0.5, 15.0, 2.0], [axis + 4.0, 15.0, 2.0]), TH - 0.5, "the fold's outside, from 0.5 past the axis");
    near(s.face([30.0, 15.0, 1.0], [30.0, 15.0, 5.0]), 1.0, "the base top away from the return");
    for z in [1.0, 1.999, 2.0, 2.001, 3.0] {
        let f = s.at("f", [40.0, 15.0, z]);
        assert!(f < 0.0, "the layers are welded solid at z {z}: {f}");
    }
    let (loops, open) = slice_checked(&Arc::new(s.tape("f")), &s.0.ctx, 2, 2.0, [-5.0, -5.0, 0.0], [60.0, 35.0, 5.0], 0.1);
    assert!(open.is_empty(), "open slice cells at contact plane: {open:?}");
    assert_eq!(loops.len(), 1, "one closed section at contact plane: {loops:?}");
    assert!(loops[0].closed, "contact-plane contour must be closed");
    // Return footprint (12 mm) + bend outside radius (2 mm) along the 30 mm width = 420 mm^2
    // (within one 0.1 mm grid step along the 30 mm return end where the base top plane is f = 0).
    assert!((loops[0].area - 420.0).abs() < 3.0, "contact-plane area {} against 420", loops[0].area);
    assert!(s.at("f", [axis, 15.0, 2.0]).is_finite(), "on the axis");
    holds(&mut s);
}

#[test]
fn an_open_hem_keeps_its_gap() {
    // r 1: inside diameter th; the return's inside face 2r above the base's top
    let (src, _) = hem(180.0, 1.0, 12.0);
    let mut s = sheet(&src);
    near(s.face([40.0, 15.0, 3.0], [40.0, 15.0, 1.0]), 1.0, "the base's top, from the gap");
    near(s.face([40.0, 15.0, 3.0], [40.0, 15.0, 5.0]), 1.0, "the return's underside, from the gap");
    holds(&mut s);
}

#[test]
fn a_teardrop_hem_folds_past_180_and_its_return_is_checked_against_the_sheet() {
    // 200 degrees, r 1: BA = (10 pi / 9)(1.8) = 2 pi, the axis at (50 - pi, z 3). The return leaves the arc
    // along d = (cos 200, sin 200), its inside face r from the axis along m = (sin 200, -cos 200); its inside
    // face would meet the base's top r cot(10) = 5.67 along it, so 4 of return clears the sheet and 8 does not.
    let (src, h) = hem(200.0, 1.0, 4.0);
    let mut s = sheet(&src);
    let (sn, cs) = 200f64.to_radians().sin_cos();
    let (d, m) = ([cs, 0.0, sn], [sn, 0.0, -cs]);
    let axis = [50.0 - h, 15.0, 3.0];
    let at = |t: f64, u: f64| [0, 1, 2].map(|i| axis[i] + 2.0 * m[i] + t * d[i] + u * m[i]);
    near(s.face(at(2.0, 0.0), at(2.0, 1.5)), 1.0, "the return's outside face, from its middle");
    near(s.face(at(2.0, 0.0), at(2.0, -1.5)), 1.0, "its inside face");
    near(s.face(at(2.0, 0.0), at(6.0, 0.0)), 2.0, "its end");
    // round the arc at radius 2: material to 200 degrees, air past it, between the return and the base
    let round = |deg: f64| {
        let (sn, cs) = deg.to_radians().sin_cos();
        [axis[0] + 2.0 * sn, 15.0, axis[2] - 2.0 * cs]
    };
    assert!(s.inside(round(100.0)) && s.inside(round(190.0)) && !s.inside(round(280.0)));
    holds(&mut s);
    fails(&hem(200.0, 1.0, 8.0).0, "collisions");
    // A 340 degree curl at r 1 hits the base within the curved zone itself, before any straight return.
    fails(&hem(340.0, 1.0, 2.0).0, "collisions");
}

#[test]
fn an_obround_relief_as_deep_as_the_rule_clears_it() {
    // A 20 wide tab bent from the middle of a 60 edge, relieved by slots 2 wide whose round ends reach
    // BA / 2 + th + r = 6.19911 behind the bend line. A rectangle that deep would demand the round end's
    // corners too.
    let relief = |deep: f64| {
        let c = 1.0 - deep;
        format!(
            "(def S (sheet (polygon (vec (vec 0 -30) (vec 60 -30) (vec 60 0) (vec 40 0) (vec 40 20) (vec 20 20) (vec 20 0) (vec 0 0)))
  (vec (polygon (vec (vec 18 {c}) (vec 20 {c}) (vec 20 1) (vec 18 1))) (move (circle-2d 1) 19 {c} 0)
       (polygon (vec (vec 40 {c}) (vec 42 {c}) (vec 42 1) (vec 40 1))) (move (circle-2d 1) 41 {c} 0))
  2 0.4 (vec (sheet-bend (vec 20 0) (vec 40 0) 90 2))))
(require reliefs (empty (sheet-unrelieved S)))"
        )
    };
    let deep = 0.5 * ba(90.0, 2.0, 0.4) + TH + 2.0;
    holds(&mut sheet(&relief(deep)));
    fails(&relief(deep - 0.5), "reliefs");
}

#[test]
fn a_large_radius_bend_still_needs_a_straight_flange() {
    // r 8 = 4 th: the mold line is r + th = 10 past the zone, beyond 4 th; the flange must still run 3 th of
    // straight past the zone at 90 degrees
    let l = |past: f64| {
        let x = 30.0 + 0.5 * ba(90.0, 8.0, 0.4) + past;
        format!(
            "(def S (sheet (polygon (vec (vec 0 0) (vec {x} 0) (vec {x} 40) (vec 0 40))) (vec) 2 0.4 (vec (sheet-bend (vec 30 40) (vec 30 0) 90 8))))
(require flanges (empty (sheet-short-flanges S 4)))"
        )
    };
    fails(&l(1.0), "flanges");
    holds(&mut sheet(&l(6.5)));
}

#[test]
fn sheet_refuses_hems_lances_and_k_factors_it_cannot_build() {
    let one = |k: f64, bend: &str| format!("(def S (sheet (polygon (vec (vec 0 0) (vec 60 0) (vec 60 40) (vec 0 40))) (vec) 2 {k} (vec {bend})))");
    for (k, bend, says) in [
        (0.4, "(sheet-hem (vec 30 40) (vec 30 0) 170 1)", "a hem folds 180 degrees"),
        (0.4, "(sheet-hem (vec 30 40) (vec 30 0) 360 1)", "to under 360"),
        (0.4, "(sheet-hem (vec 30 40) (vec 30 0) 180 -1)", "must be 0 (a closed hem) or above"),
        (0.0, "(sheet-hem (vec 30 40) (vec 30 0) 180 0)", "has no bend allowance"),
        (0.4, "(sheet-k (sheet-hem (vec 30 40) (vec 30 0) 180 0) 0)", "has no bend allowance"),
        (0.4, "(sheet-lance (vec 30 40) (vec 30 0) 90 2 0)", "length l must be above 0"),
        (0.4, "(sheet-lance (vec 30 40) (vec 30 0) 90 2 -5)", "length l must be above 0"),
        (0.4, "(sheet-lance (vec 30 40) (vec 30 0) 90 2 2)", "its tab must reach past its zone"),
        (0.4, "(sheet-k (sheet-bend (vec 30 40) (vec 30 0) 90 2) 1.5)", "sheet-k: a bend's K-factor"),
    ] {
        let got = refusal(&one(k, bend));
        assert!(got.contains(says), "{bend}: {got}");
    }
}

/// Parallel channel walls. Bend numbers follow the declaration (right
/// before left), so the sorted section cannot double as the operation list.
fn brake_channel(left: f64, web: f64, right: f64, lip: f64) -> ink::lang::brake::Report {
    use ink::lang::brake::{Rules, plan};
    let half = web / 2.;
    let l = half + left;
    let r = half + right;
    let returns = if lip > 0. {
        format!(
            "(sheet-bend (vec {r} 20) (vec {r} -20) 90 0.9906)
                 (sheet-bend (vec -{l} -20) (vec -{l} 20) 90 0.9906)"
        )
    } else {
        String::new()
    };
    let part = sheet(&format!(
        "(def S (sheet (polygon (vec (vec -{x} -20) (vec {y} -20) (vec {y} 20) (vec -{x} 20)))
        (vec) 1.6002 0.4 (vec (sheet-bend (vec {half} 20) (vec {half} -20) 90 0.9906)
        (sheet-bend (vec -{half} -20) (vec -{half} 20) 90 0.9906) {returns})))
        (body flat (shape (sheet-flat S)) (mark bend (sheet-bend-lines S)))",
        x = l + lip,
        y = r + lip
    ));
    let view = &part.0;
    plan(&view.doc.g, &view.ctx, view.doc.body("flat").unwrap(), &Rules::oshcut_5052_063()).unwrap()
}

#[test]
fn press_brake_chooses_an_order_before_changing_punch() {
    use ink::lang::brake::Tool;
    // Folding the tall wall first puts it across the straight punch
    // centerline at the end of the second stroke. Form the short wall first.
    let p = brake_channel(80., 50., 20., 0.);
    assert!(p.clear(), "{p:?}");
    assert_eq!(p.steps.iter().map(|s| (s.bend, s.tool)).collect::<Vec<_>>(), [(1, Tool::StraightLeft), (2, Tool::StraightRight)]);
    // Two deep walls: neither order can clear a straight punch.
    let p = brake_channel(65., 50., 65., 0.);
    assert!(p.clear(), "{p:?}");
    assert!(matches!(p.steps[1].tool, Tool::GooseneckLeft | Tool::GooseneckRight));
}

#[test]
fn press_brake_reports_the_obstruction_and_never_returns_a_partial_order() {
    for p in [brake_channel(120., 40., 120., 0.), brake_channel(40., 50., 40., 32.)] {
        assert!(p.steps.is_empty(), "{p:?}");
        assert!(p.issues.iter().any(|s| s.contains("No collision-free sequence")), "{p:?}");
        for tool in ["STRAIGHT", "GOOSENECK L", "GOOSENECK R"] {
            assert!(p.issues.iter().any(|s| s.contains(tool) && s.contains("after [") && s.contains("collision, flange")), "{p:?}");
        }
    }
}

// Compound press-brake parts: bends along both X and Y, each folding a flange narrower than the blank. All are
// OSH Cut 0.063 in 5052 (T 1.6002, R 0.9906, K 0.4), so the 8 T V-die needs 6.40 of flat each side of every bend
// line along its whole length, and a relief T wide reaching T + R = 2.59 past the zone, 3.87 behind the line.
// Each outline is one native polygon with no holes; every bend line runs exactly the material at both its
// tangent lines (BA / 2 = 1.28 either side), ending at the outline or a corner notch. A folded 90 degree wall's
// inside face is BA / 2 - R = 0.29 behind its line, outside face T + R - BA / 2 = 1.31 ahead of it, and a point
// d past the line stands T + R + d - BA / 2 above the base's bottom.
const OSH_T: f64 = 1.6002;
const OSH_R: f64 = 0.9906;

fn osh_half() -> f64 {
    0.25 * std::f64::consts::PI * (OSH_R + 0.4 * OSH_T)
}

fn outline(p: &[[f64; 2]]) -> String {
    format!("(polygon (vec {}))", p.iter().map(|[x, y]| format!("(vec {x} {y})")).collect::<Vec<_>>().join(" "))
}

/// Folds what lies left of a -> b up 90 degrees.
fn up(a: [f64; 2], b: [f64; 2]) -> String {
    format!("(sheet-bend (vec {} {}) (vec {} {}) 90 {OSH_R})", a[0], a[1], b[0], b[1])
}

fn brake(outline: &str, bends: &[String]) -> (Sheet, ink::lang::brake::Report) {
    brake_with_holes(outline, "", bends)
}

fn brake_with_holes(outline: &str, holes: &str, bends: &[String]) -> (Sheet, ink::lang::brake::Report) {
    use ink::lang::brake::{Rules, plan};
    let part = sheet(&format!(
        "(def S (sheet {outline} (vec {holes}) {OSH_T} 0.4 (vec {})))
(def f (sheet-folded S))
(body flat (shape (sheet-flat S)) (mark bend (sheet-bend-lines S)))
(require reliefs (empty (sheet-unrelieved S)))
(require collisions (empty (sheet-collisions S)))",
        bends.join(" ")
    ));
    let v = &part.0;
    let report = plan(&v.doc.g, &v.ctx, v.doc.body("flat").unwrap(), &Rules::oshcut_5052_063()).unwrap();
    (part, report)
}

fn claim(s: &mut Sheet, name: &str) -> Status {
    s.claims().into_iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no claim {name}")).1
}

/// Proves the folded part has no material in the box, so what bounds it is at least its width apart.
fn clear_box(s: &Sheet, lo: [f64; 3], hi: [f64; 3]) {
    use ink::interval::I;
    let t = s.tape("f");
    let mut stack = vec![(lo, hi)];
    while let Some((a, z)) = stack.pop() {
        if ink::sign::air(&t, &s.0.ctx, [0, 1, 2].map(|k| I::new(a[k], z[k]))) {
            continue;
        }
        let k = (0..3).max_by(|&i, &j| (z[i] - a[i]).total_cmp(&(z[j] - a[j]))).unwrap();
        assert!(z[k] - a[k] > 0.01, "material in {a:?}..{z:?}, inside {lo:?}..{hi:?}");
        let m = 0.5 * (a[k] + z[k]);
        let (mut z1, mut a2) = (z, a);
        z1[k] = m;
        a2[k] = m;
        stack.extend([(a, z1), (a2, z)]);
    }
}

/// Every bend pressed once, as a complete clear plan.
fn pressed(p: &ink::lang::brake::Report) -> Vec<bool> {
    assert!(p.clear(), "{p:#?}");
    let mut ids: Vec<_> = p.steps.iter().map(|s| s.bend).collect();
    ids.sort_unstable();
    assert_eq!(ids, (1..=p.bends.len()).collect::<Vec<_>>(), "{p:#?}");
    p.steps.iter().map(|s| s.segmented).collect()
}

/// A design or sequence failure: findings, and no order to follow.
fn refused(p: &ink::lang::brake::Report) {
    assert!(!p.clear() && p.steps.is_empty() && !p.issues.is_empty(), "{p:#?}");
}

// A 120 x 80 tray, four walls 25 tall (flat from line to edge). Each corner is notched e square, so every wall is
// 2 e narrower than its base edge and every bend line stops at a notch. The blank is a plus sign.
const TRAY: [f64; 3] = [120.0, 80.0, 25.0];

fn tray_outline(e: f64) -> String {
    let [w, l, f] = TRAY;
    outline(&[[e, -f], [w - e, -f], [w - e, e], [w + f, e], [w + f, l - e], [w - e, l - e], [w - e, l + f], [e, l + f], [e, l - e], [-f, l - e], [-f, e], [e, e]])
}

fn tray_bends(e: f64) -> Vec<String> {
    let [w, l, _] = TRAY;
    // north, east, south, west, each folding the arm outside the base
    vec![up([e, l], [w - e, l]), up([w, l - e], [w, e]), up([w - e, 0.0], [e, 0.0]), up([0.0, e], [0.0, l - e])]
}

#[test]
fn press_brake_measures_the_round_at_the_end_of_the_bend() {
    // The bend at x = -2 has 14 mm to the left edge. At y = ±12
    // only 14 - r remains. The 12.8016 mm V needs 6.4008 mm even
    // before the stroke, and draws in a little more as it closes.
    let bend = [up([-2., -12.], [-2., 12.])];
    for outline in ["(rect-2d 32 24)", "(rounded-rect-2d 32 24 3)", "(polygon (vec (vec -16 -12 0 3) (vec 16 -12 0 3) (vec 16 12 0 3) (vec -16 12 0 3)))"] {
        pressed(&brake(outline, &bend).1);
    }
    let short = brake("(rounded-rect-2d 32 24 10)", &bend).1;
    refused(&short);
    assert!(short.issues.iter().any(|i| i.starts_with("Insufficient flange support") && i.contains("only 4.00 mm") && i.contains("needs 6.40 mm")), "{short:?}");
    // One corner alone can fail. At r = 7.7 the tip leaves 6.30 mm,
    // but even 0.016 mm in from the end it appears to reach 6.80.
    let tip = brake("(polygon (vec (vec -16 -12 0 7.7) (vec 16 -12) (vec 16 12) (vec -16 12)))", &bend).1;
    assert!(tip.issues.iter().any(|i| i.starts_with("Insufficient flange support") && i.contains("only 6.30 mm")), "{tip:?}");
    // 7 mm reaches the open die, but cannot be credited with the
    // full 14 mm of the enclosing rectangle through the stroke.
    let marginal = brake("(rounded-rect-2d 32 24 7)", &bend).1;
    refused(&marginal);
    assert!(marginal.issues.iter().any(|i| i.contains("shoulder")), "{marginal:?}");
    // Two half-circle ends, each tangent to the long edges.
    pressed(&brake("(polygon (vec (vec -28 -12) (vec 28 -12 1) (vec 28 12) (vec -28 12 1)))", &bend).1);
}

#[test]
fn press_brake_measures_the_round_end_of_a_relief() {
    // At the high end of the bend, a 2 mm wide slot must reach 3.87 mm
    // to the right of x = -2. Its round end reaches x = 3 or x = 1.5.
    let bend = [up([-2., -12.], [-2., 10.])];
    let slot = |width| format!("(subtract (rect-2d 32 24) (move (rounded-rect-2d {width} 2 1) -10 11 0))");
    pressed(&brake(&slot(26), &bend).1);
    let cut = "(move (slot-2d 2 26) -10 11 0)";
    pressed(&brake(&format!("(subtract (rect-2d 32 24) {cut})"), &bend).1);
    pressed(&brake_with_holes("(rect-2d 32 24)", cut, &bend).1);
    // Same open slot drawn with an inside corner radius at its root.
    let notch = "(polygon (vec (vec -16 -12) (vec 16 -12) (vec 16 12) (vec 3 12) (vec 3 10 0 1) (vec -16 10)))";
    pressed(&brake(notch, &bend).1);
    pressed(&brake(&format!("(subtract {notch} (move (rect-2d 2 2) 10 0 0))"), &bend).1);
    let roots = "(polygon (vec (vec -16 -12) (vec 16 -12) (vec 16 12) (vec -0.5 12) (vec -0.5 7) (vec 3 7 0 1) (vec 3 4 0 1) (vec -16 4)))";
    pressed(&brake(roots, &[up([-2., -12.], [-2., 4.])]).1);
    let short = brake(&slot(23), &bend).1;
    assert!(short.issues.iter().any(|i| i.contains("without relief")), "{short:?}");
}

#[test]
fn press_brake_keeps_the_full_depth_at_the_middle_of_a_rounded_channel() {
    // The 2 mm rounds leave 36 mm of full-depth wall. A 120 mm wall
    // still traps the punch over a 40 mm web, in either order.
    for outline in ["(rounded-rect-2d 280 40 2)", "(polygon (vec (vec -140 -20 0 2) (vec 140 -20 0 2) (vec 140 20 0 2) (vec -140 20 0 2) (vec -140 -20)))"] {
        let p = brake(outline, &[up([20., 20.], [20., -20.]), up([-20., -20.], [-20., 20.])]).1;
        refused(&p);
        assert!(p.issues.iter().any(|s| s.contains("No collision-free sequence")), "{p:?}");
    }
}

#[test]
fn press_brake_forms_a_tray_with_inside_and_outside_rounds() {
    // A 5 mm notch with an inside radius of 1 leaves at least 4 mm
    // behind the bend, just over the 3.87 mm needed. The 2 mm outside
    // rounds leave 23 mm on each of the four flanges.
    let blank = "(polygon (vec
        (vec 5 -25 0 2) (vec 115 -25 0 2) (vec 115 5 0 1)
        (vec 145 5 0 2) (vec 145 75 0 2) (vec 115 75 0 1)
        (vec 115 105 0 2) (vec 5 105 0 2) (vec 5 75 0 1)
        (vec -25 75 0 2) (vec -25 5 0 2) (vec 5 5 0 1)))";
    pressed(&brake(blank, &tray_bends(5.)).1);
}

#[test]
fn press_brake_forms_a_four_wall_tray_with_relieved_corners() {
    // 5 mm notches: 1.13 deeper than the 3.87 relief; after folding, each wall's end stands 5 - 0.29 = 4.71 clear
    // of the next wall's inside face.
    let e = 5.0;
    let [w, l, _] = TRAY;
    let (mut s, p) = brake(&tray_outline(e), &tray_bends(e));
    holds(&mut s);
    let inside = osh_half() - OSH_R;
    clear_box(&s, [w - e + 0.05, l - inside, -1.0], [w - inside - 0.05, l + 1.32, 30.0]);
    assert!(s.inside([w / 2.0, l - inside + 0.8, 20.0]) && s.inside([w - inside + 0.8, l / 2.0, 20.0]), "the north and east walls stand");
    let seg = pressed(&p);
    // The flat blank has nothing on any bend line's extension, so the first stroke takes a full-length punch.
    // By the third stroke at least one perpendicular wall stands 4.71 past the bend's end, inside a full punch's
    // reach: the last two are pressed with a punch cut to the wall.
    assert!(!seg[0] && seg[2] && seg[3], "{p:#?}");
}

#[test]
fn press_brake_forms_a_bracket_with_a_perpendicular_flange_and_a_return() {
    // A 100 x 60 base. North: a wall 40 to a 90 degree return 14 long that lies back over the base 41 up. East:
    // a 20 tall flange on the perpendicular edge. The corner between them is notched 5 square.
    let (w, l, e) = (100.0, 60.0, 5.0);
    let bends = [up([0.0, l], [w - e, l]), up([w, l - e], [w, 0.0]), up([0.0, l + 40.0], [w - e, l + 40.0])];
    let (mut s, p) = brake(&outline(&[[0.0, 0.0], [w + 20.0, 0.0], [w + 20.0, l - e], [w - e, l - e], [w - e, l + 54.0], [0.0, l + 54.0]]), &bends);
    holds(&mut s);
    let (h, inside) = (osh_half(), osh_half() - OSH_R);
    clear_box(&s, [w - e + 0.05, l - inside, -1.0], [w - inside - 0.05, l + 1.32, 50.0]);
    // The return: its underside T + 2 R + 40 - BA above the bottom, 14 - BA / 2 + T + R reaching back from the
    // wall's outside face.
    let under = OSH_T + 2.0 * OSH_R + 40.0 - 2.0 * h;
    near(s.face([50.0, l - 5.0, under - 0.5], [50.0, l - 5.0, under + 0.5]), 0.5, "the return's underside, from 0.5 below");
    let seg = pressed(&p);
    assert!(!seg[0], "{p:#?}");
    // Whichever of the wall and the flange goes second has the other standing 4.71 past its end.
    let second = p.steps.iter().enumerate().filter(|(_, s)| s.bend <= 2).nth(1).unwrap().0;
    assert!(seg[second], "{p:#?}");
}

#[test]
fn press_brake_forms_an_angled_outline() {
    // A 50 wide channel 80 long with 25 tall walls. Each wall's far corners are chamfered 45 degrees from 10 past
    // its line (beyond the 6.40 of die support), and the base's south edge carries a pointed ear between x 10
    // and 40. Nothing stands on either line's extension, so neither stroke needs a cut punch.
    let o = outline(&[[-25.0, 15.0], [-10.0, 0.0], [10.0, 0.0], [25.0, -15.0], [40.0, 0.0], [60.0, 0.0], [75.0, 15.0], [75.0, 65.0], [60.0, 80.0], [-10.0, 80.0], [-25.0, 65.0]]);
    let (mut s, p) = brake(&o, &[up([0.0, 0.0], [0.0, 80.0]), up([50.0, 80.0], [50.0, 0.0])]);
    holds(&mut s);
    assert_eq!(pressed(&p), [false, false], "{p:#?}");
}

#[test]
fn press_brake_refuses_bends_that_end_in_material() {
    // The tray with 2 mm notches: deep enough to clear each bend zone (BA / 2 = 1.28), so the walls still fold
    // 1.71 apart, but no relief reaches the 3.87 behind each line. Every bend tears at both ends.
    let e = 2.0;
    let (mut s, p) = brake(&tray_outline(e), &tray_bends(e));
    assert_eq!(claim(&mut s, "reliefs"), Status::Fails);
    assert_eq!(claim(&mut s, "collisions"), Status::Holds);
    assert!(!p.clear(), "{p:#?}");
    for id in 1..=4 {
        assert!(p.issues.iter().any(|m| m.starts_with(&format!("Bend {id} ends in material")) && m.contains("without relief")), "bend {id}: {p:#?}");
    }
}

#[test]
fn press_brake_refuses_perpendicular_walls_that_overlap() {
    // The relieved tray, but past a 7 mm neck each wall widens to 0.1 short of the perpendicular bend lines, as
    // if to close the corner. Folded, each runs 0.19 into the next wall, whose inside face is 0.29 behind its line.
    let [w, l, f] = TRAY;
    let (e, n, c) = (5.0, 7.0, 0.1);
    let o = outline(&[
        [c, -f],
        [w - c, -f],
        [w - c, -n],
        [w - e, -n],
        [w - e, e],
        [w + n, e],
        [w + n, c],
        [w + f, c],
        [w + f, l - c],
        [w + n, l - c],
        [w + n, l - e],
        [w - e, l - e],
        [w - e, l + n],
        [w - c, l + n],
        [w - c, l + f],
        [c, l + f],
        [c, l + n],
        [e, l + n],
        [e, l - e],
        [-n, l - e],
        [-n, l - c],
        [-f, l - c],
        [-f, c],
        [-n, c],
        [-n, e],
        [e, e],
        [e, -n],
        [c, -n],
    ]);
    let (mut s, p) = brake(&o, &tray_bends(e));
    assert_eq!(claim(&mut s, "reliefs"), Status::Holds);
    assert_eq!(claim(&mut s, "collisions"), Status::Fails);
    refused(&p);
    assert!(p.issues.iter().any(|m| m.contains("No collision-free sequence")), "{p:#?}");
}

#[test]
fn press_brake_refuses_a_closed_box_whose_returns_trap_the_punch() {
    // A 70 x 70 box, every wall with a 22 mm return lying back over the base: north and south walls 30 to their
    // return line, east and west 24, so the lips cross at the corners 4.4 apart in height. The north and south
    // returns end 22 in from their walls, leaving 26 between them. Even as a full-width channel that section
    // has no collision-free order (the 24 mm east-west one does), and the box adds only obstacles to it.
    let (w, l, e, lip) = (70.0, 70.0, 5.0, 22.0);
    let (ns, ew) = (30.0, 24.0);
    let o = outline(&[
        [e, -ns - lip],
        [w - e, -ns - lip],
        [w - e, e],
        [w + ew + lip, e],
        [w + ew + lip, l - e],
        [w - e, l - e],
        [w - e, l + ns + lip],
        [e, l + ns + lip],
        [e, l - e],
        [-ew - lip, l - e],
        [-ew - lip, e],
        [e, e],
    ]);
    let bends = [
        up([e, l], [w - e, l]),
        up([e, l + ns], [w - e, l + ns]),
        up([w, l - e], [w, e]),
        up([w + ew, l - e], [w + ew, e]),
        up([w - e, 0.0], [e, 0.0]),
        up([w - e, -ns], [e, -ns]),
        up([0.0, e], [0.0, l - e]),
        up([-ew, e], [-ew, l - e]),
    ];
    let (mut s, p) = brake(&o, &bends);
    holds(&mut s);
    // The lips over the north-east corner: the east one's top 2 T + 2 R + 24 - BA = 26.62 up, the north one's
    // underside T + 2 R + 30 - BA = 31.02. Both are there, with 4.4 of air between them.
    let h = osh_half();
    let (east_top, north_under) = (2.0 * OSH_T + 2.0 * OSH_R + ew - 2.0 * h, OSH_T + 2.0 * OSH_R + ns - 2.0 * h);
    assert!(s.inside([w - 10.0, l / 2.0, east_top - 0.8]) && s.inside([w / 2.0, l - 10.0, north_under + 0.8]), "both returns lie over the base");
    clear_box(&s, [w - 20.0, l - 20.0, east_top + 0.05], [w - 6.0, l - 6.0, north_under - 0.05]);
    refused(&p);
    assert!(p.issues.iter().any(|m| m.contains("No collision-free sequence")), "{p:#?}");
}

#[test]
fn press_brake_is_invariant_under_turning_the_blank() {
    // Both bends and all six edges turn by the 3-4-5 triangle angle.
    let shape = [[0., -25.], [50., -25.], [50., 10.], [85., 10.], [85., 60.], [0., 60.]];
    let run = |rotate: fn([f64; 2]) -> [f64; 2]| {
        let (_, report) = brake(&outline(&shape.map(rotate)), &[up(rotate([50., 0.]), rotate([0., 0.])), up(rotate([60., 60.]), rotate([60., 10.]))]);
        assert_eq!(pressed(&report), [false, true]);
        report.steps.iter().map(|s| (s.bend, s.tool)).collect::<Vec<_>>()
    };
    assert_eq!(run(|p| p), run(|[x, y]| [(4. * x - 3. * y) / 5., (3. * x + 4. * y) / 5.]));
}

#[test]
fn press_brake_clips_a_diagonal_mark_to_stock_with_an_interior_hole() {
    use ink::lang::brake::{Rules, plan};
    // An 80 by 40 rectangle rotated by atan(3/4), its bend overshooting
    // both ends by 5 mm. A hole 20 mm from the bend stays inside a face.
    let part = sheet(
        "(def S (sheet (polygon (vec (vec 0 0) (vec 64 48) (vec 40 80) (vec -24 32)))
        (vec (move (circle-2d 2) 4 28 0)) 2 0.4 (vec (sheet-bend (vec 35 20) (vec 5 60) -90 2))))
        (body flat (shape (sheet-flat S)) (mark bend (sheet-bend-lines S)))",
    );
    let v = &part.0;
    let p = plan(&v.doc.g, &v.ctx, v.doc.body("flat").unwrap(), &Rules::default()).unwrap();
    assert_eq!(pressed(&p), [false]);
    assert_eq!(p.bends[0].direction, "DOWN");
    assert_eq!(p.bends[0].from, [32., 24.]);
    assert_eq!(p.bends[0].to, [8., 56.]);
}

#[test]
fn press_brake_spatial_panel_sweep_clears_long_leg_outside_finite_clamp() {
    // A 360 x 120 tray with 30 tall walls and 5 mm corner notches: the 390 mm span past each short-edge bend
    // swings above y = 220 mm at x > 260 mm, clearing the finite 88 mm clamp and 200 mm ram in 3D panel sweep.
    let (w, l, f, e) = (360.0, 120.0, 30.0, 5.0);
    let o = outline(&[[e, -f], [w - e, -f], [w - e, e], [w + f, e], [w + f, l - e], [w - e, l - e], [w - e, l + f], [e, l + f], [e, l - e], [-f, l - e], [-f, e], [e, e]]);
    let bends = vec![up([e, l], [w - e, l]), up([w, l - e], [w, e]), up([w - e, 0.0], [e, 0.0]), up([0.0, e], [0.0, l - e])];
    let (_, p) = brake(&o, &bends);
    let seg = pressed(&p);
    assert!(!seg[0] && seg[2] && seg[3], "{p:#?}");
}
