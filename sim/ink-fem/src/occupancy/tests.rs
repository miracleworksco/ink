use super::parts::two_plane_occupancy;
use super::planes::{bent_from, plane_at};
use super::*;
use crate::hold::{self, PAIRS};
use ink_core::graph::{Graph, NodeId, UnOp, Var};

mod scaling;

struct Part {
    tape: Tape,
    lo: V3,
    hi: V3,
    volume: f64,
    centroid: V3,
    spread: Option<[f64; 6]>,
}

struct Field {
    g: Graph,
    x: [NodeId; 3],
}

impl Field {
    fn new() -> Field {
        let mut g = Graph::new();
        let x = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        Field { g, x }
    }
    fn along(&mut self, a: V3, c: V3) -> NodeId {
        let mut sum = self.g.constant(-v3::dot(a, c));
        for k in (0..3).filter(|&k| a[k] != 0.0) {
            let w = self.g.constant(a[k]);
            let t = self.g.mul(w, self.x[k]);
            sum = self.g.add(sum, t);
        }
        sum
    }
    fn length(&mut self, v: &[NodeId]) -> NodeId {
        let squares: Vec<NodeId> = v.iter().map(|&n| self.g.un(UnOp::Square, n)).collect();
        let sum = squares[1..].iter().fold(squares[0], |s, &q| self.g.add(s, q));
        self.g.un(UnOp::Sqrt, sum)
    }
    fn less(&mut self, a: NodeId, v: f64) -> NodeId {
        let v = self.g.constant(v);
        self.g.sub(a, v)
    }
    fn within(&mut self, a: NodeId, half: f64) -> NodeId {
        let a = self.g.un(UnOp::Abs, a);
        self.less(a, half)
    }
    fn all(&mut self, v: &[NodeId]) -> NodeId {
        v[1..].iter().fold(v[0], |m, &n| self.g.max(m, n))
    }
    fn part(&self, root: NodeId, lo: V3, hi: V3, volume: f64, centroid: V3, spread: Option<[f64; 6]>) -> Part {
        Part { tape: Tape::new(&self.g, root), lo, hi, volume, centroid, spread }
    }
}

fn in_frame(f: [V3; 3], d: V3) -> [f64; 6] {
    PAIRS.map(|(i, j)| (0..3).map(|k| d[k] * f[k][i] * f[k][j]).sum())
}

fn frame(axis: V3) -> [V3; 3] {
    let a = v3::direction(axis).expect("an axis");
    let u = v3::direction(v3::cross(a, if a[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] })).expect("a frame");
    [a, u, v3::cross(a, u)]
}

#[derive(Clone, Copy)]
enum Written {
    Distance,
    Squared,
    Cubed,
}

fn ball(c: V3, r: f64, written: Written) -> Part {
    let mut f = Field::new();
    let d: Vec<NodeId> = (0..3).map(|k| f.less(f.x[k], c[k])).collect();
    let from = f.length(&d);
    let distance = f.less(from, r);
    let root = match written {
        Written::Distance => distance,
        Written::Squared => {
            let q = f.g.un(UnOp::Square, from);
            f.less(q, r * r)
        }
        Written::Cubed => {
            let q = f.g.un(UnOp::Square, distance);
            f.g.mul(q, distance)
        }
    };
    f.part(root, c.map(|v| v - r), c.map(|v| v + r), 4.0 / 3.0 * std::f64::consts::PI * r.powi(3), c, Some([r * r / 5.0, r * r / 5.0, r * r / 5.0, 0.0, 0.0, 0.0]))
}

fn rod(c: V3, axis: V3, r: f64, len: f64, exact: bool) -> Part {
    let mut f = Field::new();
    let at = frame(axis);
    let (a, u, v) = (f.along(at[0], c), f.along(at[1], c), f.along(at[2], c));
    let side = f.length(&[u, v]);
    let (side, ends) = (f.less(side, r), f.within(a, 0.5 * len));
    let root = if exact { f.g.bin(ink_core::graph::BinOp::Emax, side, ends) } else { f.all(&[side, ends]) };
    let reach: V3 = std::array::from_fn(|k| 0.5 * len * at[0][k].abs() + r * (1.0 - at[0][k] * at[0][k]).max(0.0).sqrt());
    f.part(root, v3::sub(c, reach), v3::add(c, reach), std::f64::consts::PI * r * r * len, c, Some(in_frame(at, [len * len / 12.0, r * r / 4.0, r * r / 4.0])))
}

