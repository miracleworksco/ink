use super::format_mass;

#[test]
fn a_mass_is_three_digits_in_g_or_kg() {
    let said: Vec<String> = [0.0, 0.004, 0.0412, 0.415, 2.084, 12.26, 99.96, 204.87, 999.4, 999.7, 1420.0, 12_440.0, 124_400.0].iter().map(|&g| format_mass(g).unwrap()).collect();
    assert_eq!(said, ["0 g", "< 0.01 g", "0.0412 g", "0.415 g", "2.08 g", "12.3 g", "100 g", "205 g", "999 g", "1.00 kg", "1.42 kg", "12.4 kg", "124 kg"]);
    assert_eq!([f64::NAN, -1.0, f64::INFINITY].map(format_mass), [None, None, None], "no mass to say");
}
