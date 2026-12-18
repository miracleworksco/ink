use super::*;

fn found(a: &Assembly, name: &str) -> Option<(String, usize)> {
    a.find(name).map(|f| (f.path, f.ids.len()))
}

#[test]
fn a_checks_name_is_found_by_path_its_end_a_word_or_its_line() {
    let a = test_robot();
    assert_eq!(found(&a, "root/arm/beam"), Some(("root/arm/beam".into(), 1)), "the instance path");
    assert_eq!(found(&a, "arm/beam"), Some(("root/arm/beam".into(), 1)), "the path's end");
    assert_eq!(found(&a, "beam"), Some(("root/arm/beam".into(), 1)), "a word of it");
    assert_eq!(found(&a, "intake"), Some(("root/intake".into(), 2)), "an assembly: its parts");
    assert_eq!(found(&a, "root/intake/"), Some(("root/intake".into(), 2)));
    let wheel = a.part("root/drivetrain/wheel-1").unwrap().sku.clone();
    assert_eq!(found(&a, &wheel), Some(("root/drivetrain".into(), 4)), "a line of the parts list: framed by the path its parts share");
    assert_eq!(found(&a, "rm/beam"), None, "not part of a word");
    assert_eq!(found(&a, "nothing"), None);
    assert_eq!(found(&a, ""), None);
}

#[test]
fn paths_share_whole_words_only() {
    assert_eq!(common_path(["root/arm/beam", "root/arm/claw"]).as_deref(), Some("root/arm"));
    assert_eq!(common_path(["root/arm-1/x", "root/arm-2/x"]).as_deref(), Some("root"));
    assert_eq!(common_path(["a/b", "c/d"]).as_deref(), Some("a/b"), "none shared: the first alone");
    assert_eq!(common_path(["a/b"]).as_deref(), Some("a/b"));
    assert_eq!(common_path(Vec::<&str>::new()), None);
}