fn plate_with_hole(c: V3, half: V3, r: f64, hole: [f64; 2], cubed: bool) -> Part {
    let mut f = Field::new();
    let mut faces: Vec<NodeId> = (0..3)
        .map(|k| {
            let d = f.less(f.x[k], c[k]);
            f.within(d, half[k])
        })
        .collect();
    let (u, v) = (f.less(f.x[0], c[0] + hole[0]), f.less(f.x[1], c[1] + hole[1]));
    let from = f.length(&[u, v]);
    let r_ = f.g.constant(r);
    let mut bore = f.g.sub(r_, from);
    if cubed {
        let q = f.g.un(UnOp::Square, bore);
        bore = f.g.mul(q, bore);
    }
    faces.push(bore);
    let root = f.all(&faces);
    let (plate, bore) = (8.0 * half[0] * half[1] * half[2], std::f64::consts::PI * r * r * 2.0 * half[2]);
    let (volume, at) = (plate - bore, [hole[0], hole[1], 0.0]);
    let centroid: V3 = at.map(|v| -bore * v / volume);
    let (of_plate, of_bore) = (half.map(|h| h * h / 3.0), [r * r / 4.0, r * r / 4.0, half[2] * half[2] / 3.0]);
    let spread = PAIRS.map(|(i, j)| {
        let own = |m: V3| if i == j { m[i] } else { 0.0 };
        (plate * own(of_plate) - bore * (own(of_bore) + at[i] * at[j])) / volume - centroid[i] * centroid[j]
    });
    f.part(root, v3::sub(c, half), v3::add(c, half), volume, v3::add(c, centroid), Some(spread))
}

fn torus(c: V3, major: f64, minor: f64) -> Part {
    let mut f = Field::new();
    let d: Vec<NodeId> = (0..3).map(|k| f.less(f.x[k], c[k])).collect();
    let ring = f.length(&[d[0], d[1]]);
    let ring = f.less(ring, major);
    let from = f.length(&[ring, d[2]]);
    let root = f.less(from, minor);
    let reach = [major + minor, major + minor, minor];
    let across = major * major / 2.0 + 3.0 * minor * minor / 8.0;
    f.part(root, v3::sub(c, reach), v3::add(c, reach), 2.0 * std::f64::consts::PI.powi(2) * major * minor * minor, c, Some([across, across, minor * minor / 4.0, 0.0, 0.0, 0.0]))
}

fn block(c: V3, half: V3, at: [V3; 3]) -> Part {
    let mut f = Field::new();
    let faces: Vec<NodeId> = (0..3)
        .map(|k| {
            let d = f.along(at[k], c);
            f.within(d, half[k])
        })
        .collect();
    let root = f.all(&faces);
    let reach: V3 = std::array::from_fn(|k| (0..3).map(|q| half[q] * at[q][k].abs()).sum());
    f.part(root, v3::sub(c, reach), v3::add(c, reach), 8.0 * half[0] * half[1] * half[2], c, Some(in_frame(at, half.map(|h| h * h / 3.0))))
}

fn rounded_block(c: V3, half: V3, r: f64) -> Part {
    let mut f = Field::new();
    let q: Vec<NodeId> = (0..3)
        .map(|k| {
            let d = f.less(f.x[k], c[k]);
            f.within(d, half[k])
        })
        .collect();
    let zero = f.g.constant(0.0);
    let past: Vec<NodeId> = q.iter().map(|&n| f.g.max(n, zero)).collect();
    let (outside, inside) = (f.length(&past), f.all(&q));
    let inside = f.g.min(inside, zero);
    let sum = f.g.add(outside, inside);
    let root = f.less(sum, r);
    let (a, b, d, pi) = (half[0], half[1], half[2], std::f64::consts::PI);
    let volume = 8.0 * a * b * d + 8.0 * r * (a * b + b * d + d * a) + 2.0 * pi * r * r * (a + b + d) + 4.0 / 3.0 * pi * r.powi(3);
    let reach = half.map(|h| h + r);
    f.part(root, v3::sub(c, reach), v3::add(c, reach), volume, c, None)
}

fn corner(c: V3, len: f64) -> Part {
    let mut f = Field::new();
    let mut faces: Vec<NodeId> = (0..3)
        .map(|k| {
            let d = f.less(f.x[k], c[k]);
            f.g.neg(d)
        })
        .collect();
    let third = 1.0 / 3f64.sqrt();
    let across = f.along([third; 3], c);
    faces.push(f.less(across, len * third));
    let root = f.all(&faces);
    let spread = [3.0, 3.0, 3.0, -1.0, -1.0, -1.0].map(|v| v * len * len / 80.0);
    f.part(root, c, c.map(|v| v + len), len.powi(3) / 6.0, c.map(|v| v + 0.25 * len), Some(spread))
}

