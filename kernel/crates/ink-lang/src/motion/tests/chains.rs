use super::*;

const SPAN: (f64, f64) = (0.0, 1.0);

/// A lid 70 mm up over a chain's upper run, whose links roll by under it.
/// The rig stands turned about the vertical in the machine, and the chain's clamps in the rig.
fn under_a_lid([rig, clamps]: [u32; 2]) -> ModelView {
    view(
        &format!(
            "(import \"std\") (t-span 0 1s) (def travel (- (* 160 (/ t 1s)) 80))
             (body link (shape (box-bounds 0 20 -12 12 -6 6)) (attr bend-radius 28) (attr cable-chain (data))
               (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
             (body post (shape (box-bounds -8 0 -15 15 -12 12)) (frame chain (at (rot-x 90))))
             (body lid (shape (box-bounds -300 300 -300 300 70 74)))
             (assembly rig (instance low post (at (rot-z {clamps}))) (instance high post (at (rot-x 180) (move travel 0 60) (rot-z {clamps}))) (instance lid lid)
               (drive chain (cable-chain link 14) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180)))))
             (assembly root (instance rig rig (at (rot-z {rig}))))
             (def lid-in (shape-of root/rig/lid)) (def links (shape-of root/rig/chain))
             (def cut (max (shape-of root/rig/chain/link-7) (neg (box-bounds -14 14 -14 14 -14 14))))"
        ),
        SPAN,
    )
}

/// What a chain's links stay within is little more than they fill, and never less, however the chain stands turned: a gap
/// 0.2 mm under the one they leave is shown, and one 0.01 mm over it is not.
#[test]
fn what_a_chain_stays_within_is_close_and_holds_it() {
    for turns in [[0, 0], [30, 0], [0, 30]] {
        let mut v = under_a_lid(turns);
        let mut high = f64::NEG_INFINITY;
        for item in v.doc.items("root/rig/chain").unwrap() {
            let at = item.instance.unwrap().1;
            let up = [at.r[2][0], at.r[2][1], at.r[2][2], at.t[2]].map(|n| Tape::new(&v.doc.g, n));
            for k in 0..=400 {
                let ctx = Ctx { t: k as f64 / 400.0, ..v.ctx.clone() };
                let [x, y, z, t] = up.each_ref().map(|n| ink_core::eval::eval_point(n, &ctx, [0.0; 3]));
                high = high.max(t + 20.0 * x.max(0.0) + 12.0 * y.abs() + 6.0 * z.abs());
            }
        }
        let (lid, links, gap) = (field(&v, "lid-in"), field(&v, "links"), 70.0 - high);
        assert!(gap > 1.0, "{gap}");
        v.set_motion(Some(SPAN)).unwrap();
        let mut clear = |gap: f64| super::super::chains::clear(&mut v, &Claim::Clearance(lid, links, gap), SPAN, ClaimOptions::default()).unwrap();
        let c = clear(gap - 0.2).unwrap_or_else(|| panic!("the links are clear of it by more, turned {turns:?}"));
        assert!(c.holds_guaranteed() && c.motion.as_ref().is_some_and(|m| m.ranged), "{c:?}");
        assert!(clear(gap + 0.01).is_none(), "{gap}, turned {turns:?}");
        // So it is asked of one with a place cut out of it, as a wire's clearance is.
        let cut = Claim::Clearance(lid, field(&v, "cut"), 1.0);
        let c = claims::check(&mut v, cut, None, ClaimOptions::default()).unwrap();
        assert!(c.holds_guaranteed() && c.motion.as_ref().is_some_and(|m| m.ranged), "{turns:?}: {c:?}");
    }
}

/// Whether a wire is shown clear of the links it lies in and the wire beside it, for links of two kinds in turn.
fn lies_clear(links: [&str; 2], wiring: &str) -> bool {
    let link = |name: &str, more: &str| {
        format!(
            "(body {name} (shape (min (box-bounds 0 20 11 12 -6 6) (box-bounds 0 20 -12 -11 -6 6) {more})) (attr bend-radius 18) (attr cable-chain (data width 22 inside 9.5 outside 6 cable 8))
               (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))"
        )
    };
    let mut v = view(
        &format!(
            "(import \"std\") (t-span 0 1s) (def travel (- (* 240 (/ t 1s)) 120)) {} {}
             (body post (shape (box-bounds -98 -90 -15 15 -12 12)) (frame chain (at (rot-x 90))) (port p (axes (origin -90 0 0) (x 0 1 0) (z 1 0 0)) (pins a b c) (pitch 6) (lead 3)))
             (assembly root (instance low post) (instance high post (at (rot-x 180) (move travel 0 40)))
               (drive chain (cable-chain link other 18) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180)))) (wiring loom {wiring}))",
            link("link", links[0]),
            link("other", links[1])
        ),
        SPAN,
    );
    v.set_motion(Some(SPAN)).unwrap();
    let claim = v.doc.asserts.iter().find(|a| a.name == "wiring:root/loom/one-2/in-chain").expect("each asks it").claim.clone();
    let c = super::super::chains::clear(&mut v, &claim, SPAN, ClaimOptions::default()).unwrap();
    c.is_some_and(|c| c.holds_guaranteed() && c.motion.is_some_and(|m| m.ranged))
}

