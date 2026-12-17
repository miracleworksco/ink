use super::*;

#[test]
fn rounded_corners_are_tangent_arcs() {
    let q = (std::f64::consts::PI / 8.0).tan();
    let w = walls::Walls::new(&[[-6.0, -6.0, 0.0, 2.0], [6.0, -6.0, 0.0, 2.0], [6.0, 6.0, 0.0, 2.0], [-6.0, 6.0, 0.0, 2.0]], &[0.0; 4]).unwrap();
    let (got, _) = w.solve(0.0).unwrap();
    let want = [[-4.0, -6.0, 0.0], [4.0, -6.0, q], [6.0, -4.0, 0.0], [6.0, 4.0, q], [4.0, 6.0, 0.0], [-4.0, 6.0, q], [-6.0, 4.0, 0.0], [-6.0, -4.0, q]];
    for k in 0..8 {
        let g = got[(k + 1) % 8];
        assert!((0..3).all(|i| (g[i] - want[k][i]).abs() < 1e-12), "{got:?}");
    }
    let mut rng = Rng(5);
    for (name, p, _) in profiles() {
        check(&section(&p), &mut rng, name);
    }
}

#[test]
fn drafted_profiles_lean_their_walls_and_keep_their_rounds() {
    let mut rng = Rng(11);
    for (name, p, drafts) in profiles() {
        let (z0, z1) = (-6.0, 8.0);
        let f = field(&drafted_src(&p, &drafts, z0, z1));
        let w = drafted_walls(&p, &drafts);
        for k in 0..40 {
            let z = match k {
                0 => z0,
                1 => z1,
                2 => z1 + 3.0,
                _ => rng.range(z0, z1),
            };
            let (sec, _) = w.solve(z.clamp(z0, z1)).unwrap();
            let tol = 1e-7;
            for _ in 0..60 {
                let (x, y) = (rng.range(-24.0, 24.0), rng.range(-4.0, 26.0));
                let (v, d) = (f([x, y, z]), exact(&sec, x, y));
                if d.abs() > tol + 1e-4 {
                    assert_eq!(v < 0.0, d < 0.0, "{name}: sign at ({x}, {y}, {z}): {v} against {d}");
                }
                assert!(v.abs() <= d.abs() + tol + 1e-4, "{name}: over the distance at ({x}, {y}, {z}): {v} against {d}");
            }
        }
        for _ in 0..4000 {
            let p: [f64; 3] = [rng.range(-80.0, 80.0), rng.range(-80.0, 80.0), rng.range(-40.0, 40.0)];
            let s = rng.range(1e-3, 30.0);
            let q = [p[0] + rng.range(-s, s), p[1] + rng.range(-s, s), p[2] + rng.range(-s, s)];
            let gap = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt();
            assert!((f(p) - f(q)).abs() <= gap * (1.0 + 1e-9) + 1e-12, "{name}: not 1-Lipschitz from {p:?} to {q:?}");
        }
    }
}

#[test]
fn a_drafted_circle_leans_out_either_way_round() {
    for b in [1.0, -1.0] {
        let f = field(&format!("(polygon (vec (vec -4 0 {b}) (vec 4 0 {b})) 10 -5 5)"));
        for z in [-5.0, 0.0, 5.0] {
            let r = 4.0 + z * 10f64.to_radians().tan();
            assert!(f([r - 1e-3, 0.0, z]) < 0.0 && f([r + 1e-3, 0.0, z]) > 0.0, "bulge {b} at z = {z}");
        }
    }
}