fn off(p: &Part, h: f64) -> (f64, f64, f64) {
    let (ctx, s) = (Ctx::new(0.0, Vec::new()), h / K as f64);
    let lo: [i64; 3] = std::array::from_fn(|k| (p.lo[k] / h).floor() as i64 - 1);
    let hi: [i64; 3] = std::array::from_fn(|k| (p.hi[k] / h).ceil() as i64 + 1);
    let (mut volume, mut first, mut second) = (0.0, [0.0; 3], [0.0; 6]);
    let mut add = |v: f64, c: V3, cov: &Cov| {
        volume += v;
        (0..3).for_each(|k| first[k] += v * c[k]);
        for (q, (i, j)) in PAIRS.into_iter().enumerate() {
            second[q] += v * (c[i] * c[j] + cov[q]);
        }
    };
    for i in 0..(hi[0] - lo[0]) * (hi[1] - lo[1]) * (hi[2] - lo[2]) {
        let at = [lo[0] + i % (hi[0] - lo[0]), lo[1] + i / (hi[0] - lo[0]) % (hi[1] - lo[1]), lo[2] + i / ((hi[0] - lo[0]) * (hi[1] - lo[1]))];
        let r = eval_interval(&p.tape, &ctx, std::array::from_fn(|a| interval::I::new(at[a] as f64 * h, (at[a] + 1) as f64 * h)), None);
        if r.lo > 0.0 {
            continue;
        }
        if r.hi < 0.0 {
            add(h * h * h, at.map(|v| (v as f64 + 0.5) * h), &[h * h / 12.0, h * h / 12.0, h * h / 12.0, 0.0, 0.0, 0.0]);
            continue;
        }
        let pts: Vec<V3> = (0..K * K * K).map(|i| std::array::from_fn(|a| at[a] as f64 * h + ([i % K, (i / K) % K, i / (K * K)][a] as f64 + 0.5) * s)).collect();
        for (q, (o, d, cov)) in pts.iter().zip(occupied_parts(&p.tape, &ctx, &pts, h)) {
            assert!(o == 0.0 || o == 1.0 || o > WHOLE && o < 1.0 - WHOLE, "the sample at {q:?} of cells of {h} is {o:e} full");
            add(o * s * s * s, v3::add(*q, d), &cov);
        }
    }
    let c = first.map(|v| v / volume);
    let spread = p.spread.map_or(0.0, |want| {
        let most = want[..3].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        (0..6).map(|q| (second[q] / volume - c[PAIRS[q].0] * c[PAIRS[q].1] - want[q]).abs()).fold(0.0, f64::max) / most
    });
    (volume / p.volume - 1.0, v3::norm(v3::sub(c, p.centroid)) / h, spread)
}

fn places(n: usize) -> Vec<V3> {
    let mut state = crate::cells::xorshift(0x9E37_79B9_7F4A_7C15);
    let mut next = move || (state() >> 11) as f64 / (1u64 << 53) as f64;
    (0..n).map(|_| [next(), next(), next()]).collect()
}

