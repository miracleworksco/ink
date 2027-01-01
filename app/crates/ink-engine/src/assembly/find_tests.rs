use super::*;

/// What `name` finds: the parts, joined.
fn found(a: &Assembly, name: &str) -> Option<String> {
    a.find(name).map(|ids| ids.join(" "))
}

#[test]
fn a_checks_name_is_found_by_path_its_end_a_word_or_its_line() {
    let a = test_robot();
    assert_eq!(found(&a, "root/arm/beam"), Some("root/arm/beam".into()), "the instance path");
    assert_eq!(found(&a, "arm/beam"), Some("root/arm/beam".into()), "the path's end");
    assert_eq!(found(&a, "beam"), Some("root/arm/beam".into()), "a word of it");
    assert_eq!(found(&a, "intake"), Some("root/intake/roller-1 root/intake/roller-2".into()), "an assembly: its parts");
    assert_eq!(found(&a, "root/intake/"), Some("root/intake/roller-1 root/intake/roller-2".into()));
    let wheels = [1, 2, 3, 4].map(|n| format!("root/drivetrain/wheel-{n}"));
    let wheel = a.part("root/drivetrain/wheel-1").unwrap().sku.clone();
    assert_eq!(a.find(&wheel), Some(wheels.to_vec()), "a line of the parts list");
    assert_eq!(found(&a, "rm/beam"), None, "not part of a word");
    assert_eq!(found(&a, "nothing"), None);
    assert_eq!(found(&a, ""), None);
}