#[test]
fn a_file_loaded_again_solves_its_polygons_once_to_the_node() {
    let src = "(param w 10)
(def drafted (polygon (vec (vec -5 -2) (vec 5 -2 0 1) (vec 5 2) (vec -5 2 0.3)) (vec 4 2 4 2) 0 w))
(def again (polygon (vec (vec -5 -2) (vec 5 -2 0 1) (vec 5 2) (vec -5 2 0.3)) (vec 4 2 4 2) 0 w))
(def rounded (polygon (vec (vec 0 0) (vec 3 0 0 0.5) (vec 3 2) (vec 0 2))))
(body plate (shape (max (min drafted again rounded) (- z w))))
(assembly (lift (height 0)) (instance p plate (at) (slide z height)))
(assembly root (instance a (lift 2)) (instance b (lift 3)))
";
    let d = load(src).unwrap_or_else(|e| panic!("{e:?}"));
    let r = d.reloader().expect("loaded from a source");
    let memo = &r.origin.polygons;
    let solved = |m: &Solved| (m.flat.lock().unwrap().len(), m.drafted.lock().unwrap().len());
    let first: Vec<_> = memo.drafted.lock().unwrap().values().cloned().collect();
    assert_eq!(first.len(), 1);
    let before = solved(memo);
    let c = r.with_coordinates("root").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.coords.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["a.height", "b.height"]);
    assert_eq!(solved(memo), before, "loaded again, no polygon is solved again");
    assert!(std::sync::Arc::ptr_eq(&first[0], memo.drafted.lock().unwrap().values().next().unwrap()));
    let fresh = Reload { origin: Origin { polygons: Default::default(), ..r.origin.clone() }, ..r.clone() };
    let f = fresh.with_coordinates("root").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(solved(&fresh.origin.polygons), before);
    assert_eq!(format!("{:?}", c.g.nodes), format!("{:?}", f.g.nodes));
    assert_eq!(c.params.iter().map(|p| &p.name).collect::<Vec<_>>(), f.params.iter().map(|p| &p.name).collect::<Vec<_>>());
    assert_eq!(format!("{:?}", c.coords), format!("{:?}", f.coords));
}

#[test]
fn drafts_that_change_a_profile_are_refused() {
    let err = |src: &str| refused(src).expect("refused");
    let e = err("(polygon (vec (vec -5 -2) (vec 5 -2 1) (vec 5 2) (vec -5 2 1)) (vec 0 -2 0 -2) 0 5)");
    assert!(e.contains("no longer meet"), "{e}");
    let e = err("(polygon (vec (vec -5 -2) (vec 5 -2 1 1) (vec 5 2) (vec -5 2 1)))");
    assert!(e.contains("smooth"), "{e}");
}

#[test]
fn a_curves_derivative_holds_its_value() {
    use curve::{Ex, kx, xdiv, xlin};
    use ink_core::interval::I;
    let d = Ex::d(&xdiv(&xlin(0.0, 1.0), &kx(3.0))).at(I::point(0.5));
    let third = 1.0 / 3.0;
    assert!(d.lo <= third && d.hi > third, "{d:?}");
}

pub(super) fn slab() -> (Vec<[f64; 4]>, Vec<f64>, f64, f64) {
    let p: Vec<[f64; 4]> = vec![
        [-15.5315, 17.0928, 0.0, 0.0],
        [-18.0788, 21.5048, 0.475177, 0.0],
        [-19.2932, 21.7014, 0.161624, 0.0],
        [-28.4406, 5.8577, 0.475177, 0.0],
        [-27.6631, 4.90429, 0.0, 0.0],
        [-22.5685, 4.90429, 0.0, 0.0],
        [-19.737, 0.0, 0.0, 0.0],
        [-22.5685, -4.90429, 0.0, 0.0],
        [-27.6631, -4.90429, 0.475177, 0.0],
        [-28.4406, -5.8577, 0.161624, 0.0],
        [-19.2932, -21.7014, 0.475177, 0.0],
        [-18.0788, -21.5048, 0.0, 0.0],
        [-15.5315, -17.0928, 0.0, 0.0],
        [-9.86851, -17.0928, 0.0, 0.0],
        [-7.03702, -21.997, 0.0, 0.0],
        [-9.58429, -26.409, 0.475177, 0.0],
        [-9.14736, -27.5591, 0.0802909, 0.0],
        [-0.0, -29.0375, 0.0802909, 0.0],
        [9.14736, -27.5591, 0.475177, 0.0],
        [9.58429, -26.409, 0.0, 0.0],
        [7.03702, -21.997, 0.0, 0.0],
        [9.86851, -17.0928, 0.0, 0.0],
        [15.5315, -17.0928, 0.0, 0.0],
        [18.0788, -21.5048, 0.475177, 0.0],
        [19.2932, -21.7014, 0.161624, 0.0],
        [28.4406, -5.8577, 0.475177, 0.0],
        [27.6631, -4.90429, 0.0, 0.0],
        [22.5685, -4.90429, 0.0, 0.0],
        [19.737, -0.0, 0.0, 0.0],
        [22.5685, 4.90429, 0.0, 0.0],
        [27.6631, 4.90429, 0.475177, 0.0],
        [28.4406, 5.8577, 0.161624, 0.0],
        [19.2932, 21.7014, 0.475177, 0.0],
        [18.0788, 21.5048, 0.0, 0.0],
        [15.5315, 17.0928, 0.0, 0.0],
        [9.86851, 17.0928, 0.0, 0.0],
        [7.03702, 21.997, 0.0, 0.0],
        [9.58429, 26.409, 0.475177, 0.0],
        [9.14736, 27.5591, 0.0802909, 0.0],
        [0.0, 29.0375, 0.0802909, 0.0],
        [-9.14736, 27.5591, 0.475177, 0.0],
        [-9.58429, 26.409, 0.0, 0.0],
        [-7.03702, 21.997, 0.0, 0.0],
        [-9.86851, 17.0928, 0.0, 0.0],
    ];
    let drafts = [2, 2, 2, 2, 2, 1, 1, 2, 2, 2, 2, 2, 1, 1, 2, 2, 2, 2, 2, 2, 1, 1, 2, 2, 2, 2, 2, 1, 1, 2, 2, 2, 2, 2, 1, 1, 2, 2, 2, 2, 2, 2, 1, 1].map(f64::from);
    (p, drafts.to_vec(), -0.746125, 0.841375)
}

