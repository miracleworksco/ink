use super::*;
use crate::imports::png_rows;

/// Round 4's FFC: a 0.12 mm film routed to a port its param turns. Its swept field's bounds reach metres past it,
/// so the view, sized by them, meshed it at 6.7 mm, drew nothing, and left it off the picture. Its surface was
/// measured, so it is there: meshed as that plans and finer than the film, it is drawn whole, and only it is made finer.
#[test]
fn a_thin_ribbon_its_bounds_overstate_is_drawn_whole() {
    let s = Scratch::new("render-ribbon");
    let m = s.model(
        "ribbon.ink",
        r##"(import "std")
(param tilt 12deg)
(def axis (at (rot-y tilt) (move 156 0 12)))
(def a (cable-port (vec 0 -7.5 12) (vec 1 0 0) 8 (vec 0 1 0)))
(def b (port-at (at (rot-x -90) (rot-z 90) (move -20 -7.5 0) axis) 8))
(def flex (ribbon-cable a b inf 8 .12 .5 10 "#EBD797" (vec 0 0 1) (length 152mm)))
(body ribbon (shape (cable-shape flex)) (attr color "#EBD797"))
(body tray (shape (move (box 200 60 4) 64 0 -2)) (attr color "#2F4F5F"))
(assembly root (instance cable ribbon) (instance base tray))"##,
    );
    let png = s.path("top.png");
    let d = ink(["render", &m, "--view", "top", "--size", "256", "--out", &png]);
    let legend = |name: &str| d["legend"].as_array().unwrap().iter().find(|l| l["target"] == name).unwrap_or_else(|| panic!("{}", pretty(&d))).clone();
    let (cable, base) = (legend("root/cable"), legend("root/base"));
    assert!(num(&cable["triangles"]) > 1000.0 && num(&cable["res"]) < 0.12, "the film is drawn, finer than it is thick: {cable}");
    assert!(num(&base["res"]) > 0.5, "the tray is not made finer for it: {base}");
    assert!(!d["warnings"].to_string().contains("no triangles"), "{}", pretty(&d));
    // From above, the film lies across the tray along x: its colour fills a strip of the picture, unbroken along it.
    let (w, h, rows) = png_rows(&png);
    let film = |x: usize, y: usize| {
        let p: [i32; 3] = std::array::from_fn(|c| rows[y][1 + 3 * x + c] as i32);
        p[0] > p[2] + 15 && p[1] > p[2] + 15
    };
    let columns: Vec<usize> = (0..w).filter(|&x| (0..h).any(|y| film(x, y))).collect();
    let (first, last) = (columns.first().copied().unwrap_or_default(), columns.last().copied().unwrap_or_default());
    assert!(last - first > w / 3 && columns.len() == last - first + 1, "the film shows unbroken across the tray: columns {first}..{last}, {} of them", columns.len());
}