#[test]
fn a_curved_parts_samples_hold_its_material_where_it_lies() {
    type Make = Box<dyn Fn(V3) -> Part>;
    let tilted = [0.36, 0.48, 0.8];
    let parts: Vec<(&str, f64, Make)> = vec![
        ("a ball of radius 3.07", 0.01, Box::new(|o| ball(v3::add([5.0; 3], o), 3.07, Written::Distance))),
        ("a ball of radius 1.03", 1.0, Box::new(|o| ball(v3::add([3.0; 3], o), 1.03, Written::Distance))),
        ("a ball of radius 1.03, the square of its distance", 1.0, Box::new(|o| ball(v3::add([3.0; 3], o), 1.03, Written::Squared))),
        ("a ball of radius 3.07, the cube of its distance", 0.01, Box::new(|o| ball(v3::add([5.0; 3], o), 3.07, Written::Cubed))),
        ("a rod of radius 1.03 along x", 1.0, Box::new(|o| rod(v3::add([7.0, 3.0, 3.0], o), [1.0, 0.0, 0.0], 1.03, 10.0, false))),
        ("a rod of radius 1.03 along x, the distance to it", 1.0, Box::new(|o| rod(v3::add([7.0, 3.0, 3.0], o), [1.0, 0.0, 0.0], 1.03, 10.0, true))),
        ("a rod of radius 1.5 across the cells", 1.0, Box::new(move |o| rod(v3::add([6.0; 3], o), tilted, 1.5, 6.0, false))),
        ("a rod of radius 1.5 across the cells, the distance to it", 1.0, Box::new(move |o| rod(v3::add([6.0; 3], o), tilted, 1.5, 6.0, true))),
        ("a torus", 1.0, Box::new(|o| torus(v3::add([6.0, 6.0, 3.0], o), 3.0, 1.0))),
        ("a plate with a hole of radius 1.5", 1.0, Box::new(|o| plate_with_hole(v3::add([6.0, 5.0, 2.0], o), [4.0, 3.0, 1.0], 1.5, [0.7, -0.3], false))),
        ("a plate with a hole of radius 0.6", 1.0, Box::new(|o| plate_with_hole(v3::add([6.0, 5.0, 2.0], o), [4.0, 3.0, 1.0], 0.6, [0.7, -0.3], false))),
        ("a block with edges of radius 0.8", 1.0, Box::new(|o| rounded_block(v3::add([5.0; 3], o), [2.0, 1.5, 1.0], 0.8))),
    ];
    for (name, loose, make) in &parts {
        for (h, at, bound) in [(1.0, 2, 1e-3), (0.5, 3, 1e-4), (0.25, 1, 2.5e-5)] {
            for o in places(at) {
                let (volume, centroid, spread) = off(&make(o.map(|v| v * h)), h);
                assert!(
                    volume.abs() < loose * bound && centroid < 2.0 * loose * bound && spread < 2.0 * loose * bound,
                    "{name} on {h} mm cells, at {o:?} of one: volume {volume:e}, centroid {centroid:e}, second moments {spread:e}"
                );
            }
        }
    }
}

#[test]
fn flat_faces_are_counted_exactly() {
    let half = [2.0, 1.5, 1.0];
    let about_z = |c: f64, s: f64| [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]];
    type Make = Box<dyn Fn(V3) -> Part>;
    let parts: Vec<(&str, f64, Make)> = vec![
        ("a box on the axes", 1e-11, Box::new(move |o| block(v3::add([5.0; 3], o), half, about_z(1.0, 0.0)))),
        ("a box turned 30 degrees about z", 1e-5, Box::new(move |o| block(v3::add([5.0; 3], o), half, about_z(0.75f64.sqrt(), 0.5)))),
        ("a box turned by a slope of a half about z", 1e-5, Box::new(move |o| block(v3::add([5.0; 3], o), half, about_z(0.8f64.sqrt(), 0.2f64.sqrt())))),
        ("a box turned freely", 1e-5, Box::new(move |o| block(v3::add([5.0; 3], o), half, frame([0.3, -0.5, 0.81])))),
        ("a cube's corner", 1e-5, Box::new(|o| corner(v3::add([2.0; 3], o), 3.3))),
    ];
    for (name, bound, make) in &parts {
        for h in [1.0, 0.5, 0.25] {
            for o in places(3) {
                let (volume, centroid, spread) = off(&make(o.map(|v| v * h)), h);
                assert!(
                    volume.abs() < *bound && centroid < 10.0 * bound && spread < 10.0 * bound,
                    "{name} on {h} mm cells, at {o:?} of one: volume {volume:e}, centroid {centroid:e}, second moments {spread:e}"
                );
            }
        }
    }
}

#[test]
fn one_planes_part_is_the_polytopes() {
    let s = 0.125;
    let mut planes: Vec<[f64; 4]> = places(600)
        .chunks(2)
        .map(|p| {
            let n = v3::direction(p[0].map(|v| v - 0.5)).expect("a normal");
            [(p[1][0] - 0.5) * 2.0 * s, n[0], n[1], n[2]]
        })
        .collect();
    for i in 0..27 {
        let n = [i % 3, (i / 3) % 3, i / 9].map(|v| v as f64 - 1.0);
        if n == [0.0; 3] {
            continue;
        }
        let reach = 0.5 * s * (n[0].abs() + n[1].abs() + n[2].abs());
        planes.extend([-1.0, -0.5, 0.0, 0.5, 1.0, 1.5].map(|k| [k * reach, n[0], n[1], n[2]]));
    }
    for g in &planes {
        let (own, polytope) = (plane_part(g, None, s), planes_part(None, &[*g], s));
        let apart = (own.0 - polytope.0).abs().max(v3::norm(v3::sub(own.1, polytope.1)) / s).max((0..6).map(|k| (own.2[k] - polytope.2[k]).abs()).fold(0.0, f64::max) / (s * s));
        assert!(apart < 1e-12, "{g:?}: {own:?} against {polytope:?}");
    }
}