#[test]
fn the_sign_is_the_sections_densely() {
    let (_, w, _) = profiles().remove(0);
    let f = field(&format!("(polygon {} (vec 7.5 -5 2.5 10) -6 8)", ink_points(&w)));
    let v = f([3.383960840828903, 10.281094040663824, 1.0]);
    assert!(v < 0.0, "the window 1e-6 inside: {v}");
    let f = field("(polygon (vec (vec -1 -1 1) (vec 1 -1) (vec 1.001 -0.98) (vec 1.001 3) (vec -1 3)) 10 0 1)");
    let v = f([0.0, 0.0, 0.5]);
    assert!(v < -0.1, "the near-tangent profile: {v}");
    let mut rng = Rng(13);
    let mut flat: Vec<(String, Vec<[f64; 3]>)> = vec![("0409's outer loop".into(), LOBES.to_vec()), ("ears".into(), EARS.to_vec()), ("S bends".into(), BENDS.to_vec())];
    flat.extend(rounded_stars(&mut rng, 40).into_iter().map(|s| ("rounded star".into(), s)));
    for (name, p, _) in profiles() {
        flat.push((name.into(), section(&p)));
    }
    use rayon::prelude::*;
    flat.par_iter().for_each(|(name, sec)| {
        let t = polygon(sec).unwrap_or_else(|e| panic!("{name}: {e}"));
        signs(|x, y| ev(&t, x, y), sec, name);
    });
}

#[test]
fn the_sign_of_a_drafted_profile_is_its_sections_at_every_height() {
    use rayon::prelude::*;
    let window = profiles().remove(0).1;
    let mut drafted: Vec<(String, Vec<[f64; 4]>, Vec<f64>, f64, f64)> = profiles().into_iter().map(|(n, p, d)| (n.to_string(), p, d, -6.0, 8.0)).collect();
    drafted.push(("window drafted 7.5, -5, 2.5, 10".into(), window, vec![7.5, -5.0, 2.5, 10.0], -6.0, 8.0));
    let (p, d, z0, z1) = slab();
    drafted.push(("omni slab".into(), p, d, z0, z1));
    let near = vec![[-1.0, -1.0, 1.0, 0.0], [1.0, -1.0, 0.0, 0.0], [1.001, -0.98, 0.0, 0.0], [1.001, 3.0, 0.0, 0.0], [-1.0, 3.0, 0.0, 0.0]];
    drafted.push(("a line meeting an arc wall nearly tangentially".into(), near, vec![10.0; 5], 0.0, 1.0));
    drafted.par_iter().for_each(|(name, p, drafts, z0, z1)| drafted_signs(p, drafts, *z0, *z1, 24, name).unwrap());
}

