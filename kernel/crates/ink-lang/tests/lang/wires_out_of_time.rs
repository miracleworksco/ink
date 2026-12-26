use ink_core::eval::{Ctx, eval_point};
use ink_core::tape::Tape;
use ink_lang::{Doc, InkError, Registry};
use std::path::Path;

static CORE: Registry = Registry::new(&[]);

/// Two wires with ties round them, each beside a part.
fn tied() -> String {
    let wire = |y: i32, n: &str| {
        format!(
            "(loose-wire (terminal \"\" (axes (origin 0 {y} 10) (x 0 1 0) (z 1 0 0)) 4) (terminal \"\" (axes (origin 120 {y} 10) (x 0 1 0) (z -1 0 0)) 4) (fep-wire 24) (called \"{n}\") (spare 2))"
        )
    };
    let (mut parts, mut ties) = (String::new(), String::new());
    for at in [20, 40, 60, 80, 100] {
        parts += &format!(" (box-bounds {} {} 3.9 4.6 12.2 12.8)", at - 2, at + 2);
        ties += &format!(" (tied (vec \"a\" \"b\") {at})");
    }
    format!(
        "(import \"std\")\n(def part (min{parts}))\n(def loom (settle-wires (vec {} {}) part{ties}))\n(body part (shape part))\n(assembly root (instance part part) (harness wiring loom))\n",
        wire(-1, "a"),
        wire(1, "b")
    )
}

/// A unit with a wire that stands twice, once with a post by it that its wire is clear of.
fn twice() -> String {
    String::from(
        "(import \"std\")\n(body pin (shape (box-bounds -2 2 -2 2 -10 -8)) (port p (at) (pins pin) (lead 4)))\n(body post (shape (rotate-z (box-bounds -2 2 -2 2 -20 20) 30)))\n\
         (assembly unit (instance a pin (at (rot-y 90))) (instance b pin (at (rot-y -90) (move 80 0 0))) (wiring loom (wire one a/p b/p (fep-wire 24))))\n\
         (assembly root (instance here unit) (instance there unit (at (move 0 200 0))) (instance post post (at (move 40 8 0))))\n",
    )
}

fn load(src: &str) -> Result<Doc, InkError> {
    Doc::load_str_in(&CORE, src, "timed", Path::new("."), &[])
}

/// What was laid, by points all round it: a tie turned another way is another list.
fn laid(mut d: Doc) -> String {
    let mut out = String::new();
    for i in d.items("root").unwrap() {
        let node = d.placed_field(&i);
        let (tape, ctx) = (Tape::new(&d.g, node), Ctx::new(0.0, vec![]));
        let near = |x: i32| (-6..=6).step_by(2).flat_map(move |y| (-4..=16).step_by(2).map(move |z| [f64::from(x), f64::from(y), f64::from(z)]));
        let sum: f64 = (0..=120).step_by(2).flat_map(near).map(|p| eval_point(&tape, &ctx, p)).sum();
        out += &format!("{} {sum:?}; ", i.label);
    }
    out
}

/// Wherever the time runs out as wires are laid, the load says so: no wire is refused for it, and no tie turned another way.
/// Nor is anything of that kept: with time enough the next load of the same process lays them as one by itself does.
#[test]
fn a_load_whose_time_ran_out_neither_refuses_wires_nor_keeps_how_they_lay() {
    const NAME: &str = "wires_out_of_time::a_load_whose_time_ran_out_neither_refuses_wires_nor_keeps_how_they_lay";
    let models = [tied(), twice()];
    if std::env::var_os("INK_TEST_LAID").is_some() {
        return models.iter().for_each(|src| println!("{}", laid(load(src).unwrap())));
    }
    if crate::ran_alone(NAME) {
        return;
    }
    // SAFETY: alone in its process (`ran_alone`); no ink work has started.
    unsafe { std::env::set_var("INK_NO_CACHE", "1") };
    ink_kernel::stop::at(4e9);
    let by_itself = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", NAME, "--nocapture"]).env("INK_TEST_LAID", "1").output().unwrap();
    let by_itself = String::from_utf8_lossy(&by_itself.stdout).into_owned();
    for src in &models {
        // Wires that came to rest are kept: a load with no time at all goes on to what is asked once they lie.
        let mut seconds = 0.002;
        while [seconds, 0.0].into_iter().all(|s| {
            let no = ink_kernel::stop::within_seconds(1.0, s, || load(src)).0.err();
            no.inspect(|no| assert!(no.message.contains("while loading, settling these wires"), "after {s} s: {}", no.message)).is_some()
        }) {
            seconds *= 1.25;
        }
        let laid = laid(load(src).unwrap());
        assert!(by_itself.contains(&laid), "{laid}\nby itself:\n{by_itself}");
    }
}
