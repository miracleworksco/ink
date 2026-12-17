use super::*;

mod bounds;
mod changes;
mod drafted;
mod exactness;
mod fields;
mod sections;

fn edge(pts: &[[f64; 3]], i: usize) -> (P, P, f64) {
    let q = pts[(i + 1) % pts.len()];
    ([pts[i][0], pts[i][1]], [q[0], q[1]], pts[i][2])
}

fn ev(t: &T, x: f64, y: f64) -> f64 {
    match t {
        T::Lin(a, b, c, _) => a * x + b * y + c,
        T::Disc(cx, cy, r, _) => (x - cx).hypot(y - cy) - r,
        T::Round { c, r, n0, n1, .. } => {
            let q = [x - c[0], y - c[1]];
            let emax = |a: f64, b: f64| if a > 0.0 && b > 0.0 { a.hypot(b) } else { a.max(b) };
            if dot(*n0, *n1) == 0.0 {
                emax(dot(*n0, q), dot(*n1, q)) - r
            } else {
                let b = unit(add(*n0, *n1));
                let w = [-b[1], b[0]];
                let (ca, sa) = (dot(b, *n1), dot(w, *n1).abs());
                let (bx, wy) = (dot(b, q), dot(w, q).abs());
                let (v, s) = (ca * bx + sa * wy, sa * bx - ca * wy);
                v.min(0.0) + emax(v, s).max(0.0) - r
            }
        }
        T::Max(v) => v.iter().map(|t| ev(t, x, y)).fold(f64::MIN, f64::max),
        T::Min(v) => v.iter().map(|t| ev(t, x, y)).fold(f64::MAX, f64::min),
        T::Neg(a) => -ev(a, x, y),
    }
}

fn exact(pts: &[[f64; 3]], x: f64, y: f64) -> f64 {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};
    let (n, p) = (pts.len(), [x, y]);
    let mut d = f64::MAX;
    let mut inside = false;
    let mut cross_at = |a: P, q: P, xq: &dyn Fn() -> f64| {
        if (a[1] > y) != (q[1] > y) && x < xq() {
            inside = !inside;
        }
    };
    for i in 0..n {
        let (a, q, b) = edge(pts, i);
        if b == 0.0 {
            cross_at(a, q, &|| a[0] + (y - a[1]) * (q[0] - a[0]) / (q[1] - a[1]));
            let e = sub(q, a);
            let t = (dot(sub(p, a), e) / dot(e, e)).clamp(0.0, 1.0);
            d = d.min(norm(sub(p, add(a, mul(e, t)))));
            continue;
        }
        let arc = arc_of(a, q, b);
        let (u, ua) = (sub(p, arc.c), sub(a, arc.c));
        let (t0, sweep) = (ua[1].atan2(ua[0]), 4.0 * b.atan());
        let turn = (b.signum() * cross(ua, u)).atan2(dot(ua, u)).rem_euclid(TAU);
        d = d.min(if turn <= sweep.abs() { (norm(u) - arc.r).abs() } else { norm(sub(p, a)).min(norm(sub(p, q))) });
        let mut cuts: Vec<(f64, P)> = vec![(0.0, a)];
        let first = ((t0 - FRAC_PI_2) / PI).floor() as i64 - 1;
        for k in first..first + 6 {
            let th = FRAC_PI_2 + k as f64 * PI;
            let along = (th - t0) * sweep.signum();
            if along > 0.0 && along < sweep.abs() {
                cuts.push((along, [arc.c[0], arc.c[1] + if k.rem_euclid(2) == 0 { arc.r } else { -arc.r }]));
            }
        }
        cuts.sort_by(|x, y| x.0.total_cmp(&y.0));
        cuts.push((sweep.abs(), q));
        for w in cuts.windows(2) {
            let mid = t0 + sweep.signum() * 0.5 * (w[0].0 + w[1].0);
            let side = mid.cos().signum();
            cross_at(w[0].1, w[1].1, &|| arc.c[0] + side * (arc.r * arc.r - (y - arc.c[1]).powi(2)).max(0.0).sqrt());
        }
    }
    if inside { -d } else { d }
}