#[test]
fn drafts_that_change_a_construction_are_read_in_pieces() {
    let notch = vec![
        [10.0, -10.0, 0.0, 0.0],
        [10.0, -5.0, 0.0, 0.0],
        [6.45, -3.0, 0.0, 1.75],
        [6.45, 3.0, 0.0, 1.75],
        [10.0, 5.0, 0.0, 0.0],
        [10.0, 10.0, 0.0, 0.0],
        [-10.0, 10.0, 0.0, 0.0],
        [-10.0, -10.0, 0.0, 0.0],
    ];
    for (z0, z1) in [(0.0, 2.0), (1.0, 2.0)] {
        drafted_signs(&notch, &[-45.0; 8], z0, z1, 32, "notch").unwrap();
    }
    for (k, hub) in HUB_LOOPS.iter().enumerate() {
        drafted_signs(hub, &vec![2.0; hub.len()], -2.075, 2.075, 8, &format!("hub loop {k}")).unwrap();
    }
}

const HUB_LOOPS: [&[[f64; 4]]; 3] = [
    &[
        [-5.5098, 14.8959, -0.04722, 0.0],
        [-2.6173, 15.665, 0.36603, 0.0],
        [-1.2919, 17.2273, 0.0, 0.0],
        [-1.2912, 17.5968, 0.58805, 0.0],
        [-3.6305, 18.9039, -0.1393, 0.0],
        [-6.1631, 18.1843, 0.0, 0.0],
        [-6.249, 18.185, 0.58268, 0.0],
        [-7.6055, 15.888, 0.0, 0.0],
        [-7.4361, 15.5934, 0.36603, 0.0],
    ],
    &[
        [38.6014, 2.0965, -0.27734, 0.0],
        [42.545, 4.4662, -0.23715, 0.0],
        [46.1289, 2.6651, 0.35135, 0.0],
        [47.9561, 2.1228, 0.35211, 0.0],
        [48.9853, 3.7328, 0.0688, 0.0],
        [46.1347, 16.8844, 0.29739, 0.0],
        [44.811, 17.9178, 0.29688, 0.0],
        [43.3027, 17.1875, -0.25714, 0.0],
        [36.8451, 13.6313, -0.18169, 0.0],
        [31.8128, 15.5224, 0.32052, 0.0],
        [29.9765, 15.7041, 0.0, 0.0],
        [15.5934, 7.4361, 0.36603, 0.0],
        [14.8959, 5.5098, -0.04722, 0.0],
        [15.665, 2.6173, 0.36603, 0.0],
        [17.2273, 1.2919, 0.0, 0.0],
        [37.197, 1.2542, 0.27786, 0.0],
    ],
    &[
        [42.545, -4.4662, -0.27023, 0.0],
        [38.6583, -2.2, 0.26974, 0.0],
        [37.28, -1.3946, 0.0, 0.0],
        [28.4581, -1.378, 0.58268, 0.0],
        [27.1383, -3.6963, -0.42831, 0.0],
        [25.2671, -10.4137, 0.58805, 0.0],
        [25.2193, -13.0929, 0.0, 0.0],
        [29.8709, -15.7903, 0.32558, 0.0],
        [31.7297, -15.5962, -0.18545, 0.0],
        [36.8451, -13.6313, -0.25714, 0.0],
        [43.3027, -17.1874, 0.29688, 0.0],
        [44.811, -17.9178, 0.29739, 0.0],
        [46.1347, -16.8844, 0.0739, 0.0],
        [49.0509, -2.7389, 0.38244, 0.0],
        [47.7295, -1.0852, 0.24345, 0.0],
        [46.56, -1.9562, -0.28686, 0.0],
    ],
];