/// A wire is clear of the links it lies in over the whole travel or it is not said to be. An 8 mm wire 3 mm inside the bend of
/// 20 mm comes 9.01 mm in at a hinge, sqrt(20^2 - 10^2) - sqrt(13^2 - 10^2), only as the link is in the bend: a bar there at
/// 9.05 mm it clears and one at 8.85 it does not.
#[test]
fn a_wire_is_clear_of_its_links_at_every_moment_or_not_at_all() {
    let one = |r: f64, y: f64| format!("(wire one low/p/b high/p/b (wire-make {r} 12 10 100 200) chain) (within chain (seat one 0 {y}))");
    let bar = |high: f64| format!("(box-bounds 19.5 20 -12 12 {high} 9.5)");
    assert!(lies_clear([&bar(9.05), &bar(9.05)], &one(4.0, 3.0)));
    assert!(!lies_clear([&bar(8.85), &bar(8.85)], &one(4.0, 3.0)));
    // What a link reaches past its hinge with is of it too, and it may be one kind of two: a 2 mm wire comes 4.01 mm in there,
    // sqrt(18^2 - 10^2) - sqrt(17^2 - 13^2).
    let end = "(box-bounds 0 1 11 12 -6 6)";
    assert!(!lies_clear([end, "(box-bounds 21 23 -1 1 3 5)"], &one(1.0, 0.0)));
    // The clearance said is kept in the chain too, from its walls, 11 mm off its middle, and from the wire beside it.
    let within = |mm: f64, at: f64, two: &str, seat: &str| {
        let one = "(wire one low/p/b high/p/b (wire-make 1 12 10 100 200) chain)";
        format!("(clearance 0.5) {one} {two} (within chain (clearance {mm}) (seat one {at} 0) {seat})")
    };
    assert!(lies_clear([end, end], &within(0.9, 9.0, "", "")) && !lies_clear([end, end], &within(1.1, 9.0, "", "")));
    let beside = |apart: f64| within(1.0, 0.0, "(wire two low/p/a high/p/a (wire-make 1 12 10 100 200) chain)", &format!("(seat two {apart} 0)"));
    assert!(lies_clear([end, end], &beside(3.1)) && !lies_clear([end, end], &beside(2.9)));
}

/// Link 5 comes out of the bend and lies on the tray. Its round ends reach past both hinges:
/// a corner of the link's box enters the tray as it tips, but the link itself does not.
#[test]
fn a_link_rolls_onto_its_tray() {
    let rig = |turn: i32, floor: &str, tray_at: &str| {
        let src = format!(
            r#"(import "std") (t-span 0 1s)
            (body link (shape (warp (extrude-z (min (circle-2d 6) (move (circle-2d 6) 20 0 0)
                (move (rect-2d 20 12) 10 0 0)) -4 4) x z y)) (attr bend-radius 28) (attr cable-chain (data))
                (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))
            (body post (shape (box 4 4 4)) (frame chain (at (rot-x 90))))
            (body tray (shape {floor}))
            (def allowed (box-bounds -200 200 -5 5 -6.05 -5.9))
            (def short (box-bounds -200 200 -5 5 -5.99 -5.9))
            (assembly rig (instance low post) (instance high post (at (rot-x 180) (move (- (* 160 (/ t 1s)) 80) 0 60))) (instance tray tray {tray_at})
                (drive chain (cable-chain link 14) (clamp low chain) (clamp high (at (rot-x 90) (rot-x 180)))))
            (assembly root (instance rig rig (at (rot-y {turn}))))"#
        );
        let mut v = view(&src, SPAN);
        v.set_motion(Some(SPAN)).unwrap();
        let [link, tray] = ["root/rig/chain/link-5", "root/rig/tray"].map(|name| {
            let item = v.doc.items(name).unwrap().remove(0);
            v.doc.placed_field(&item)
        });
        (v, Claim::Disjoint(link, tray))
    };
    let check = |turn, floor: &str| {
        let (mut v, claim) = rig(turn, floor, "");
        super::super::chains::supported(&mut v, &claim, SPAN, 0.001)
    };
    let flat = "(box-bounds -200 200 -10 10 -10 -6)";
    for turn in [0, 30, 90, 180] {
        assert!(check(turn, flat).is_some_and(|c| c.holds_guaranteed()), "turn {turn}");
    }
    assert!(matches!(check(0, "(box-bounds -200 200 -10 10 -10 -6.2)").unwrap().held, Some(claims::Held::Outright)));
    let (mut v, clash) = rig(0, "(box-bounds -200 200 -10 10 -10 -5.99)", "");
    // A zone whose field is zero throughout contains no material and cannot allow the clash.
    let Claim::Disjoint(link, tray) = clash else { unreachable!() };
    let empty = Claim::Subset(v.doc.g.max(link, tray), v.doc.g.constant(0.));
    assert!(super::super::chains::supported(&mut v, &empty, SPAN, 0.001).is_none());
    let opts = ClaimOptions { accuracy: Some(0.001), ..ClaimOptions::default() };
    assert_eq!(claims::check(&mut v, clash, None, opts).unwrap().status, Status::Fails);
    assert!(check(0, &format!("(min {flat} (box-bounds 107 110 -2 2 -7 -5))")).is_none());

    // A rounded rotation on the tray. The zone ends flush with its top and
    // covers the contact by 0.05 mm. Stop it 0.01 mm short and the link cuts in.
    let (mut v, pair) = rig(0, "(box-bounds -200 200 -10 10 -10 -5.9)", "(at (rot 1e-8 1e-8 1 0.05))");
    let Claim::Disjoint(link, tray) = pair else { unreachable!() };
    let at = v.doc.placement_of(tray).unwrap().at;
    assert!(!at.preserves_distances(&v.doc.g, &v.ctx));
    let both = v.doc.g.max(link, tray);
    let mut contact = |name| {
        let local = field(&v, name);
        let zone = v.doc.warped(local, &at);
        super::super::chains::supported(&mut v, &Claim::Subset(both, zone), SPAN, 0.001)
    };
    assert!(matches!(contact("allowed").unwrap().held, Some(claims::Held::ToAccuracy { .. })));
    assert!(contact("short").is_none());
}