fn probe_edges(sec: &[[f64; 3]], divisions: usize, offsets: &[f64], size: f64, probe: impl Fn(f64, f64)) {
    for i in 0..sec.len() {
        let (a, q, b) = edge(sec, i);
        for k in 1..divisions {
            let u = k as f64 / divisions as f64;
            let (at, nrm) = if b == 0.0 {
                (add(a, mul(sub(q, a), u)), right(a, q))
            } else {
                let arc = arc_of(a, q, b);
                let ua = sub(a, arc.c);
                let t = ua[1].atan2(ua[0]) + 4.0 * b.atan() * u;
                let dir = [t.cos(), t.sin()];
                (add(arc.c, mul(dir, arc.r)), dir)
            };
            for &e in offsets {
                for side in [-1.0, 1.0] {
                    let p = add(at, mul(nrm, side * e * size));
                    probe(p[0], p[1]);
                }
            }
        }
    }
}

fn signs(f: impl Fn(f64, f64) -> f64, sec: &[[f64; 3]], what: &str) {
    let (lo, hi) = (0..2).fold(([f64::MAX; 2], [f64::MIN; 2]), |(mut lo, mut hi), k| {
        for p in sec {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
        (lo, hi)
    });
    let size = norm(sub(hi, lo));
    let allow = 100.0 * 1e-9 * size;
    let probe = |x: f64, y: f64| {
        let (v, d) = (f(x, y), exact(sec, x, y));
        assert!((v < 0.0) == (d < 0.0) && v != 0.0 || (d.abs() <= allow && v.abs() <= allow), "{what}: sign at ({x}, {y}): {v} against {d}");
        assert!(v.abs() <= d.abs() * (1.0 + 1e-9) + allow, "{what}: over the distance at ({x}, {y}): {v} against {d}");
    };
    probe_edges(sec, 24, &[1e-6, 1e-5, 1e-4, 1e-3, 1e-2, 1e-1, 1.0], size, probe);
    for i in 0..=40 {
        for j in 0..=40 {
            probe(lo[0] - 0.1 * size + (hi[0] - lo[0] + 0.2 * size) * i as f64 / 40.0, lo[1] - 0.1 * size + (hi[1] - lo[1] + 0.2 * size) * j as f64 / 40.0);
        }
    }
}

struct Rng(u64);
impl Rng {
    fn f(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.f()
    }
}

fn star(rng: &mut Rng, n: usize, r0: f64, r1: f64, bulge: f64, cw: bool) -> Vec<[f64; 3]> {
    let mut v: Vec<[f64; 3]> = (0..n)
        .map(|i| {
            let a = std::f64::consts::TAU * (i as f64 + rng.range(-0.2, 0.2)) / n as f64;
            let r = rng.range(r0, r1);
            let b = if rng.f() < 0.4 { rng.range(-bulge, bulge) } else { 0.0 };
            [r * a.cos(), r * a.sin(), b]
        })
        .collect();
    if cw {
        let m = v.len();
        v = (0..m).map(|k| [v[m - 1 - k][0], v[m - 1 - k][1], -v[(2 * m - 2 - k) % m][2]]).collect();
    }
    v
}

fn simple(pts: &[[f64; 3]]) -> bool {
    let n = pts.len();
    let mut poly: Vec<P> = Vec::new();
    for i in 0..n {
        let (a, q, b) = edge(pts, i);
        for s in 0..40 {
            let u = s as f64 / 40.0;
            poly.push(if b == 0.0 {
                add(a, mul(sub(q, a), u))
            } else {
                let arc = arc_of(a, q, b);
                let a0 = (a[1] - arc.c[1]).atan2(a[0] - arc.c[0]);
                add(arc.c, mul([(a0 + 4.0 * b.atan() * u).cos(), (a0 + 4.0 * b.atan() * u).sin()], arc.r))
            });
        }
    }
    let m = poly.len();
    let lp = Loop { pts: poly, bs: vec![0.0; m], eps: 1e-9, defs: vec![Def::Half; m], ids: (0..m as u32).collect(), next: m as u32 };
    lp.crossing().is_none()
}

fn check(pts: &[[f64; 3]], rng: &mut Rng, what: &str) {
    let t = polygon(pts).unwrap_or_else(|e| panic!("{what}: {e}: {pts:?}"));
    let (lo, hi) = (0..2).fold(([f64::MAX; 2], [f64::MIN; 2]), |(mut lo, mut hi), k| {
        for p in pts {
            lo[k] = lo[k].min(p[k] - 8.0);
            hi[k] = hi[k].max(p[k] + 8.0);
        }
        (lo, hi)
    });
    for _ in 0..200 {
        let (x, y) = (rng.range(lo[0], hi[0]), rng.range(lo[1], hi[1]));
        let (f, d) = (ev(&t, x, y), exact(pts, x, y));
        if d.abs() > 1e-4 {
            assert_eq!(f < 0.0, d < 0.0, "{what}: sign at ({x}, {y}): {f} against {d}: {pts:?}");
        }
        assert!(f.abs() <= d.abs() + 1e-4, "{what}: over the distance at ({x}, {y}): {f} against {d}: {pts:?}");
    }
    fn leaves(t: &T, out: &mut Vec<T>) {
        match t {
            T::Lin(..) | T::Disc(..) => out.push(t.clone()),
            T::Round { drafted, .. } => drafted.iter().for_each(|t| leaves(t, out)),
            T::Max(v) | T::Min(v) => v.iter().for_each(|t| leaves(t, out)),
            T::Neg(a) => leaves(a, out),
        }
    }
    let mut ls = Vec::new();
    leaves(&t, &mut ls);
    let span = norm(sub(hi, lo));
    for l in &ls {
        for k in 0..8 {
            let s = rng.f();
            let [x, y] = match *l {
                T::Lin(a, b, c, _) => add(mul([a, b], -c), mul([-b, a], (s - 0.5) * 2.0 * span)),
                T::Disc(cx, cy, r, _) => add([cx, cy], mul([(s * std::f64::consts::TAU).cos(), (s * std::f64::consts::TAU).sin()], r)),
                _ => unreachable!(),
            };
            if !(lo[0]..hi[0]).contains(&x) || !(lo[1]..hi[1]).contains(&y) {
                continue;
            }
            let (f, d) = (ev(&t, x, y), exact(pts, x, y));
            if d.abs() > 1e-3 {
                assert!(f.abs() > 1e-9 && (f < 0.0) == (d < 0.0), "{what}: on a term's zero ({k}) at ({x}, {y}): {f} against {d}: {pts:?}");
            }
        }
    }
}

const LOBES: [[f64; 3]; 24] = [
    [160.076496, 320.509146, -0.071943],
    [163.615709, 322.552512, 0.219551],
    [164.786824, 323.788159, -0.717273],
    [173.033176, 323.788159, 0.219551],
    [174.204291, 322.552512, -0.071943],
    [177.743504, 320.509146, 0.219551],
    [179.399163, 320.112755, -0.717273],
    [183.522339, 312.971204, 0.219551],
    [183.037794, 311.339165, -0.071943],
    [183.037794, 307.252435, 0.219551],
    [183.522339, 305.620396, -0.717273],
    [179.399163, 298.478845, 0.219551],
    [177.743504, 298.082454, -0.071943],
    [174.204291, 296.039088, 0.219551],
    [173.033176, 294.803441, -0.717273],
    [164.786824, 294.803441, 0.219551],
    [163.615709, 296.039088, -0.071943],
    [160.076496, 298.082454, 0.219551],
    [158.420837, 298.478845, -0.717273],
    [154.297661, 305.620396, 0.219551],
    [154.782206, 307.252435, -0.071943],
    [154.782206, 311.339165, 0.219551],
    [154.297661, 312.971204, -0.717273],
    [158.420837, 320.112755, 0.219551],
];

const EARS: [[f64; 3]; 16] = [
    [91.2812, 35.3019, -0.12284188688065735],
    [91.8392, 37.5387, 0.7401667088289183],
    [87.545, 41.833, -0.12284275700161461],
    [85.3082, 41.275, 0.0],
    [-85.3082, 41.275, -0.12284188688065707],
    [-87.545, 41.833, 0.7400962681121066],
    [-91.8392, 37.5387, -0.12284275700161412],
    [-91.2812, 35.3019, 0.0],
    [-91.2812, -35.3019, -0.12284188688065735],
    [-91.8392, -37.5387, 0.7401667088289183],
    [-87.545, -41.833, -0.12284275700161461],
    [-85.3082, -41.275, 0.0],
    [85.3082, -41.275, -0.12284188688065707],
    [87.545, -41.833, 0.7400962681121066],
    [91.8392, -37.5387, -0.12284275700161412],
    [91.2812, -35.3019, 0.0],
];
const BENDS: [[f64; 3]; 24] = [
    [-14.4432, 15.49135, -0.131652],
    [-15.08125, 17.8726, -0.339454],
    [-11.55138, 22.47282, -0.339454],
    [-6.1943, 20.25385, 0.0],
    [-5.49926, 19.05, 0.267949],
    [0.0, 15.875, -0.267949],
    [13.74815, 7.9375, 0.267949],
    [19.24741, 4.7625, 0.0],
    [20.6375, 4.7625, -0.414214],
    [25.4, 0.0, -0.414214],
    [20.6375, -4.7625, 0.0],
    [19.24741, -4.7625, 0.267949],
    [13.74815, -7.9375, -0.267949],
    [0.0, -15.875, 0.267949],
    [-5.49926, -19.05, 0.0],
    [-6.1943, -20.25385, -0.339454],
    [-11.55138, -22.47282, -0.339454],
    [-15.08125, -17.8726, -0.131652],
    [-14.4432, -15.49135, 0.0],
    [-13.74815, -14.2875, 0.267949],
    [-13.74815, -7.9375, -0.131652],
    [-15.875, 0.0, -0.131652],
    [-13.74815, 7.9375, 0.267949],
    [-13.74815, 14.2875, 0.0],
];

fn rounded_stars(rng: &mut Rng, count: usize) -> Vec<Vec<[f64; 3]>> {
    let mut out = Vec::new();
    while out.len() < count {
        let n = 3 + (rng.f() * 12.0) as usize;
        let cw = rng.f() < 0.5;
        let pts: Vec<[f64; 4]> = star(rng, n, 5.0, 12.0, 0.3, cw).iter().map(|p| [p[0], p[1], p[2], rng.range(0.3, 1.5)]).collect();
        let Ok(sec) = walls::Walls::new(&pts, &vec![0.0; n]).and_then(|w| w.solve(0.0)) else { continue };
        if simple(&sec.0) {
            out.push(sec.0);
        }
    }
    out
}

static CORE: crate::Registry = crate::Registry::new(&[]);

fn load(src: &str) -> R<Doc> {
    Doc::load_str_in(&CORE, src, "test", std::path::Path::new("."), &[])
}

fn def_f(d: &Doc) -> NodeId {
    let Value::Field(f, _) = d.def("f").unwrap().clone() else { panic!() };
    f
}

fn tape_of(src: &str) -> crate::tape::Tape {
    let d = load(src).unwrap_or_else(|e| panic!("{e:?}"));
    crate::tape::Tape::new(&d.g, def_f(&d))
}

fn try_field(src: &str) -> R<impl Fn([f64; 3]) -> f64 + use<>> {
    let d = load(&format!("(def f {src})"))?;
    let t = crate::tape::Tape::new(&d.g, def_f(&d));
    let ctx = at_rest();
    Ok(move |p| crate::eval::eval_point(&t, &ctx, p))
}

fn field(src: &str) -> impl Fn([f64; 3]) -> f64 + use<> {
    try_field(src).unwrap_or_else(|e| panic!("{e:?}"))
}

fn ink_points(pts: &[[f64; 4]]) -> String {
    let v: Vec<String> = pts.iter().map(|p| format!("(vec {} {} {} {})", p[0], p[1], p[2], p[3])).collect();
    format!("(vec {})", v.join(" "))
}

fn drafted_src(pts: &[[f64; 4]], drafts: &[f64], z0: f64, z1: f64) -> String {
    let ds: Vec<String> = drafts.iter().map(|d| d.to_string()).collect();
    format!("(polygon {} (vec {}) {z0} {z1})", ink_points(pts), ds.join(" "))
}

fn drafted_walls(pts: &[[f64; 4]], drafts: &[f64]) -> walls::Walls {
    walls::Walls::new(pts, &drafts.iter().map(|d| d.to_radians().tan()).collect::<Vec<_>>()).unwrap()
}

fn section(pts: &[[f64; 4]]) -> Vec<[f64; 3]> {
    walls::Walls::new(pts, &vec![0.0; pts.len()]).unwrap().solve(0.0).unwrap().0
}

fn profiles() -> Vec<(&'static str, Vec<[f64; 4]>, Vec<f64>)> {
    let (ri, ro, hs, ang, r) = (11.0f64, 20.0f64, 2.4f64, std::f64::consts::PI / 5.0, 1.5);
    let (n, v) = ([-ang.cos(), ang.sin()], [ang.sin(), ang.cos()]);
    let on = |rad: f64| add(mul(n, hs), mul(v, (rad * rad - hs * hs).sqrt()));
    let (a, b) = (on(ri), on(ro));
    let half = |p: P| (p[0].atan2(p[1]) / 2.0).tan();
    let w = vec![[a[0], a[1], 0.0, r], [b[0], b[1], half(b), r], [-b[0], b[1], 0.0, r], [-a[0], a[1], -half(a), r]];
    let k = w.len();
    let cw: Vec<[f64; 4]> = (0..k).map(|i| [w[k - 1 - i][0], w[k - 1 - i][1], -w[(2 * k - 2 - i) % k][2], w[k - 1 - i][3]]).collect();
    let l = vec![[0.0, 0.0, 0.0, 1.0], [12.0, 0.0, 0.0, 1.0], [12.0, 4.0, 0.0, 0.0], [4.0, 4.0, 0.0, 1.0], [4.0, 10.0, 0.0, 0.0], [0.0, 10.0, 0.0, 1.0]];
    let mouth = vec![[0.0, 0.0, 0.0, 1.0], [12.0, 0.0, 0.0, 1.0], [12.0, 4.0, 0.0, 1.5], [4.0, 4.0, 0.0, 1.0], [4.0, 10.0, 0.0, 1.0], [0.0, 10.0, 0.0, 1.0]];
    let bump = vec![
        [7.3323, 0.0, 0.0, 0.0],
        [3.6662, 6.35, 0.0, 0.0],
        [2.4539, 6.35, -0.19272798, 0.0],
        [1.2269, 6.8411, 0.40032568, 0.0],
        [-1.2269, 6.8411, -0.19272798, 0.0],
        [-2.4539, 6.35, 0.0, 0.0],
        [-3.6662, 6.35, 0.0, 0.0],
        [-7.3323, 0.0, 0.0, 0.0],
        [-3.6662, -6.35, 0.0, 0.0],
        [3.6662, -6.35, 0.0, 0.0],
    ];
    let varied = |len: usize| (0..len).map(|i| [3.0, -2.0, 1.0, 4.0, 2.0, -1.0][i % 6]).collect();
    let alike = vec![2.0; bump.len()];
    vec![
        ("window", varied(w.len()), w),
        ("window, clockwise", varied(cw.len()), cw),
        ("L", varied(l.len()), l),
        ("L rounded at its mouth", varied(mouth.len()), mouth),
        ("bump", alike, bump),
    ]
    .into_iter()
    .map(|(n, d, p)| (n, p, d))
    .collect()
}

fn drafted_signs(p: &[[f64; 4]], drafts: &[f64], z0: f64, z1: f64, k: usize, name: &str) -> Result<(), String> {
    let src = drafted_src(p, drafts, z0, z1);
    let f = try_field(&src).map_err(|e| format!("{name}: {}: {src}", e.message))?;
    let w = drafted_walls(p, drafts);
    use rayon::prelude::*;
    (0..=k).into_par_iter().for_each(|i| {
        let mut z = z0 + (z1 - z0) * i as f64 / k as f64;
        if w.solve(z).is_err() && (i == 0 || i == k) {
            z += (z1 - z0) * if i == 0 { 1e-6 } else { -1e-6 };
        }
        let sec = w.solve(z).unwrap().0;
        signs(|x, y| f([x, y, z]), &sec, &format!("{name} at z = {z}"));
    });
    Ok(())
}

fn decimals(sec: &[[f64; 3]], q: f64) -> Vec<[f64; 3]> {
    sec.iter().map(|p| [(p[0] * q).round() / q, (p[1] * q).round() / q, (p[2] * q * 10.0).round() / q / 10.0]).collect()
}

fn mpm_plate() -> (Vec<[f64; 4]>, Vec<f64>, f64, f64) {
    let plate: Vec<[f64; 4]> = [
        [-11.46338, -51.554063, -0.198912],
        [-11.807997, -51.411317, 0.0],
        [-23.471317, -39.747997, -0.198912],
        [-23.614062, -39.40338, 0.0],
        [-23.614062, 39.403432, -0.198912],
        [-23.471317, 39.74805, 0.0],
        [-20.69805, 42.521317, -0.198912],
        [-20.353432, 42.664062, 0.0],
        [20.35338, 42.664062, -0.198912],
        [20.697997, 42.521317, 0.0],
        [23.662613, 39.556701, -0.009867],
        [23.675942, 39.542836, 0.0],
        [32.053351, 30.476652, -0.403232],
        [32.7025, 29.802599, 0.0],
        [32.7025, -11.088539, -0.279351],
        [32.340152, -11.686481, 0.0],
        [23.673373, -39.467099, -0.121339],
        [23.552742, -39.666572, 0.0],
        [11.807997, -51.411317, -0.198912],
        [11.46338, -51.554063, 0.0],
        [6.661305, -51.554062, -0.199387],
        [6.183469, -51.7525, 0.0],
        [-6.183469, -51.7525, -0.199387],
        [-6.661305, -51.554062, 0.0],
    ]
    .map(|p| [p[0], p[1], p[2], 0.0])
    .to_vec();
    let chamfers =
        [-45.0, -45.0, -45.0, -45.0, -45.0, -45.0, -45.0, -45.0, -45.0, -45.0, -45.0, -45.0, 0.0, 0.0, 0.0, -45.0, -45.0, -45.0, -45.0, -45.0, 0.0, 0.0, 0.0, -45.0].to_vec();
    (plate, chamfers, -0.198437, 0.198437)
}

fn wall_distance(w: &walls::Walls, z0: f64, z1: f64) -> impl Fn(f64, f64, f64) -> f64 {
    let zs: Vec<f64> = (0..=200).map(|i| z0 + (z1 - z0) * i as f64 / 200.0).collect();
    let secs: Vec<Vec<[f64; 3]>> = zs.iter().map(|&z| w.solve(z).unwrap().0).collect();
    move |x, y, z| {
        let at = |k: usize, dz: f64| exact(&secs[k], x, y).abs().hypot(dz);
        let along = (0..zs.len()).map(|k| at(k, z - zs[k])).fold(f64::MAX, f64::min);
        let beyond = if z < z0 {
            at(0, 0.0)
        } else if z > z1 {
            at(200, 0.0)
        } else {
            f64::MAX
        };
        along.min(beyond)
    }
}

fn interval_at(src: &str, p: [f64; 2]) -> ink_core::interval::I {
    let tape = tape_of(src);
    let i = ink_core::interval::I::point;
    crate::eval::eval_interval(&tape, &at_rest(), [i(p[0]), i(p[1]), i(0.0)], None)
}

fn refused(src: &str) -> Option<String> {
    load(&format!("(def f {src})")).err().map(|e| e.message)
}

fn at_rest() -> crate::eval::Ctx {
    crate::eval::Ctx::new(0.0, vec![0.0; 256])
}