#[test]
fn rounded_data_is_drafted_exactly() {
    use rayon::prelude::*;
    let mut rng = Rng(23);
    let stars = rounded_stars(&mut rng, 60);
    let results: Vec<Result<(), String>> = stars
        .par_iter()
        .enumerate()
        .filter_map(|(k, sec)| {
            let r = decimals(sec, [1e2, 1e4, 1e6][k % 3]);
            if !simple(&r) {
                return None;
            }
            let p: Vec<[f64; 4]> = r.iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
            let a = [-7.0, -2.0, 2.0, 7.0][k % 4];
            let drafts: Vec<f64> = (0..p.len()).map(|i| if k % 5 == 0 { a * [1.0, 0.5, 1.5][i % 3] } else { a }).collect();
            let (z0, z1) = [(-3.0, 3.0), (0.0, 5.0), (-5.0, 1.0)][k % 3];
            let w = drafted_walls(&p, &drafts);
            if (0..=8).any(|i| w.solve(z0 + (z1 - z0) * i as f64 / 8.0).map_or(true, |s| !simple(&s.0))) {
                return None;
            }
            Some(drafted_signs(&p, &drafts, z0, z1, 4, &format!("star {k}")))
        })
        .collect();
    let tried = results.len();
    let refused: Vec<String> = results.into_iter().filter_map(Result::err).collect();
    assert!(tried >= 30 && refused.is_empty(), "{} of {tried} refused: {refused:#?}", refused.len());
}