/// A cube's part is the sum of its eight halves' however near a plane lies to a face or an edge: the surface it is
/// summed over closes. One that did not gave a rounded pocket's corner a middle 9 mm outside a 0.25 mm sample, a
/// cell of negative stiffness, and a solve that stopped after a step (a finned cover, on 2 mm cells and on 4 mm).
#[test]
fn a_part_a_plane_grazes_is_the_sum_of_its_halves() {
    let s = 0.25;
    let mut sets: Vec<Vec<[f64; 4]>> = vec![vec![[0.12499997916667945, -1.6666671474304251e-7, 0.9999999999999861, 0.0], [-0.024999999999995637, 0.0, 0.0, 1.0]]];
    let slopes = [0.0, 1e-8, 1e-7, 3e-7, 1e-6, 1e-4, 1.0];
    for tilt in slopes {
        for turned in slopes {
            for in_by in [0.0, 3e-9, 1e-8, 1e-6, 0.3] {
                for way in [1.0, -1.0] {
                    let n = v3::direction([tilt, way, turned]).expect("a normal");
                    let grazing = [s * (0.5 - in_by), n[0], n[1], n[2]];
                    sets.push(vec![grazing]);
                    sets.push(vec![grazing, [-0.03, 0.0, 0.0, 1.0]]);
                    sets.push(vec![grazing, [-0.03, 0.0, 0.0, 1.0], [0.0, -n[0], -n[1], n[2]]]);
                    sets.push(vec![grazing, [-grazing[0], -n[0], -n[1], -n[2]]]);
                }
            }
        }
    }
    for planes in &sets {
        let (v, m1, _) = hold::within(planes, s);
        let (mut sum, mut sum1) = (0.0, [0.0; 3]);
        for k in 0..8 {
            let at: V3 = std::array::from_fn(|a| if k >> a & 1 == 1 { 0.25 * s } else { -0.25 * s });
            let moved: Vec<[f64; 4]> = planes.iter().map(|g| [plane_at(g, at), g[1], g[2], g[3]]).collect();
            let (v, m1, _) = hold::within(&moved, 0.5 * s);
            sum += v;
            sum1 = std::array::from_fn(|a| sum1[a] + m1[a] + v * at[a]);
        }
        // A part under a billionth of the cube is none, of it and of each half.
        let (cube, tie) = (s * s * s, 1e-8);
        assert!((v - sum).abs() < tie * cube && v3::norm(v3::sub(m1, sum1)) < tie * cube * s, "{planes:?}: {v:e} {m1:?} against {sum:e} {sum1:?}");
        let (share, c, [xx, yy, zz, xy, yz, xz]) = planes_part(None, planes, s);
        if share <= WHOLE {
            continue;
        }
        let det = xx * (yy * zz - yz * yz) - xy * (xy * zz - yz * xz) + xz * (xy * yz - yy * xz);
        let (o, whole) = (1e-6, s * s / 12.0);
        assert!(c.iter().all(|c| c.abs() <= (0.5 + o) * s), "{planes:?}: {share:e} of it about {c:?}");
        assert!(
            [xx, yy, zz].iter().all(|v| (-o * whole..=(3.0 + o) * whole).contains(v)) && det >= -o * whole.powi(3),
            "{planes:?}: {share:e} of it spread {:?}",
            [xx, yy, zz, xy, yz, xz]
        );
    }
}

/// Where two flat faces meet in a sample its share is exact: read by 8 points a side, 0.141 for 0.155 beside a slit's
/// mouth, it was told as a layer left out, and no claim on the part was decided.
#[test]
fn two_faces_meeting_in_a_sample_are_counted_exactly() {
    let s = 0.031375885009765646;
    let (p, q) = ([20.0021266937256, 0.0, 5.004453659057621], [19.995, 0.0, 4.998]);
    let (share, c, _) = two_plane_occupancy(&[p[2] - 5.0, 0.0, 0.0, 1.0], p, &[q[0] - 20.0, 1.0, 0.0, 0.0], q, s);
    let (x, z) = (0.5 - (p[0] - 20.0) / s, 0.5 - (p[2] - 5.0) / s);
    assert!((share - x * z).abs() < 1e-12 && (c[0] - 0.5 * (x - 1.0) * s).abs() < 1e-12, "{share} against {} about {c:?}", x * z);
}

