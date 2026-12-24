include!("../ink-core/build/code.rs");

fn main() {
    Code { also: &[], ours: &["ink-core"], theirs: &[("libm", "libm::Libm<f64>"), ("rayon", "rayon::iter::Empty<()>"), SERDE] }.write();
}
