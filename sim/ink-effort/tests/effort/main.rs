//! The effort plug's tests, one program: its plug on the examples (plug), its force and moment
//! books (books), what is typed on a turning shaft's bearing (typed_on_a_shaft), and what a load leaves out of a wire (wires).

use std::path::Path;

mod between;
mod books;
mod plug;
mod typed_on_a_shaft;
mod wires;

static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&ink_dynamics::Dynamics]);

/// A deep-groove bearing record, either of which may locate the shaft, written as `name`.
fn deep_groove(dir: &Path, name: &str) {
    let record = r#"{"load-ratings": {"direction": "radial", "thrust": "double-direction", "C-N": 3300, "C0-N": 1370, "life-exponent": 3}}"#;
    std::fs::write(dir.join(name), record).unwrap();
}