/// A bend's material where the flat faces leave none lies at the face it bends from, not about the sample's middle.
#[test]
fn a_bend_past_a_grazing_plane_lies_at_the_face() {
    let (s, cube) = (0.25, 0.25f64.powi(3));
    let (share, c, cov) = bent_from((1e-11 * cube, [1e-10 * cube; 3], [-1e-9 * cube; 6]), (0.02 * cube, [0.0, -0.0101 * cube * s, 0.0], [0.0; 6]), s);
    assert!((share - 0.02).abs() < 1e-9 && c[1] == -0.5 * s && c[0].abs() <= 0.5 * s && cov == [0.0; 6], "{share} {c:?} {cov:?}");
}

#[test]
fn a_faces_bend_is_its_curvature() {
    let (s, r) = (0.125, 1.03);
    let read_at = |field: &dyn Fn(V3) -> (f64, V3), c: V3| -> Vec<[f64; 4]> {
        (0..16)
            .map(|q| {
                let (v, n) = field(v3::add(c, read_offset(q, s)));
                [v, n[0], n[1], n[2]]
            })
            .collect()
    };
    let ball = |x: V3| (v3::norm(x) - r, v3::direction(x).expect("off the centre"));
    let rod = |x: V3| ((x[1] * x[1] + x[2] * x[2]).sqrt() - r, v3::direction([0.0, x[1], x[2]]).expect("off the axis"));
    let out = v3::direction([0.3, -0.5, 0.81]).expect("a way out");
    for t in [0.03, -0.02] {
        let c = v3::scale(out, r + t);
        let own = |read: &[[f64; 4]], n: V3, t: f64| bend(&[t, n[0], n[1], n[2]], [0.0; 3], t, read, u16::MAX, s).expect("a bend");
        let b = own(&read_at(&ball, c), out, t);
        assert!((b.k[0] * r - 1.0).abs() < 0.01 && (b.k[1] * r - 1.0).abs() < 0.01 && b.k[2].abs() * r < 0.01, "a ball's, {t} out: {b:?}");
        assert!((b.ks - s / r).abs() < 0.01 * s / r && b.rough <= b.ks * b.ks && v3::norm(v3::add(b.touch, v3::scale(out, t))) < 1e-12, "a ball's, {t} out: {b:?}");
        let from = (c[1] * c[1] + c[2] * c[2]).sqrt();
        let (n, t) = (v3::direction([0.0, c[1], c[2]]).expect("off the axis"), from - r);
        let b = own(&read_at(&rod, c), n, t);
        let (mean, round) = (0.5 * (b.k[0] + b.k[1]), (0.25 * (b.k[0] - b.k[1]).powi(2) + b.k[2] * b.k[2]).sqrt());
        assert!(((mean + round) * r - 1.0).abs() < 0.01 && (mean - round).abs() * r < 0.01, "a rod's, {t} out: {b:?}");
    }
    let (angles, at) = ([0.5f64, 1.0, 2.0, 4.0, 6.0, 7.0, 8.0, 10.0, 15.0, 20.0, 30.0, 45.0, 60.0, 90.0], places(3 * 14 * 40));
    let mut corners = 0;
    for (k, o) in at.chunks(3).enumerate() {
        let turn = angles[k % angles.len()].to_radians();
        let first = v3::direction(o[0].map(|v| v - 0.5)).expect("a normal");
        let Some(about) = v3::direction(v3::cross(first, o[1].map(|v| v - 0.5))) else { continue };
        let second = v3::add(v3::scale(first, turn.cos()), v3::scale(v3::cross(about, first), turn.sin()));
        let (on, hollow) = (o[2].map(|v| (v - 0.5) * 0.8 * s), k % 2 == 1);
        let corner = |x: V3| {
            let (a, b) = (v3::dot(first, v3::sub(x, on)), v3::dot(second, v3::sub(x, on)));
            if (a >= b) != hollow { (a, first) } else { (b, second) }
        };
        let read = read_at(&corner, [0.0; 3]);
        if read.iter().all(|r| r[1..] == read[0][1..]) {
            continue;
        }
        corners += 1;
        let (value, n) = corner([0.0; 3]);
        let b = bend(&[value, n[0], n[1], n[2]], [0.0; 3], value, &read, u16::MAX, s);
        assert!(!b.is_some_and(|b| b.even()), "a corner of {} degrees, {first:?} and {second:?} through {on:?}: {b:?}", angles[k % angles.len()]);
    }
    assert!(corners > 400, "{corners} corners read");
    assert!(bend(&[0.0, 0.0, 0.0, 1.0], [0.0; 3], 0.0, &read_at(&ball, v3::scale(out, r)), 0b0101_0101, s).is_none());
}

