use super::mirror::own_mirror_image;
use ink::lang::Doc;
use std::collections::HashMap;

/// Whether each body of `src` is proven its own mirror image, by name.
pub(super) fn proven(src: &'static str) -> HashMap<String, bool> {
    std::thread::Builder::new()
        .stack_size(super::LOAD_STACK_BYTES)
        .spawn(move || {
            let catalog = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(4).unwrap().join("catalog");
            let src = format!("(import \"std\")\n{src}");
            let doc = Doc::load_str_in(ink_catalog::registry(), &src, "hands.ink", &catalog, &[]).unwrap();
            let ctx = doc.ctx(&[], 0.0).unwrap();
            let mut seen = HashMap::new();
            doc.bodies.iter().map(|b| (b.name.clone(), own_mirror_image(&doc.g, b.shape, &ctx, &mut seen))).collect()
        })
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn parts_with_a_mirror_plane_are_proven_and_handed_parts_never_are() {
    let hands = proven(
        r#"
(body plate (shape (subtract (box-bounds 0 100 0 60 0 5)
  (min (rod-z 3 -1 6 10 10) (rod-z 3 -1 6 90 10) (rod-z 3 -1 6 10 50) (rod-z 3 -1 6 90 50)))))
(body centred-pocket (shape (subtract (box-bounds 0 100 0 60 0 5) (box-bounds 45 55 10 20 3 6))))
(body pocketed (shape (subtract (box-bounds 0 100 0 60 0 5) (box-bounds 15 25 10 20 3 6))))
(body dimpled (shape (subtract (box-bounds 0 100 0 60 0 5) (rod-z 0.01 4.99 6 20 15))))
(body spacer (shape (subtract (cylinder-z 5 10) (cylinder-z 2.6 11))))
(body washer (shape (extrude-z (ring-2d 3.2 6) 0 1.6)))
(body block (shape (move (rotate-z (box 40 20 4) 30) 7 -3 2)))
(body l-pair (shape (subtract (min (box-bounds 0 50 0 30 0 4) (box-bounds 0 4 0 30 0 50)) (min (rod-z 2.5 -1 5 25 10) (rod-z 2.5 -1 5 25 20)))))
(body l-bracket (shape (subtract (min (box-bounds 0 50 0 30 0 4) (box-bounds 0 4 0 30 0 50)) (rod-z 2.5 -1 5 25 10))))
(body twisted (shape (twist-z (box 10 4 20) 9)))
(body filleted-rib (shape (fillet-union (box-bounds -30 30 -10 10 0 5) (box-bounds -3 3 -10 10 0 25) 2 90)))
(body filleted-offset (shape (fillet-union (box-bounds -30 30 -10 10 0 5) (box-bounds 10 16 -10 4 0 25) 2 90)))
"#,
    );
    let expect = [
        // A plate is its own mirror image across its mid-plane, whatever its outline and holes.
        ("plate", true),
        ("spacer", true),
        ("washer", true),
        ("block", true),
        // A pocket from one face, centred along x: the plane x = 50.
        ("centred-pocket", true),
        // An L-bracket's holes mirrored across its mid-width.
        ("l-pair", true),
        // A pocket from one face, off centre both ways: no plane takes it to itself.
        ("pocketed", false),
        // The same with a 0.02 mm dimple: no sample finds it, the proof does.
        ("dimpled", false),
        ("l-bracket", false),
        // A helix is handed.
        ("twisted", false),
        // A fillet reads as the pair of fields it blends, reflected in its own frame.
        ("filleted-rib", true),
        ("filleted-offset", false),
    ];
    for (name, own) in expect {
        assert_eq!(hands.get(name), Some(&own), "{name}");
    }
}

#[test]
fn oblique_planes_must_match_the_entire_field() {
    let hands = proven(
        r#"
(body angle (shape (move (subtract (min (box-bounds 0 50 0 30 0 4) (box-bounds 0 4 0 30 0 50))
  (min (rod-z 2 -1 5 25 10) (rod-x 2 -1 5 10 25))) 7 3 -8)))
(body tilted (shape (move (rotate-x (subtract (box-bounds 0 100 0 60 0 5) (rod-z 3 -1 6 20 15)) 27) 3 11 5)))
(body blind (shape (move (rotate-x (subtract (box-bounds 0 100 0 60 0 5) (rod-z 3 1 6 20 15)) 27) 3 11 5)))
"#,
    );
    assert!(hands["angle"]);
    assert!(hands["tilted"]);
    assert!(!hands["blind"]);
}