#[test]
// -6.28 is a test coordinate, not tau.
#[allow(clippy::approx_constant)]
fn a_construction_built_alike_where_it_stops_is_built_again_farther_on() {
    let rounded: Vec<[f64; 4]> = [
        [10.02, -1.53, 0.456],
        [10.72, 0.51, 0.0],
        [7.85, 5.47, 0.124],
        [7.48, 5.86, 0.0],
        [3.3, 8.44, 0.021],
        [3.27, 8.46, 0.0],
        [-2.05, 11.18, 0.328],
        [-2.94, 11.03, 0.107],
        [-6.97, 4.62, 0.13],
        [-7.01, 4.14, 0.0],
        [-6.26, -0.28, 0.003],
        [-6.26, -0.28, 0.0],
        [-5.74, -3.11, 0.22],
        [-5.02, -4.13, 0.0],
        [-2.38, -5.65, 0.125],
        [-1.7, -5.85, -0.113],
        [2.16, -6.84, 0.419],
        [3.88, -6.28, 0.0],
        [5.35, -3.32, -0.215],
        [5.8, -2.95, 0.03],
    ]
    .map(|p| [p[0], p[1], p[2], 0.0])
    .to_vec();
    drafted_signs(&rounded, &vec![7.0; rounded.len()], -3.0, 3.0, 12, "rounded data").unwrap();
    let strip: Vec<[f64; 4]> = [
        [-22.225, 6.1, 0.0],
        [22.225, 6.1, 0.0],
        [22.225, 2.0193, 1.0],
        [22.225, -2.0193, 0.0],
        [22.225, -6.1, 0.0],
        [5.735063, -6.1, -0.190935],
        [5.519564, -5.55625, 0.0],
        [5.519564, -4.92125, 0.414214],
        [4.725814, -4.1275, 0.0],
        [-15.832306, -4.1275, -0.145114],
        [-16.264929, -3.999239, 0.082904],
        [-21.62422, -1.663528, -0.343985],
        [-22.225, -0.893591, 0.0],
    ]
    .map(|p| [p[0], p[1], p[2], 0.0])
    .to_vec();
    let drafts = [45.0, 0.0, 0.0, 0.0, 45.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    drafted_signs(&strip, &drafts, -0.25, 0.25, 12, "nut strip").unwrap();
    let f = field(&drafted_src(&strip, &drafts, -0.25, 0.25));
    for z in [-3.0, 0.5, 5.5] {
        let v = f([-10.0, 0.0, z]);
        assert!(v <= -(z.abs() - 0.25).min(4.1275) + 1e-9, "the strip's body at z = {z}: {v}");
    }
    let (plate, chamfers, z0, z1) = mpm_plate();
    drafted_signs(&plate, &chamfers, z0, z1, 12, "MPM saddle mount").unwrap();
}

#[test]
fn a_drafted_profile_may_degenerate_at_its_ends() {
    let wedge = [[36.83, 319.0875, 0.0, 0.0], [36.83, 317.5, 0.0, 0.0], [38.4175, 317.5, 0.0, 0.0]];
    drafted_signs(&wedge, &[45.0, 0.0, 0.0], -1.5875, 1.5875, 8, "wedge").unwrap();
    let ridge = [[-393.133162, -92.10675, 0.0, 0.0], [-392.68415, -92.42425, 0.0, 0.0], [-392.68415, -47.27575, 0.0, 0.0], [-393.133162, -47.59325, 0.0, 0.0]];
    drafted_signs(&ridge, &[30.0, 45.0, 30.0, 45.0], -0.224506, 0.224506, 8, "ridge").unwrap();
    let needle =
        [[-27.609593, -16.002, 0.0, 0.0], [-27.609593, -21.139, 0.0, 0.0], [-23.947809, -24.800784, 0.0, 0.0], [-28.206038, -21.139, 0.0, 0.0], [-28.206038, -16.002, 0.0, 0.0]];
    drafted_signs(&needle, &[0.0, 0.0, 21.156354, 30.691133, 0.0], -1.004882, 1.004882, 8, "needle").unwrap();
    let tooth = [[-0.805667, 6.94052, -0.057587, 0.0], [0.805813, 6.940436, 0.0, 0.0], [1.979946, 6.26255, 0.154314, 0.0], [-1.979946, 6.26255, 0.0, 0.0]];
    drafted_signs(&tooth, &[-45.0, 0.0, 0.0, 0.0], -0.418794, 0.418794, 8, "spool tooth").unwrap();
}

/// Through JSON, as the disk cache keeps it.
fn kept_and_read(key: &[u64], d: &walls::Drafted) -> (stored::Stored, walls::Drafted) {
    let kept = stored::Stored::of(key, d);
    let json = serde_json::to_vec(&kept).unwrap();
    let back: stored::Stored = serde_json::from_slice(&json).unwrap();
    assert_eq!(back, kept, "JSON keeps every bit");
    assert!(back.read(&[key, &[0]].concat()).is_none() && back.read(&key[1..]).is_none(), "another key is not this polygon");
    let read = back.read(key).expect("read back");
    assert_eq!(stored::Stored::of(key, &read), kept, "read back, kept again: the same bits, curves shared as they were");
    (kept, read)
}

#[test]
fn a_kept_drafted_polygon_reads_back_bit_for_bit_with_its_curves_shared() {
    use curve::{Ex, kx};
    use std::sync::Arc;
    let tiny = f64::from_bits(1);
    let nan = f64::from_bits(0x7ff8_0000_dead_beef);
    let shared = Arc::new(Ex::Lin(-0.0, 0.1 + 0.2));
    let r = Arc::new(Ex::Bin(BinOp::Mul, shared.clone(), Arc::new(Ex::Sqrt(shared.clone()))));
    let path = walls::Path {
        z: [-0.0, 0.1 + 0.2],
        pts: vec![[shared.clone(), kx(-0.0)], [kx(tiny), r.clone()]],
        circles: vec![([shared.clone(), shared.clone()], r.clone())],
        on_walls: vec![vec![0, 2], vec![]],
        planes: vec![Some(([-0.0, tiny], nan, 1.0 / 3.0)), None],
        arcs: vec![true, false],
        eps: 1e-300,
    };
    let t = T::Max(vec![T::Lin(-0.0, tiny, nan, Some(Normal::Arc(1, 2))), T::Neg(Box::new(T::Disc(1.0, 2.0, 3.0, Some(4)))), T::Min(vec![T::Lin(0.0, 1.0, 2.0, None)])]);
    let d = walls::Drafted {
        pieces: vec![walls::Part { t, range: [-0.0, 1.0], held: [tiny, nan], mv: path }],
        lo: [-0.0, -1.5],
        hi: [nan, 2.0],
        caps: [Some(vec![[-0.0, tiny, 3.0]]), None],
        closed: [Some(-0.0), None],
    };
    let key = [1, 2, 3, u64::MAX];
    let (_, back) = kept_and_read(&key, &d);
    let b = |v: f64| v.to_bits();
    assert_eq!((b(back.lo[0]), b(back.hi[0]), b(back.closed[0].unwrap())), (b(-0.0), b(nan), b(-0.0)));
    assert_eq!(back.caps[0].as_ref().unwrap()[0].map(b), [b(-0.0), 1, b(3.0)]);
    assert!(back.caps[1].is_none() && back.closed[1].is_none());
    let (p, q) = (&back.pieces[0], &d.pieces[0]);
    assert_eq!((p.range.map(b), p.held.map(b)), (q.range.map(b), q.held.map(b)));
    assert_eq!((p.mv.z.map(b), b(p.mv.eps), &p.mv.arcs, &p.mv.on_walls), (q.mv.z.map(b), b(q.mv.eps), &q.mv.arcs, &q.mv.on_walls));
    let plane = |m: &walls::Path| m.planes.iter().map(|p| p.map(|(n, k, s)| (n.map(b), b(k), b(s)))).collect::<Vec<_>>();
    assert_eq!(plane(&p.mv), plane(&q.mv));
    let T::Max(v) = &p.t else { panic!("{:?}", p.t) };
    assert!(matches!(v[0], T::Lin(a, x, n, Some(Normal::Arc(1, 2))) if b(a) == b(-0.0) && b(x) == 1 && b(n) == b(nan)));
    assert!(matches!(&v[1], T::Neg(d) if matches!(**d, T::Disc(1.0, 2.0, 3.0, Some(4)))));
    let m = &p.mv;
    assert!(Arc::ptr_eq(&m.pts[0][0], &m.circles[0].0[0]) && Arc::ptr_eq(&m.circles[0].0[0], &m.circles[0].0[1]), "one curve read thrice is one curve");
    assert!(Arc::ptr_eq(&m.pts[1][1], &m.circles[0].1));
    let Ex::Bin(BinOp::Mul, x, s) = &*m.circles[0].1 else { panic!() };
    let Ex::Sqrt(y) = &**s else { panic!() };
    assert!(Arc::ptr_eq(x, y) && Arc::ptr_eq(x, &m.pts[0][0]));
    assert!(matches!(**x, Ex::Lin(a, s) if b(a) == b(-0.0) && b(s) == b(0.1 + 0.2)));
}

#[test]
fn a_kept_drafted_polygon_lowers_to_the_graph_its_solve_does() {
    let pts = [
        [6.5272, -3.0, 0.0, 0.0],
        [5.7299, -3.0, -0.21568, 0.0],
        [1.5581, -6.2772, 0.0, 0.0],
        [1.5355, -6.3352, -0.17783, 0.0],
        [-2.9299, -5.823, 0.0, 0.0],
        [-2.9299, -5.766, -0.25844, 0.0],
        [-6.4421, -0.575, 0.0, 0.0],
        [-8.8125, -0.575, 0.0, 0.0],
        [-8.8125, 0.575, 0.0, 0.0],
        [-6.4421, 0.575, -0.25844, 0.0],
        [-2.9299, 5.766, 0.0, 0.0],
        [-2.9299, 5.823, -0.17783, 0.0],
        [1.5355, 6.3352, 0.0, 0.0],
        [1.532, 6.2836, -0.21558, 0.0],
        [5.7299, 3.0, 0.0, 0.0],
        [6.5272, 3.0, 0.0, 0.0],
    ];
    let drafts: [f64; 16] = [0.0, -1.0, -0.778, 0.575, -1.0, -1.0, 0.0, 51.34, 0.0, -1.0, -1.0, 0.575, -0.778, -1.0, 0.0, 0.844];
    let slopes: Vec<f64> = drafts.iter().map(|d| d.to_radians().tan()).collect();
    let d = drafted_walls(&pts, &drafts).drafted(-1.35, 1.35).unwrap();
    assert!(d.pieces.len() > 1 && d.pieces.iter().any(|p| p.mv.arcs.iter().any(|&a| a)), "pieces with arcs");
    let (_, back) = kept_and_read(&cache::drafted_key(&pts, &slopes, -1.35, 1.35), &d);
    let lowered = |d: &walls::Drafted| {
        let mut doc = load("(def f 0)").unwrap();
        let f = doc.walls_drafted(d, &pts).unwrap();
        let nodes: Vec<String> = doc.g.nodes.iter().map(|n| format!("{n:?}")).collect();
        let consts: Vec<u64> = (0..doc.g.nodes.len() as u32).filter_map(|n| doc.g.constant_value(n)).map(f64::to_bits).collect();
        (f, nodes, consts, doc.g.wild().map(f64::to_bits))
    };
    assert_eq!(lowered(&back), lowered(&d));
}