#[test]
fn junction_samples_whose_faces_do_not_fit_fall_back_to_one_plane() {
    let ctx = Ctx::new(0.0, Vec::new());
    let truth = |tape: &Tape, c: V3, s: f64| -> f64 {
        const N: usize = 6;
        let pts: Vec<V3> = (0..N * N * N)
            .map(|k| {
                let i = [k % N, (k / N) % N, k / (N * N)];
                std::array::from_fn(|a| c[a] + (((i[a] as f64 + 0.5) / N as f64) - 0.5) * s)
            })
            .collect();
        let mut v = Vec::new();
        eval_points(tape, &ctx, &pts, &mut v);
        v.iter().filter(|x| **x <= 0.0).count() as f64 / (N * N * N) as f64
    };
    let shift = [0.21, 0.07, 0.13];

    let mut f = Field::new();
    let p: [NodeId; 3] = std::array::from_fn(|k| f.less(f.x[k], shift[k]));
    let sp_r = f.length(&p);
    let sp_raw = f.less(sp_r, 1.1);
    let k1000 = f.g.constant(1000.0);
    let sp = f.g.mul(k1000, sp_raw);
    let bc = [1.2, 0.2, 0.1];
    let bx_faces: Vec<NodeId> = (0..3)
        .map(|k| {
            let d = f.less(p[k], bc[k]);
            f.within(d, 0.8)
        })
        .collect();
    let bx_raw = f.all(&bx_faces);
    let k3 = f.g.constant(3.0);
    let bx = f.g.mul(k3, bx_raw);
    let root = f.g.min(sp, bx);
    let tape = Tape::new(&f.g, root);
    let pt = [0.875, -0.625, 0.875];
    let got = occupied_parts(&tape, &ctx, &[pt], 1.0)[0].0;
    let t = truth(&tape, pt, 0.25);
    assert!((got - t).abs() < 0.2, "steep sphere+box junction: got {got}, truth {t}");

    let rot_coords = |f: &mut Field, extra_shift: V3| -> [NodeId; 3] {
        let (a, b) = (27f64.to_radians(), 13f64.to_radians());
        let (ca, sa, cb, sb) = (a.cos(), a.sin(), b.cos(), b.sin());
        let q: [NodeId; 3] = std::array::from_fn(|k| f.less(f.x[k], shift[k] + extra_shift[k]));
        let lin = |f: &mut Field, c0: f64, n0: NodeId, c1: f64, n1: NodeId| {
            let k0 = f.g.constant(c0);
            let k1 = f.g.constant(c1);
            let t0 = f.g.mul(k0, n0);
            let t1 = f.g.mul(k1, n1);
            f.g.add(t0, t1)
        };
        let r1 = [q[0], lin(f, cb, q[1], sb, q[2]), lin(f, -sb, q[1], cb, q[2])];
        [lin(f, ca, r1[0], sa, r1[1]), lin(f, -sa, r1[0], ca, r1[1]), r1[2]]
    };

    let mut f = Field::new();
    let u = rot_coords(&mut f, [0.0; 3]);
    let box_faces: Vec<NodeId> = (0..3).map(|k| f.within(u[k], 1.0)).collect();
    let bx = f.all(&box_faces);
    let u0m1 = f.less(u[0], 1.0);
    let sp_r = f.length(&[u0m1, u[1], u[2]]);
    let sp = f.less(sp_r, 0.6);
    let neg_sp = f.g.neg(sp);
    let pocket = f.g.max(bx, neg_sp);
    let cyl_r = f.length(&[u[1], u[2]]);
    let cyl_r = f.less(cyl_r, 0.25);
    let cyl_len = f.within(u0m1, 1.5);
    let pin = f.g.max(cyl_r, cyl_len);
    let root = f.g.min(pocket, pin);
    let tape = Tape::new(&f.g, root);
    let pts: Vec<V3> = (0..8 * 8 * 8).map(|k| [((k % 8) as f64 + 0.5) * 0.25, (((k / 8) % 8) as f64 - 3.5) * 0.25, ((k / 64) as f64 - 3.5) * 0.25]).collect();
    let got = occupied_parts(&tape, &ctx, &pts, 1.0);
    for (&pt, &(v, ..)) in pts.iter().zip(&got) {
        if v > 0.0 && v < 1.0 {
            let t = truth(&tape, pt, 0.25);
            assert!((v - t).abs() < 0.25, "pin-through-pocket at {pt:?}: got {v}, truth {t}");
        }
    }

    let mut f = Field::new();
    let u = rot_coords(&mut f, [0.0685, 0.1455, 0.2065]);
    let box_faces: Vec<NodeId> = (0..3).map(|k| f.within(u[k], 1.0)).collect();
    let bx = f.all(&box_faces);
    let sp_c = [f.less(u[0], 1.0), f.less(u[1], 1.0), f.less(u[2], 0.3)];
    let sp_r = f.length(&sp_c);
    let sp = f.less(sp_r, 0.7);
    let root = f.g.min(bx, sp);
    let tape = Tape::new(&f.g, root);
    let pts: Vec<V3> = (0..8 * 8 * 8).map(|k| [0.5 + ((k % 8) as f64 + 0.5) * 0.125, 0.5 + (((k / 8) % 8) as f64 + 0.5) * 0.125, 0.5 + ((k / 64) as f64 + 0.5) * 0.125]).collect();
    let got = occupied_parts(&tape, &ctx, &pts, 0.5);
    for (&pt, &(v, ..)) in pts.iter().zip(&got) {
        if v > 0.0 && v < 1.0 {
            let t = truth(&tape, pt, 0.125);
            assert!((v - t).abs() < 0.25, "ball-on-box-edge at {pt:?}: got {v}, truth {t}");
        }
    }
}

#[test]
fn bent_from_rejects_impossible_off_diagonal_spread() {
    let s = 0.25;
    let cube = s * s * s;
    let v = 0.25 * cube;
    let flat = (v, [0.0; 3], [0.02 * v * s * s, 0.02 * v * s * s, 0.02 * v * s * s, 0.0, 0.0, 0.0]);
    let bad_bent = (0.01 * cube, [0.0; 3], [0.0, 0.0, 0.0, 0.05 * v * s * s, 0.0, 0.0]);
    let got = bent_from(flat, bad_bent, s);
    let [xx, yy, zz, xy, yz, xz] = got.2;
    assert!((got.0 - 0.26).abs() < 1e-12, "volume kept: {got:?}");
    assert!(xy * xy <= xx * yy && yz * yz <= yy * zz && xz * xz <= xx * zz, "valid correlation: {got:?}");
    assert!(xy.abs() < 1e-12, "fell back to flat spread: {got:?}");
}

#[test]
fn flush_union_off_grid_is_solid_while_a_real_slit_stays_partial() {
    let ctx = Ctx::new(0.0, vec![]);
    for (angle, gap, want_solid) in [(0.0f64, 0.0, true), (25.0, 0.0, true), (0.0, 0.01, false), (25.0, 0.01, false)] {
        let mut f = Field::new();
        let (x, y, z) = (f.g.var(Var::X), f.g.var(Var::Y), f.g.var(Var::Z));
        let (c, s) = (angle.to_radians().cos(), angle.to_radians().sin());
        let (kc, ks) = (f.g.constant(c), f.g.constant(s));
        let (cx, sy) = (f.g.mul(kc, x), f.g.mul(ks, y));
        let (sx, cy) = (f.g.mul(ks, x), f.g.mul(kc, y));
        let u = [f.g.add(cx, sy), f.g.sub(cy, sx), z];
        let neg_u0 = f.g.neg(u[0]);
        let a_x = f.less(u[0], 0.0);
        let a_lo = f.less(neg_u0, 2.0);
        let b_x = f.less(neg_u0, -gap);
        let b_hi = f.less(u[0], 2.0 + gap);
        let yz = [f.within(u[1], 2.0), f.within(u[2], 2.0)];
        let left = f.all(&[a_x, a_lo, yz[0], yz[1]]);
        let right = f.all(&[b_x, b_hi, yz[0], yz[1]]);
        let root = f.g.min(left, right);
        let tape = Tape::new(&f.g, root);
        let got = occupied_parts(&tape, &ctx, &[[0.03, 0.0, 0.0]], 0.73);
        if want_solid {
            assert_eq!(got[0].0, 1.0, "angle={angle} gap={gap}: flush seam must be solid, got {}", got[0].0);
        } else {
            assert!(got[0].0 < 1.0, "angle={angle} gap={gap}: real slit must stay partial, got {}", got[0].0);
        }
    }
}
