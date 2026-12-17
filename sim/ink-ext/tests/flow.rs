//! The flow package through the language: pipe flow against Hagen-Poiseuille, inlets,
//! named walls' forces, turbulence, conjugate heat, refined levels.
// test: gpu

use ink_ext as ink;
use std::path::Path;

/// This area: what the tests load is found from it.
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/..");

fn load_with_std(src: &str) -> Result<ink::lang::Doc, ink::InkError> {
    ink::load_str(&format!("(import \"std\")\n{src}"), "test", Path::new(ROOT))
}

/// Oil (Reynolds ~0.01) through a 2 mm radius pipe, driven by 20 Pa: the
/// flow against the pressure gradient midway between the ports, and the
/// centreline speed, as Hagen-Poiseuille gives them for that gradient
/// (relative errors).
fn pipe_flow_errors(res: f64) -> (f64, f64) {
    let src = "(param inlet-pressure 0Pa) (def pipe (max (- (len2 y z) 2) (- (abs x) 4)))
(flow p (shape pipe) (fluid oil) (inlet in (region (+ x 3.5)) (pressure inlet-pressure)) (outlet out (region (- 3.5 x))))";
    let mut d = load_with_std(src).unwrap();
    // Set the drive after loading: the solver must take the pressure of this run.
    let ctx = d.ctx(&[("inlet-pressure".into(), 2e-5.into())], 0.0).unwrap();
    let s = ink::flow::run(&mut d, &ctx, "p", Some(res)).unwrap();
    let r = &s.report;
    assert!(r.converged, "{r:?}");
    let (q_in, q_out) = (r.ports[0].2, r.ports[1].2);
    assert!((q_in + q_out).abs() < 1e-3 * q_in, "mass: {q_in} in, {q_out} out");
    // The fluid is symmetric about the axis: probe the cells nearest it.
    let cell = |x: f64| [x, 0.0, 0.0].iter().zip(&s.origin).map(|(v, o)| ((v - o) / s.h) as usize).collect::<Vec<_>>();
    let at = |c: &[usize]| ink::grid::index([c[0], c[1], c[2]], s.dims);
    let (a, b) = (cell(-1.5), cell(1.5));
    let xa = s.origin[0] + (a[0] as f64 + 0.5) * s.h;
    let xb = s.origin[0] + (b[0] as f64 + 0.5) * s.h;
    let grad = (s.pressure[at(&a)] - s.pressure[at(&b)]) / (xb - xa); // MPa/mm
    let mu = 0.1e-6; // N s/mm^2
    let q = std::f64::consts::PI * 16.0 * grad / (8.0 * mu);
    // The speed at the cell nearest the axis, against the parabola there.
    let c = cell(0.0);
    let r2: f64 = (1..3).map(|k| (s.origin[k] + (c[k] as f64 + 0.5) * s.h).powi(2)).sum();
    let u = 2.0 * q / (std::f64::consts::PI * 4.0) * (1.0 - r2 / 4.0);
    (q_in / q - 1.0, s.velocity[at(&c)][0] / u - 1.0)
}

#[test]
fn creeping_pipe_flow_converges_at_second_order() {
    // The no-slip wall sits at the field's zero, between grid points: the
    // flow converges at second order in the cell size (a wall at the grid's
    // faces, as a Brinkman layer, was first order: +31% at 6 cells per
    // radius, +21% at 8). On the lattice: -2.5% at 4 cells per radius,
    // -0.8% at 8 (the 1% density spread's compressibility is half of it).
    let (coarse, cu) = pipe_flow_errors(0.5);
    let (fine, fu) = pipe_flow_errors(0.25);
    eprintln!("flow error {coarse:+.4} at 4 cells per radius, {fine:+.4} at 8; centreline {cu:+.4} {fu:+.4}");
    assert!(fine.abs() < 0.01, "flow {fine:+.4} off Poiseuille at 8 cells per radius");
    assert!(coarse.abs() > 3.0 * fine.abs(), "order below 1.6: {coarse:+.4} at h, {fine:+.4} at h / 2");
    assert!(fu.abs() < 0.02, "centreline speed {fu:+.4}");
}

#[test]
fn flow_across_the_grid_is_not_smeared() {
    // Water through an r = 2 bore at 45 degrees to the grid, 0.5 mm cells
    // (cell Reynolds number near 3.5): developed flow has u.grad u = 0, so
    // the flow midway is Hagen-Poiseuille's for its pressure gradient. The
    // MAC solver's first-order upwinding smeared it across the grid lines
    // like extra viscosity: -20.2% (limited, -3.2%). The lattice: -3.7%,
    // the wall's error at 4 cells per radius near tau 1/2 (tau 0.51), with no smearing; the bound was 5%. (At
    // 0.1 Pa the cell Reynolds number read 2.8 only from spurious speeds at
    // the ports' edges; it is 1.15. The ports' staircase corners, reached
    // only along diagonals, were walls: at 45 degrees most of each port's
    // edge, which passed a fifth of the flow it now does at 0.3 Pa.)
    let src = "(def s (* (sqrt 0.5) (+ x y)))
(def pipe (max (- (len2 (* (sqrt 0.5) (- x y)) z) 2) (- (abs s) 8)))
(flow p (shape pipe) (fluid water) (inlet in (region (+ s 7)) (pressure 0.08Pa)) (outlet out (region (- 7 s))))";
    let s = flow_of(src, 0.5).unwrap();
    let r = &s.report;
    assert!(r.converged, "{r:?}");
    let q = r.ports[0].2;
    // The pressure gradient between the cells nearest s = -2 and s = 2 on the axis.
    let at = |p: [f64; 3]| {
        let c: Vec<usize> = (0..3).map(|a| ((p[a] - s.origin[a]) / s.h) as usize).collect();
        let x: Vec<f64> = (0..3).map(|a| s.origin[a] + (c[a] as f64 + 0.5) * s.h).collect();
        (s.pressure[ink::grid::index([c[0], c[1], c[2]], s.dims)], std::f64::consts::FRAC_1_SQRT_2 * (x[0] + x[1]))
    };
    let r2 = std::f64::consts::SQRT_2;
    let (pa, sa) = at([-r2, -r2, 0.0]);
    let (pb, sb) = at([r2, r2, 0.0]);
    let grad = (pa - pb) / (sb - sa);
    let hp = std::f64::consts::PI * 16.0 * grad / (8.0 * 1e-9);
    eprintln!("flow {q:.3} against Hagen-Poiseuille's {hp:.3} ({:+.4}), cell Reynolds number {:.2}, {} steps", q / hp - 1.0, r.reynolds, r.steps);
    assert!(r.reynolds > 2.0, "cell Reynolds number {}", r.reynolds);
    assert!((q / hp - 1.0).abs() < 0.06, "flow {q} against {hp}");
}

/// The flow named `p` in `src`, solved at cell size `res`.
fn flow_of(src: &str, res: f64) -> Result<ink::flow::Solution, ink::InkError> {
    run_with_std(src, "p", res)
}

fn run_with_std(src: &str, name: &str, res: f64) -> Result<ink::flow::Solution, ink::InkError> {
    let mut d = load_with_std(src).unwrap();
    let ctx = d.ctx(&[], 0.0).unwrap();
    ink::flow::run(&mut d, &ctx, name, Some(res))
}

/// A flow of `q` mm^3/s from a flow-rate inlet through a bore of radius `r`
/// along x, 2 `half` long, its field scaled by `scale`, plus `more` (more
/// fluid, as a field: 1e9 for none), and the flow clauses `extra`; the ports
/// are the bore's first and last 2 cells.
fn bore_src(fluid: &str, r: f64, half: f64, q: f64, res: f64, scale: f64, more: &str, extra: &str) -> String {
    let e = half - 2.0 * res;
    format!(
        "(flow p (shape (min (* {scale} (max (- (len2 y z) {r}) (- (abs x) {half}))) {more})) (fluid {fluid}) {extra}
  (inlet in (region (max (+ x {e}) (- (abs y) {r}))) (flow-rate {q}mm3/s)) (outlet out (region (max (- {e} x) (- (abs y) {r})))))"
    )
}

/// The flow into the fluid at port `k` (mm^3/s).
fn flow_in(s: &ink::flow::Solution, k: usize) -> f64 {
    s.report.ports[k].2
}

#[test]
fn a_speed_inlet_holds_its_mean_speed_through_each_section() {
    // Water through a bore 5 mm across (20 cells) at 0.2 m/s, Reynolds
    // 1000: the inlet's flow is its speed times its section's area, to
    // 0.10% (RTX 3090; held at the speed itself, the nodes by the wall,
    // their diagonal links cut, took in 4.1% less).
    let lam = "(flow p (shape (max (- (len2 y z) 2.5) (- (abs x) 10))) (fluid water)
  (inlet in (region (max (+ x 9.5) (- (abs y) 2.5))) (speed 0.2m/s))
  (outlet out (region (max (- 9.5 x) (- (abs y) 2.5)))))";
    let s = flow_of(lam, 0.25).unwrap();
    assert!(s.failure().is_none(), "{:?}", s.failure());
    let area = s.report.sections[0].unwrap().0;
    let off = flow_in(&s, 0) / (200.0 * area) - 1.0;
    eprintln!("bore at 0.2 m/s: inlet flow {:.2} mm^3/s, {off:+.4} off speed x area", flow_in(&s, 0));
    assert!(off.abs() < 0.005, "inlet flow {off:+.4} off speed x area");
    // One port, a ball, feeding two bores 3 mm across at +-60 degrees to x:
    // each of its sections takes in along its own direction, so each bore
    // gets half (along one direction for both, the other bore's section,
    // at 120 degrees to it, would let fluid out). At 0.5 m/s each bore is at
    // Reynolds 1500, laminar by its own number though the port's two
    // together are 3000: its inflow is uniform and the flow settles steady.
    // At 0.9 m/s (2700 each) each brings turbulence in.
    let vee = |v: &str, steps: &str| {
        format!(
            "(def b1 (max (- (len2 (- (* 0.5 y) (* 0.8660254 x)) z) 1.5) (- (abs (- (+ (* 0.5 x) (* 0.8660254 y)) 7)) 7)))
(def b2 (max (- (len2 (+ (* 0.5 y) (* 0.8660254 x)) z) 1.5) (- (abs (- (- (* 0.5 x) (* 0.8660254 y)) 7)) 7)))
(flow p (shape (min b1 b2)) (fluid water) {steps}
  (inlet in (region (- (len3 x y z) 4)) (speed {v}))
  (outlet o1 (region (- 13 (+ (* 0.5 x) (* 0.8660254 y)))))
  (outlet o2 (region (- 13 (- (* 0.5 x) (* 0.8660254 y))))))"
        )
    };
    let s = flow_of(&vee("0.5m/s", ""), 0.25).unwrap();
    assert!(s.failure().is_none(), "{:?}", s.failure());
    let (q, o1, o2) = (flow_in(&s, 0), -flow_in(&s, 1), -flow_in(&s, 2));
    let most = 2.0 * 500.0 * s.report.sections[0].unwrap().0;
    let re = s.report.port_reynolds[0].unwrap();
    eprintln!("two bores at 0.5 m/s: Reynolds {re:.0}, {:?}; in {q:.1} mm^3/s (at most {most:.1}), out {o1:.1} and {o2:.1}", s.report.regime);
    assert!(q > 0.97 * most && q <= 1.005 * most, "in {q} of {most}");
    assert!((o1 / o2 - 1.0).abs() < 0.05, "out {o1} and {o2}");
    assert!(re > 1400.0 && re < 1600.0 && s.report.regime == ink::flow::Regime::Steady, "Reynolds {re}, {:?}", s.report.regime);
    let s = flow_of(&vee("0.9m/s", "(steps 20000)"), 0.25).unwrap();
    let re = s.report.port_reynolds[0].unwrap();
    eprintln!("two bores at 0.9 m/s: Reynolds {re:.0}, {:?}", s.report.regime);
    assert!(re > 2300.0 && s.report.regime != ink::flow::Regime::Steady, "Reynolds {re}, {:?}", s.report.regime);
    // A speed is an inlet's: an outlet is refused it; and a port inside the
    // passage, its section closing on itself, has no direction.
    let bad = lam.replace("(outlet out (region (max (- 9.5 x) (- (abs y) 2.5))))", "(outlet out (region (max (- 9.5 x) (- (abs y) 2.5))) (speed 1mm/s))");
    let e = load_with_std(&bad).err().expect("refused");
    assert!(e.message.contains("outlet"), "{e:?}");
    let inside = "(flow p (shape (max (- (len2 y z) 2.5) (- (abs x) 10))) (fluid water)
  (inlet in (region (- (len3 x y z) 1)) (speed 0.2m/s))
  (outlet out (region (max (- 9.5 x) (- (abs y) 2.5)))))";
    let e = flow_of(inside, 0.25).err().expect("refused");
    assert!(e.message.contains("closes on itself"), "{e:?}");
}

#[test]
fn a_speed_inlet_past_transition_brings_turbulence_in() {
    // The bore 5 mm across (40 cells) at 1.06 m/s, Reynolds 5300: past
    // transition the inlet brings in developed pipe flow and its eddies
    // (ink-lbm's turbulent inflow), so the flow does not settle steady; its
    // flow is still its speed times its section's area, to 0.04% (the
    // fluctuations' flux rescaled each step; RTX 3090).
    let src = "(flow p (shape (max (- (len2 y z) 2.5) (- (abs x) 20))) (fluid water) (steps 40000)
  (inlet in (region (max (+ x 19.75) (- (abs y) 2.5))) (speed 1.06m/s))
  (outlet out (region (max (- 19.75 x) (- (abs y) 2.5)))))";
    let s = flow_of(src, 0.125).unwrap();
    assert!(s.failure().is_none(), "{:?}", s.failure());
    assert!(s.report.regime != ink::flow::Regime::Steady, "{:?}", s.report.regime);
    let area = s.report.sections[0].unwrap().0;
    let off = flow_in(&s, 0) / (1060.0 * area) - 1.0;
    eprintln!("bore at 1.06 m/s: Reynolds {:.0}, inlet flow {off:+.4} off speed x area", s.report.port_reynolds[0].unwrap());
    assert!(s.report.port_reynolds[0].unwrap() > 2300.0);
    assert!(off.abs() < 0.005, "inlet flow {off:+.4} off speed x area");
}

#[test]
fn a_flow_rate_inlet_delivers_its_flow_from_the_first_step() {
    // Each link from a flow-rate inlet's region brings back what left and a
    // share of its flow: measured as the mass crossing its edge, it
    // delivers exactly its flow at every step, up to the change of its
    // edge's density from one step to the next, so exactly at the first
    // (its share as it comes up, the same for every drive) and over time,
    // alone or beside another through the fluid they share (a T: a bore
    // along x fed at its left end and by a branch along y). Steady, the
    // outlet takes it all: the ports' flows, measured on the lattice's
    // links, balance. (A source spread over the region's cells, its
    // pressure measured, delivered the same mass but its pressure read 50%
    // high.)
    let s = flow_of(&bore_src("oil", 2.0, 8.0, 2000.0, 0.5, 1.0, "1e9", ""), 0.5).unwrap();
    assert!(s.report.converged && (s.report.ports[0].2 - 2000.0).abs() < 1e-6 * 2000.0, "delivers {}", s.report.ports[0].2);
    let tee = |steps: &str| {
        format!(
            "(def main (max (- (len2 y z) 2) (- (abs x) 8)))
(def branch (max (- (len2 x z) 1.5) (- y 8) (neg y)))
(flow p (shape (min main branch)) (fluid oil) {steps}
  (inlet a (region (+ x 7)) (flow-rate 2000mm3/s)) (inlet b (region (- 7 y)) (flow-rate 500mm3/s))
  (outlet out (region (- 7 x))))"
        )
    };
    for steps in ["(steps 1)", ""] {
        let s = flow_of(&tee(steps), 0.5).unwrap();
        let q: Vec<f64> = s.report.ports.iter().map(|p| p.2).collect();
        eprintln!("T {steps}: {q:?} at {} steps", s.report.steps);
        // at the first step each its share of its flow, the same share
        let share = q[0] / 2000.0;
        assert!(share > 0.0 && (q[1] - 500.0 * share).abs() < 1e-6 * q[0], "deliver {q:?}");
        if steps.is_empty() {
            assert!((share - 1.0).abs() < 1e-6, "deliver {q:?}");
            assert!(s.failure().is_none(), "{:?}", s.failure());
            assert!((q[2] + 2500.0).abs() < 1e-4 * 2500.0, "out {q:?}");
        }
    }
}

#[test]
fn the_force_on_each_named_piece_of_the_wall_is_its_own() {
    // Two blocks in a duct: the force on all the walls (force_on_solid_n) is
    // the duct's and the blocks' together, and a body's drag was not to be
    // had apart from the tunnel's (the Ahmed body's 75 N under the tunnel's
    // 4458). Each name on the path deciding a wall gets its own: `a`, `b`
    // (in a's wake: less), `blocks` both, the duct the rest; and a single
    // face, named, its pressure: the outlet at 200 Pa pushes a's upstream
    // face (36 mm^2) downstream with 7.2 mN, which the lattice's deviations
    // leave out and the reference pressure's push restores.
    let src = "(def duct (max (- (abs (max (abs y) (abs z))) 10) (- (abs x) 40)))
(def a (max (tag front (- -13 x)) (- x -7) (- (abs y) 3) (- (abs z) 3)))
(def b (max (- (abs (- x 15)) 2) (- (abs y) 2) (- (abs z) 2)))
(def blocks (min a b))
(flow p (shape (max duct (neg blocks))) (fluid water)
  (inlet in (region (+ x 38)) (speed 20mm/s)) (outlet out (region (- 38 x)) (pressure 200Pa)))";
    let s = flow_of(src, 1.0).unwrap();
    let r = &s.report;
    let f = |k: &str| r.pieces.iter().find(|p| p.0 == k).unwrap_or_else(|| panic!("no piece {k}: {:?}", r.pieces)).1;
    let near = |u: [f64; 3], v: [f64; 3], tol: f64| (0..3).all(|i| (u[i] - v[i]).abs() <= tol);
    let (a, b, blocks, duct, front) = (f("a"), f("b"), f("blocks"), f("duct"), f("front"));
    eprintln!("whole {:?}; duct {duct:?}, a {a:?}, b {b:?}, blocks {blocks:?}, a's front {front:?}", r.force);
    let tol = 1e-6 * r.force[0].abs().max(front[0].abs());
    assert!(r.converged && near(blocks, [a[0] + b[0], a[1] + b[1], a[2] + b[2]], tol), "blocks {blocks:?} against a {a:?} + b {b:?}");
    assert!(near(r.force, [duct[0] + blocks[0], duct[1] + blocks[1], duct[2] + blocks[2]], tol), "{:?} against duct {duct:?} + blocks {blocks:?}", r.force);
    assert!(a[0] > b[0] && b[0] > 0.0, "drag a {} b {}", a[0], b[0]);
    assert!((front[0] / 7.2e-3 - 1.0).abs() < 0.1, "a's front {} N", front[0]); // The Ahmed body's tunnel, empty: its floor met the box the flow's
    // field is clipped to, whose side decided the field there, so the floor
    // took no name (8753 of its 31,018 wall nodes at 30 mm cells; its
    // pieces summed 4728 N up, the whole 3.9 N down). Every wall is the
    // tunnel's.
    let src = "(def tunnel (emax (slab-x -853 2597) (slab-y -1200 1200) (slab-z 0 1600)))
(flow p (shape tunnel) (fluid air) (steps 20)
  (inlet in (region (- x -800)) (speed 60m/s)) (outlet out (region (- 2544 x))))";
    let r = flow_of(src, 30.0).unwrap().report;
    let tunnel = r.pieces.iter().find(|p| p.0 == "tunnel").unwrap().1;
    assert!((0..3).all(|a| (tunnel[a] - r.force[a]).abs() <= 1e-6 * r.force[a].abs().max(1.0)), "tunnel {tunnel:?}, all {:?}", r.force);
}

#[test]
fn a_tunnel_with_free_slip_faces_is_a_free_stream() {
    // A block in a wind tunnel past transition (Reynolds 37 000 on its
    // section). Its box faces were walls, whatever its shape: the tunnel's
    // air came in as developed duct flow (6.5 m/s mid-section, 3.3 by a
    // wall, for 5) and its walls took 0.135 N beside the block's 0.079.
    // Given free-slip faces, the box-shaped air reaches them (its own walls
    // there are the faces'), it comes in uniform and quiet, as into a
    // tunnel's test section, and every wall left is the block's.
    let src = |faces: &str| {
        format!(
            "(def air (max (- (abs (- x 200)) 200) (- (abs y) 50) (- (abs (- z 50)) 50)))
(def block (max (- (abs (- x 150)) 20) (- (abs y) 20) (- (abs (- z 50)) 20)))
(flow p (shape (max air (neg block))) (fluid air) (steps 2000) {faces}
  (inlet in (region (- x 20)) (speed 5m/s)) (outlet out (region (- 380 x))))"
        )
    };
    let at = |s: &ink::flow::Solution, p: [f64; 3]| {
        let c = std::array::from_fn(|a| ((p[a] - s.origin[a]) / s.h).floor() as usize);
        s.velocity[ink::grid::index(c, s.dims)][0]
    };
    for faces in ["(faces (y slip) (z slip))", ""] {
        let s = flow_of(&src(faces), 10.0).unwrap();
        let (mid, side, floor) = (at(&s, [25.0, 0.0, 55.0]), at(&s, [25.0, 45.0, 55.0]), at(&s, [25.0, 0.0, 5.0]));
        let block = s.report.pieces.iter().find(|p| p.0 == "block").unwrap().1;
        eprintln!("{faces}: inlet {mid:.0} mid-section, {side:.0} by a side, {floor:.0} by the floor mm/s; force {:?}, the block's {block:?}", s.report.force);
        if faces.is_empty() {
            assert!(side < 0.8 * mid && s.report.force[0] > 1.5 * block[0], "walled: {side} by a side of {mid}");
        } else {
            assert!((side / mid - 1.0).abs() < 0.03 && (floor / mid - 1.0).abs() < 0.03, "inlet {mid} {side} {floor}");
            assert!((0..3).all(|a| (s.report.force[a] - block[a]).abs() < 1e-9), "force {:?}, the block's {block:?}", s.report.force);
        }
    } // The Ahmed body's tunnel, empty, on 20 mm cells: its bounds (an outer
    // box) were 10.7 mm out from its side, past half a cell, so the field
    // read there was solid and its wall stayed (319 N on it). Every wall is
    // a face: no force.
    let tunnel = "(flow p (shape (emax (slab-x -853 2597) (slab-y -1200 1200) (slab-z 0 1600))) (fluid air) (steps 40)
  (inlet in (region (- x -800)) (speed 60m/s)) (outlet out (region (- 2544 x))) (faces (y slip) (z slip)))";
    let s = flow_of(tunnel, 20.0).unwrap();
    assert!(s.report.force.iter().all(|f| *f == 0.0) && s.report.pieces.is_empty(), "{:?} {:?}", s.report.force, s.report.pieces);
    // a wall moves in its own plane: one moving across itself is refused
    let e = flow_of(&src("(faces (-z (moving 0 0 1m/s)))"), 10.0).err().expect("refused");
    assert!(e.message.contains("moves across itself"), "{e:?}");
}

#[test]
fn a_retime_while_the_drives_come_up_starts_them_where_its_means_were() {
    // A block filling much of a small tunnel: its own pressure differences
    // pass the lattice's at lattice speed 0.05, so it is retimed at its first
    // check, from the means of the interval its inlet came up over (half its
    // speed). Its inlet, back at full speed at once, met them as an
    // impulsive start half as large, which retimed it again (to 0.0215) and
    // diverged the Ahmed tunnel on 20 mm cells. Now its drives start again
    // where the means were and come up: retimed once (to 0.03).
    let src = "(def air (max (- (abs (- x 300)) 300) (- (abs y) 60) (- (abs (- z 60)) 60)))
(def block (max (- (abs (- x 200)) 30) (- (abs y) 40) (- (abs (- z 50)) 45)))
(flow p (shape (max air (neg block))) (fluid air) (steps 4000)
  (inlet in (region (- x 20)) (speed 30m/s)) (outlet out (region (- 580 x))) (faces (+z slip)))";
    let r = flow_of(src, 10.0).unwrap().report;
    eprintln!("block in a tunnel: {} retimes, lattice speed {:.4}", r.retimes, r.u_lb);
    assert!(r.retimes == 1 && r.u_lb > 0.025, "{} retimes, lattice speed {}", r.retimes, r.u_lb);
}

#[test]
fn a_flow_rate_inlet_settles_to_hagen_poiseuille() {
    // Oil, 2000 mm^3/s through an r = 2 bore (Reynolds 5.6): it settles in
    // under 3,000 lattice steps (a second on a GPU). (On the MAC grid, a
    // controller that rescaled the pressure once the flow had settled, at
    // most 5x a time, took 3650 steps on benchmark 27's bore.)
    let s = flow_of(&bore_src("oil", 2.0, 8.0, 2000.0, 0.5, 1.0, "1e9", ""), 0.5).unwrap();
    let r = &s.report;
    assert!(s.failure().is_none(), "{:?}", s.failure());
    assert!(r.steps <= 5000, "{} steps", r.steps);
    // Hagen-Poiseuille over the 14 mm between the ports' edges, 8 mu L Q /
    // (pi r^4) (mu = 0.1 Pa s): 445.6 Pa. Ports meet the flow at their
    // edges, each at one pressure across it, the flow passing on as if the
    // bore went on: 467.9 Pa at 4 cells per radius (tau 0.55), +5.0%
    // (Radeon 8060S, the cumulant on D3Q27; 462.8, +3.9%, under the D3Q19
    // collision before); at 8, 482.8 for the 477.5 of its 15 mm between
    // edges, +1.1%. The
    // wall's error near tau 1/2: a
    // two-relaxation-time collision read 444.6 and 445.1, its walls exact
    // at any viscosity, and diverged in water; the bound was 1%. (Ports
    // held as reservoirs on the MAC grid added Sampson's entry and exit
    // loss, 3 mu Q / r^3: 520.6 Pa in all, 515 solved; a flow-rate inlet
    // that spread its flow evenly over its edge read 6% and 10% high.)
    let mu = 0.1e-6;
    // (MPa, as the ports' pressures are)
    let hp = 8.0 * mu * 14.0 * 2000.0 / (std::f64::consts::PI * 16.0);
    // Reynolds 4 Q / (pi D nu), nu = 0.1 / 880 m^2/s.
    let re = 4.0 * 2000.0 / (std::f64::consts::PI * 4.0 * (0.1 / 880.0 * 1e6));
    eprintln!("{} steps; inlet {:.1} Pa against {:.1}; Reynolds {:?} against {re:.2}", r.steps, r.ports[0].1 * 1e6, hp * 1e6, r.port_reynolds);
    assert!((r.ports[0].1 / hp - 1.0).abs() < 0.06, "inlet {} MPa against {hp}", r.ports[0].1);
    assert!((r.port_reynolds[0].unwrap() / re - 1.0).abs() < 0.05, "Reynolds {:?} against {re}", r.port_reynolds);
}

#[test]
fn a_slow_flow_beside_a_fast_one_settles_as_it_would_alone() {
    // Two separate oil bores, r = 6 and r = 1: the wide one's pressure
    // drop is 1/1300 of the narrow one's. Judged against the narrow one, it
    // was taken as steady at 100 steps, and the narrow bore's flow moved the
    // wide one's speed by 3%. Each body is judged on its own: the wide
    // bore's answer does not depend on its neighbour's flow, but for the
    // lattice they share, whose time step the narrow one sets: the walls'
    // and the ports' bounce-back sit where the time step puts them (tau
    // 0.52 or 0.56 here), 0.02% in speed and
    // 7.4% in the wide bore's 1.2 Pa between these two (Radeon 8060S, the
    // cumulant on D3Q27; 0.08% and 5.8% under the D3Q19 collision). (With a
    // two-relaxation-time collision, its walls exact at any viscosity,
    // 0.1% and 0.03%, the bounds 0.3% and 0.1%. An outlet that took each
    // link's population from the node itself, missing the flow's change
    // along its edge, read 2.6% in speed.)
    let wide_centre = |qn: f64| {
        let s = flow_of(
            &format!(
                "(flow p (shape (min (max (- (len2 (- y 10) z) 6) (- (abs x) 4)) (max (- (len2 (+ y 10) z) 1) (- (abs x) 4)))) (fluid oil)
  (inlet in (region (max (+ x 3) (- 2 y))) (flow-rate 1000mm3/s)) (outlet out (region (max (- 3 x) (- 2 y))))
  (inlet in-n (region (max (+ x 3) (+ y 2))) (flow-rate {qn}mm3/s)) (outlet out-n (region (max (- 3 x) (+ y 2)))))"
            ),
            0.5,
        )
        .unwrap();
        assert!(s.report.converged, "{:?}", s.report);
        let c: Vec<usize> = [0.0, 10.0, 0.0].iter().zip(&s.origin).map(|(v, o)| ((v - o) / s.h) as usize).collect();
        (s.velocity[ink::grid::index([c[0], c[1], c[2]], s.dims)][0], s.report.ports[0].1, s.report.steps)
    };
    let (a, b) = (wide_centre(1000.0), wide_centre(100.0));
    eprintln!("wide bore: centre {} mm/s, inlet {} Pa ({} steps) beside 1000 mm^3/s; {} mm/s, {} Pa ({} steps) beside 100", a.0, a.1 * 1e6, a.2, b.0, b.1 * 1e6, b.2);
    assert!((a.0 / b.0 - 1.0).abs() < 2e-3, "centre speed {} against {}", a.0, b.0);
    assert!((a.1 / b.1 - 1.0).abs() < 0.08, "inlet {} MPa against {}", a.1, b.1);
}

#[test]
fn a_flow_rate_inlet_sealed_off_from_the_outlets_is_refused() {
    // Two bores that do not meet: no pressure delivers the inlet's flow.
    // Joined by a third, they solve.
    let (a, b) = ("(max (- (len2 y z) 2) (- (abs x) 8))", "(max (- (len2 y z) 2) (- (abs (- x 20)) 8))");
    let ports = "(inlet in (region (+ x 7)) (flow-rate 100mm3/s)) (outlet out (region (- 27 x)))";
    let e = flow_of(&format!("(flow p (shape (min {a} {b})) (fluid oil) (steps 1) {ports})"), 0.5).err().expect("refused");
    assert!(e.message.contains("no fluid connects it"), "{e:?}");
    let joined = format!("(flow p (shape (min {a} {b} (max (- (len2 y z) 2) (- (abs (- x 10)) 4)))) (fluid oil) {ports})");
    let s = flow_of(&joined, 0.5).unwrap();
    assert!((s.report.ports[0].2 - 100.0).abs() < 1e-6 * 100.0, "delivers {}", s.report.ports[0].2);
    // An outlet whose region holds the inlet's cells too is refused, not
    // left to take them.
    let e = flow_of(&format!("(flow p (shape {a}) (fluid oil) (inlet in (region (+ x 7)) (flow-rate 100mm3/s)) (outlet out (region (- x 7))))"), 0.5).err().expect("refused");
    assert!(e.message.contains("overlap"), "{e:?}");
}

#[test]
fn a_turbulent_flow_is_solved_and_an_unsettled_or_quiet_one_decides_nothing() {
    // Air at a mean 4 m/s through a 20 mm bore: Reynolds 5300, turbulent.
    // It is solved (it was stopped at Reynolds 2300 before a step, when the
    // solver was laminar), its port Reynolds numbers reported. Given 300
    // steps it is still starting: the answer stands with a warning, and
    // nothing reads it as a field (no claim is decided on it).
    let q = 4000.0 * std::f64::consts::PI * 100.0;
    let src = |scale: f64, more: &str, steps: usize| bore_src("air", 10.0, 20.0, q, 2.0, scale, more, &format!("(steps {steps})"));
    let run = |scale: f64, more: &str, steps: usize| flow_of(&src(scale, more, steps), 2.0).unwrap();
    let s = run(1.0, "1e9", 300);
    assert!(s.failure().is_none(), "{:?}", s.failure());
    assert_eq!(s.report.steps, 300);
    let why = s.unsettled().expect("not settled in 300 steps");
    assert!(why.contains("not steady") && why.contains("(steps n)"), "{why}");
    // (its number per unit of the flow it measured, here coming up)
    let re = 4000.0 * 20.0 / (1.81e-5 / 1.204 * 1e6);
    let per_flow = |s: &ink::flow::Solution| s.report.port_reynolds[0].unwrap() / s.report.ports[0].2;
    let got = per_flow(&s) * q;
    eprintln!("Reynolds {got:.0} against {re:.0}: {why}");
    assert!((got / re - 1.0).abs() < 0.05, "Reynolds {got} against {re}");
    let e = ink::load_str(&format!("(import \"std\")\n{}\n(def u (study-field p speed))", src(1.0, "1e9", 300)), "test", Path::new(ROOT)).err().expect("refused");
    assert!(e.message.contains("not steady"), "{e:?}");
    // Given its steps it settles steady (ports bring fluid in quiet, and a
    // laminar branch holds; steady, the subgrid model adds nothing): past
    // transition that answer decides nothing either, and its heat is not
    // solved. (It read 7.459 Pa, steady, with no warning.)
    let s = flow_of(&bore_src("air", 10.0, 20.0, q, 2.0, 1.0, "1e9", ""), 2.0).unwrap();
    assert_eq!(s.report.regime, ink::flow::Regime::Steady);
    let why = s.quiet_past_transition().expect("steady past transition");
    assert!(s.failure().is_none() && s.undecided().is_some() && why.contains("transition"), "{why}");
    let e = ink::load_str(&format!("(import \"std\")\n{}\n(def u (study-field p pressure))", bore_src("air", 10.0, 20.0, q, 2.0, 1.0, "1e9", "")), "test", Path::new(ROOT))
        .err()
        .expect("refused");
    assert!(e.message.contains("transition"), "{e:?}");
    let heat = "(heat (solid (- (len2 y z) 12)) (k 100W/m/K) (source s (power 1W) (region (- (len2 y z) 11))))";
    let h = flow_of(&bore_src("air", 10.0, 20.0, q, 2.0, 1.0, "1e9", heat), 2.0).unwrap();
    assert!(h.failure().is_some_and(|f| f.contains("heat") && f.contains("transition")) && h.report.heat.is_none(), "{:?}", h.failure());
    // The number is geometric: a field scaled by 0.01 has the same walls,
    // and a sealed bore beside it, no port's flow, changes nothing (one
    // step: the inlet delivers its share of its flow exactly at the first).
    let got = per_flow(&run(1.0, "1e9", 1));
    for (scale, more) in [(0.01, "1e9"), (1.0, "(max (- (len2 (- y 30) z) 10) (- (abs x) 20))")] {
        let r = per_flow(&run(scale, more, 1));
        assert!((r / got - 1.0).abs() < 1e-6, "Reynolds {r} against {got} (scale {scale}, {more})");
    }
}

#[test]
fn a_section_that_closes_on_itself_gives_no_reynolds_number() {
    // Spherical ports inside an air bore: each port's section surrounds it,
    // and its oriented area cancels. Its Reynolds number is unknown (it read
    // 0, and a rest floor built on that area took the flow as steady at 100
    // steps while its centre speed fell from 4052 to 1721 mm/s); the solve
    // runs without the turbulence stop and is judged steady as any other.
    let s = flow_of(
        "(flow p (shape (max (- (len2 y z) 4) (- (abs x) 9))) (fluid air) (steps 150)
  (inlet in (region (- (len3 (+ x 5) y z) 1.5)) (flow-rate 2000mm3/s)) (outlet out (region (- (len3 (- x 5) y z) 1.5))))",
        0.5,
    )
    .unwrap();
    assert!(s.report.port_reynolds.iter().all(|r| r.is_none()), "{:?}", s.report.port_reynolds);
    assert_eq!(s.report.steps, 150);
    assert!(!s.report.converged, "taken as steady: {:?}", s.report.ports);
}

#[test]
fn each_body_of_fluid_is_judged_steady_on_its_own() {
    // (Each connected body is judged on its own, however slow beside
    // another: `a_slow_flow_beside_a_fast_one_settles_as_it_would_alone`,
    // and ink-lbm's regressions.)
    // A very viscous flow (10 000 Pa s, 1 Pa across an r = 3 bore) is slow
    // but driven: it settles to oil's flow (0.1 Pa s) times 1e-5, as creeping
    // flow does, where a floor of sqrt(2 dp / rho) took it as at rest at 100
    // steps, 20% short.
    let bore = |mu: &str| {
        let s = flow_of(
            &format!(
                "(flow p (shape (max (- (len2 y z) 3) (- (abs x) 4))) (fluid (viscosity {mu}Pa*s) (density 880kg/m3))
  (inlet in (region (+ x 3.5)) (pressure 1Pa)) (outlet out (region (- 3.5 x))))"
            ),
            0.5,
        )
        .unwrap();
        assert!(s.report.converged, "{mu} Pa s: {:?}", s.report);
        s.report.ports[0].2
    };
    let (thick, oil) = (bore("10000"), bore("0.1"));
    assert!((thick / oil / 1e-5 - 1.0).abs() < 0.01, "{thick} mm^3/s at 10 000 Pa s, {oil} at 0.1");
    // Fluid at rest (both ports at 1 Pa) is steady at once (the first
    // check), not 20 000 steps of noise.
    let s =
        flow_of("(flow p (shape (max (- (len2 y z) 2) (- (abs x) 8))) (fluid oil) (inlet in (region (+ x 7)) (pressure 1Pa)) (outlet out (region (- 7 x)) (pressure 1Pa)))", 0.5)
            .unwrap();
    assert!(s.report.converged && s.report.steps == s.report.interval, "{} steps", s.report.steps);
}

#[test]
fn conjugate_heat_conserves_energy() {
    // Water through a channel in an aluminium block with a 5 W source: at
    // steady state the flow carries the 5 W away, and the outlet warms by
    // P / (rho cp Q). At 20 Pa, Reynolds about 480 through 3 cells per
    // radius (tau 0.5025). The balance is the energy equation's own terms:
    // what the outlets' edges pass out closes on the sources to the solve's
    // tolerance (fluid comes in at the inlet temperature; the ports' cells
    // are outside and conduct nothing). (Counted from the faces into the
    // outlets, at the fluid cells' temperatures, it read 5.144 W and the
    // outlet 26.065 C, where the outlets passed out 5.000 W at 26.035 C:
    // within the 3% the test asked; RTX 3090.)
    let src = "(def channel (max (- (len2 y z) 1.5) (- (abs x) 5)))
(def block (box 8 6 5))
(flow cool (shape channel) (fluid water)
  (inlet in (region (+ x 4.5)) (pressure 20Pa))
  (outlet out (region (- 4.5 x)))
  (heat (solid (subtract block channel)) (material aluminum-6061) (inlet-temperature 25degC)
        (source chip (power 5W) (region (max (- (abs x) 2) (- (abs y) 2) (- 2 z))))))";
    let s = run_with_std(src, "cool", 0.5).unwrap();
    assert!(s.failure().is_none(), "failed solve: {:?}", s.failure());
    let h = s.report.heat.as_ref().unwrap();
    eprintln!("carried out {} W of 5; outlet {} C", h.power_out, h.outlet_temperature);
    assert!((h.power_out - 5.0).abs() < 1e-6 * 5.0, "carried out {} of 5 W", h.power_out);
    let q = -s.report.ports[1].2;
    let water = ink::materials::lookup("water").unwrap();
    let rho = water["density"].as_f64().unwrap() * 1e6; // g/mm3 -> kg/m3
    let capacity = water["capacity"].as_f64().unwrap();
    let rise = h.power_out / (rho * capacity * q * 1e-9);
    assert!((h.outlet_temperature - 25.0 - rise).abs() < 1e-3 * rise, "outlet {} vs {}", h.outlet_temperature, 25.0 + rise);
    assert!(h.max_solid.0 > h.outlet_temperature, "the chip must run hotter than the water");
}

#[test]
fn a_port_between_two_bodies_passes_them_no_heat() {
    // A 24 x 3 x 4 mm channel (1 mm cells) cut in two by a port one cell
    // thick at 10 Pa between its ends at 20 and 0 Pa: two bodies of fluid,
    // 51.6 mm^3/s leaving the upstream one into the port, 46.6 coming into
    // the downstream one from it. A 5 W aluminium plate heats the upstream
    // passage only; fluid comes in at 25 C, so the downstream passage stays
    // at 25 C, and the upstream one's outlets carry the 5 W. The heat took
    // the port's cells as fluid and netted each one's flows into one
    // source (-5.0 mm^3/s): the two passages joined through them, nothing
    // came in at 25 C downstream, and it read 30.7 to 64.6 C, its solve
    // "converged". Now each edge node's flow, in its body and with its
    // sign, is the heat's: fluid comes in at the inlet temperature on every
    // edge where it comes in (RTX 3090). And a port's cells stay out of the
    // heat whatever the solid's field says: a solid field that also holds
    // the port's cells made them conducting solid again, joining the
    // passages (the first downstream slice 25.58 to 26.64 C, no failure).
    for solid in ["plate", "(min plate (max channel (- (abs (- x 11.5)) 0.51)))"] {
        let src = format!(
            "(def channel (max (- (abs (- x 12)) 12) (- (abs (- y 1.5)) 1.5) (- (abs (- z 2)) 2)))
(def plate (max (- (abs (- x 5)) 5) (- (abs (- y 3.5)) 0.5) (- (abs (- z 2)) 2)))
(flow shared (shape channel) (fluid (viscosity 0.1Pa*s) (density 1000kg/m3) (conductivity 0.6W/m/K) (capacity 4186J/kg/K))
  (inlet left (region (- x 1)) (pressure 20Pa))
  (outlet right (region (- 23 x)))
  (outlet middle (region (- (abs (- x 11.5)) 0.51)) (pressure 10Pa))
  (heat (solid {solid}) (k 167W/m/K) (inlet-temperature 25degC)
    (source chip (power 5W) (region (- x 6)))))"
        );
        let s = run_with_std(&src, "shared", 1.0).unwrap();
        assert!(s.failure().is_none(), "failed solve: {:?}", s.failure());
        let t = s.temperature.as_ref().unwrap();
        let h = s.report.heat.as_ref().unwrap();
        // the downstream passage's cells (x past the port, 12)
        let down: Vec<f64> =
            (0..t.len()).filter(|&l| s.origin[0] + (ink::grid::ijk(l, s.dims)[0] as f64 + 0.5) * s.h > 12.0 && s.velocity[l][0].is_finite()).map(|l| t[l]).collect();
        let (lo, hi) = down.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(*v), b.max(*v)));
        eprintln!("solid {solid}: ports {:?}; downstream {lo} to {hi} C; carried out {} W of 5", s.report.ports, h.power_out);
        assert!(!down.is_empty() && lo > 25.0 - 1e-6 && hi < 25.0 + 1e-6, "solid {solid}: downstream {lo} to {hi} C");
        assert!((h.power_out - 5.0).abs() < 1e-6 * 5.0, "solid {solid}: carried out {} of 5 W", h.power_out);
    }
}

/// A dead-end pocket at one pressure beside a driven channel: nothing
/// drives a flow through the pocket, so its steady flow is none, and the
/// flow is steady as soon as the channel is (2520 steps, as for the channel
/// alone). Judged against its own motion, the lattice's noise, the pocket
/// read changes of 1e-3 and held the check open until the noise happened to
/// dip: 21 600 or 39 240 steps by how rounding fell, and once past the run
/// (a different kernel's rounding left a heated pocket's flow unsteady).
#[test]
fn a_still_pocket_does_not_hold_a_flow_unsteady() {
    let channel = "(fn block (cx cy cz hx hy hz)
  (max (- (abs (- x cx)) hx) (- (abs (- y cy)) hy) (- (abs (- z cz)) hz)))
(def channel (block 12.2 3.2 3.2 12.2 3.2 3.2))
(def pocket (block 17.2 13.2 3.2 3.2 3.2 3.2))";
    let steps = |shape: &str, dead: &str| {
        let src = format!(
            "(import \"std\")\n{channel}\n(flow f (shape {shape}) (fluid (viscosity 0.1Pa*s) (density 1000kg/m3))
  (inlet in (region (- x 1.8)) (pressure 20Pa)) (outlet out (region (- 22.8 x))) {dead} (res 1))"
        );
        let mut d = ink::load_str(&src, "test", Path::new(ROOT)).unwrap();
        let ctx = d.ctx(&[], 0.0).unwrap();
        let s = ink::flow::run(&mut d, &ctx, "f", Some(1.0)).unwrap();
        assert!(s.report.regime == ink::flow::Regime::Steady, "{shape}: {:?}", s.report.regime);
        s.report.steps
    };
    let alone = steps("channel", "");
    let with = steps("(min channel pocket)", "(outlet dead (region (max (- x 15.8) (- 9 y))) (pressure 20Pa))");
    eprintln!("steady in {alone} steps alone, {with} beside a still pocket");
    assert!(with as f64 <= 1.5 * alone as f64, "{with} steps beside a still pocket, {alone} alone");
}

/// Ghia, Ghia and Shin (1982), Table I: u / U on the vertical line through
/// the cavity's centre at height y / L, for Re 100 and 1000 (the stations
/// between the walls).
const GHIA: [(f64, f64, f64); 15] = [
    (0.9766, 0.84123, 0.65928),
    (0.9688, 0.78871, 0.57492),
    (0.9609, 0.73722, 0.51117),
    (0.9531, 0.68717, 0.46604),
    (0.8516, 0.23151, 0.33304),
    (0.7344, 0.00332, 0.18719),
    (0.6172, -0.13641, 0.05702),
    (0.5000, -0.20581, -0.06080),
    (0.4531, -0.21090, -0.10648),
    (0.2813, -0.15662, -0.27805),
    (0.1719, -0.10150, -0.38289),
    (0.1016, -0.06434, -0.29730),
    (0.0703, -0.04775, -0.22220),
    (0.0625, -0.04192, -0.20196),
    (0.0547, -0.03717, -0.18109),
];

/// The lid-driven cavity as a closed flow: a square 100 mm a side, its
/// lid (+y) moving at 100 mm/s, periodic across, no port (held at its
/// mass, `Lbm::hold_mass`): the largest difference from Ghia's u on the
/// vertical centreline at Reynolds `re`, over the lid's speed.
fn closed_cavity_error(re: f64) -> f64 {
    let mu = 100.0 * 100.0 / re * 1e-3; // Pa s: U L rho / Re
    let src = format!(
        "(def cavity (max (- (abs (- x 50)) 50) (- (abs (- y 50)) 50)))
(flow lid (shape (max cavity (- (abs z) 1.5625)))
  (fluid (viscosity {mu}Pa*s) (density 1000kg/m3))
  (faces (+y (moving 100mm/s 0 0)) (z (periodic 3.125)))
  (res 1.5625))"
    );
    let mut d = ink::load_str(&src, "test", Path::new(ROOT)).unwrap();
    let ctx = d.ctx(&[], 0.0).unwrap();
    let s = ink::flow::run(&mut d, &ctx, "lid", None).unwrap();
    let r = &s.report;
    assert!(r.regime == ink::flow::Regime::Steady && s.failure().is_none(), "Re {re}: {:?} {:?}", r.regime, s.failure());
    assert!(r.mass_change.abs() < 5e-5, "Re {re}: a closed cavity's mass changed by {:e}", r.mass_change);
    // u / U on x = 50 (between the columns either side), on each row of
    // fluid, and at the walls
    let [nx, ny, _] = s.dims;
    let cx = (50.0 - s.origin[0]) / s.h - 0.5;
    let (i0, t) = (cx.floor() as usize, cx - cx.floor());
    let mut profile = vec![(0.0, 0.0)];
    for j in 0..ny {
        let u = |i: usize| s.velocity[ink::grid::index([i, j, 0], s.dims)][0];
        let y = (s.origin[1] + (j as f64 + 0.5) * s.h) / 100.0;
        if (0.0..1.0).contains(&y) {
            let v = ((1.0 - t) * u(i0) + t * u(i0 + 1)) / 100.0;
            // (a NaN would pass `max` below unseen)
            assert!(v.is_finite(), "Re {re}: u at y {y} is {v}");
            profile.push((y, v));
        }
    }
    profile.push((1.0, 1.0));
    let at = |y: f64| {
        let k = profile.iter().position(|p| p.0 >= y).unwrap().max(1);
        let ((y0, v0), (y1, v1)) = (profile[k - 1], profile[k]);
        v0 + (v1 - v0) * (y - y0) / (y1 - y0)
    };
    let worst = GHIA.iter().map(|g| (at(g.0) - if re < 500.0 { g.1 } else { g.2 }).abs()).fold(0.0, f64::max);
    eprintln!(
        "closed cavity Re {re} on {nx}^2 ({} mm cells): largest difference from Ghia's centreline u {worst:.4} U; tau {:.4}, {} steps, mass {:+.1e}",
        s.h, r.tau, r.steps, r.mass_change
    );
    worst
}

/// A closed flow (no port, no free face) driven by a moving wall is
/// solved, its mass held: the lid-driven cavity on 128 cells a side
/// against Ghia, Re 100 0.0049 U and Re 1000 0.0078 U, the mass within
/// 1.5e-5 (RTX 3080, 72 s both). One with no moving wall has nothing to
/// drive it, and is refused.
#[test]
fn a_closed_cavity_driven_by_its_lid_matches_ghia() {
    let still = "(def cavity (max (- (abs (- x 50)) 50) (- (abs (- y 50)) 50)))
(flow lid (shape (max cavity (- (abs z) 1.5625))) (fluid (viscosity 0.1Pa*s) (density 1000kg/m3)) (faces (z (periodic 3.125))) (res 1.5625))";
    let err = ink::load_str(still, "test", Path::new(ROOT)).err().map(|e| e.message).unwrap_or_default();
    assert!(err.contains("a moving wall or a body force to drive it"), "a closed flow with nothing to drive it: {err:?}");
    let e100 = closed_cavity_error(100.0);
    let e1000 = closed_cavity_error(1000.0);
    assert!(e100 < 0.015, "Re 100: {e100:.4} U from Ghia");
    assert!(e1000 < 0.015, "Re 1000: {e1000:.4} U from Ghia");
}

/// A closed flow whose only moving wall reaches none of its fluid (a
/// moving-wall region 50 mm from an 8 mm box) has nothing to drive it, and
/// is refused before it runs (it passed: its wall's speed was declared,
/// none found where it meets the fluid); so too beside a still moving-wall
/// region over the box's walls (a wall it holds, at rest, drives nothing).
#[test]
fn a_closed_flow_whose_moving_wall_reaches_no_fluid_is_refused() {
    let far = "(moving-wall (region (max (- (abs (- x 50)) 1) (- (abs y) 1) (- (abs z) 1))) (velocity 0 100mm/s 0))";
    for still in ["", "(moving-wall (region (- (abs x) 10)) (velocity 0 0 0))"] {
        let src = format!(
            "(import \"std\")
(def cube (max (- (abs x) 4) (- (abs y) 4) (- (abs z) 4)))
(flow f (shape (max cube (- 2 (len2 x y)))) (fluid water) (res 1) {still} {far})"
        );
        let mut d = ink::load_str(&src, "test", Path::new(ROOT)).unwrap();
        let ctx = d.ctx(&[], 0.0).unwrap();
        let e = ink::flow::run(&mut d, &ctx, "f", None).err().unwrap_or_else(|| panic!("not refused, with {still:?}"));
        assert!(e.message.contains("none reaches the fluid"), "{still:?}: {e:?}");
    }
}

#[test]
fn a_heated_body_nothing_cools_is_refused() {
    // Each heats a body no heat can leave, so no steady temperature exists;
    // each is refused before solving, naming the source.
    // - A sealed pocket of fluid (no port reaches it) beside a channel,
    //   capped by a 5 W solid that touches nothing else. It "converged" at
    //   1.77e27 C and -5.28e11 W carried out, residual 9.9e-10 (BiCGSTAB's
    //   recursive residual, which drifts from the true one on a system with
    //   no solution).
    // - The pocket reached by a port at one pressure (nothing drives a flow
    //   through it: its ports measure the lattice's noise). The projection's
    //   round-off read as an outlet (9.6e-16 W/K), the first solve failed (a
    //   true residual of 9.2e54) and the corrections built on it until a
    //   residual relative to their own growing right side passed: -1.10e61
    //   C, -1.19e46 W carried out, no failure, no warning. Cooling is now
    //   decided by the measured port flows (in a body something drives a
    //   flow through), a failed solve stops, and the residual is against
    //   the equation's own right side.
    // - The pocket behind a 0.2 mm wall from a flowing duct (1 mm cells):
    //   the lattice closes the wall's links, but heat crossed between the
    //   two fluid nodes beside it (653.8 C, 4.9999996 W carried out).
    //   Between fluid nodes heat now crosses only where the lattice joins
    //   them.
    let sealed = "(def channel (max (- (abs (- x 12)) 12) (- (abs (- y 1.5)) 1.5) (- (abs (- z 2)) 2)))
(def closed (max (- (abs (- x 17)) 3) (- (abs (- y 9)) 2) (- (abs (- z 2)) 2)))
(def both (min channel closed))
(flow shared (shape both) (fluid (viscosity 0.1Pa*s) (density 1000kg/m3) (conductivity 0.6W/m/K) (capacity 4186J/kg/K))
  (inlet left (region (- x 1)) (pressure 20Pa))
  (outlet right (region (- 23 x)))
  (outlet middle (region (- (abs (- x 11.5)) 0.51)) (pressure 10Pa))
  (heat (solid (max (- (abs (- x 17)) 3) (- (abs (- y 9)) 2) (- (abs (- z 4.5)) 0.5))) (k 167W/m/K) (inlet-temperature 25degC)
    (source chip (power 5W) (region -1))))";
    let dead_end = "(fn block (cx cy cz hx hy hz)
  (max (- (abs (- x cx)) hx) (- (abs (- y cy)) hy) (- (abs (- z cz)) hz)))
(def channel (block 12.2 3.2 3.2 12.2 3.2 3.2))
(def pocket (block 17.2 13.2 3.2 3.2 3.2 3.2))
(def cap (block 17.2 13.2 7.4 3.2 3.2 1))
(def pad (block -0.7 -0.7 -0.7 0.1 0.1 0.1))
(flow shared (shape (min channel pocket))
  (fluid (viscosity 0.1Pa*s) (density 1000kg/m3) (conductivity 0.6W/m/K) (capacity 4186J/kg/K))
  (inlet in (region (- x 1.8)) (pressure 20Pa))
  (outlet out (region (- 22.8 x)))
  (outlet dead (region (max (- x 15.8) (- 9 y))) (pressure 20Pa))
  (heat (solid (min cap pad)) (k 167W/m/K) (inlet-temperature 25degC)
    (source chip (power 5W) (region cap)))
  (res 1))";
    let wall_gap = "(def channel (max (- (abs (- x 12.0)) 12.0) (- (abs (- y 1.5)) 1.5) (- (abs (- z 2.0)) 2.0)))
(def pocket (max (- (abs (- x 12.0)) 8.0) (- (abs (- y 5.2)) 2.0) (- (abs (- z 2.0)) 2.0)))
(def cap (max (- (abs (- x 12.0)) 8.0) (- (abs (- y 7.699999999999999)) 0.49999999999999956) (- (abs (- z 2.0)) 2.0)))
(flow shared (shape (min channel pocket))
 (fluid (viscosity 0.1Pa*s) (density 1000kg/m3) (conductivity 0.6W/m/K) (capacity 4186J/kg/K))
 (inlet in (region (- x 1)) (pressure 20Pa))
 (outlet out (region (- 23 x)))
 (heat (solid cap) (k 167W/m/K) (inlet-temperature 25degC)
   (source chip (power 5W) (region -1))) (res 1))";
    for (what, src) in [("sealed pocket", sealed), ("pocket at one pressure", dead_end), ("pocket behind a 0.2 mm wall", wall_gap)] {
        match run_with_std(src, "shared", 1.0) {
            Ok(s) => panic!("{what}: solved: failure {:?}, {:?}", s.failure(), s.report.heat),
            Err(e) => {
                eprintln!("{what}: {}", e.message);
                assert!(e.message.contains("'chip'") && e.message.contains("nothing cools"), "{what}: {e:?}");
            }
        }
    }
}

#[test]
fn a_flow_depends_on_its_heat_solid() {
    // A conjugate-heat flow's grid covers its solid, so its speed reads the
    // solid's size: a speed read into the model makes that size one number.
    // (The flow runs to steady state: one that has not has no speed.)
    let src = "(param w 8 (tol 0 2))
(def channel (max (- (len2 y z) 1.5) (- (abs x) 5)))
(flow cool (shape channel) (fluid water)
  (inlet in (region (+ x 4)) (pressure 20Pa)) (outlet out (region (- 4 x)))
  (heat (solid (subtract (box w 6 5) channel)) (material aluminum-6061)
        (source chip (power 5W) (region (max (- (abs x) 2) (- (abs y) 2) (- 1.5 z)))))
  (res 1))
(def speed (study-field cool speed))";
    let e = toleranced(src, &[]).err().expect("refused");
    assert!(e.message.contains("'w'") && e.message.contains("(def speed"), "{e:?}");
}

#[test]
fn a_refined_flow_round_a_ball_in_free_air_is_solved_on_its_levels() {
    // A ball 12 mm across in air at 1 m/s (Reynolds 800) in a box open to
    // the stream on every side, on three levels of cells (0.5 mm round the
    // ball), and a fourth of 0.25 mm round its walls (its laminar layer's
    // scale, 12 mm / sqrt(800), is 0.85 of a 0.5 mm cell: `refine::gap_level`):
    // its drag is the ball's (box faces carry none), and the answer says
    // which levels it ran on. Heat on a refined flow is refused.
    let src = |more: &str| {
        format!(
            "(flow p (shape (max (slab-x -30 90) (slab-y -36 36) (slab-z -36 36) (- 6 (len3 x y z)))) (fluid air) (res 0.5) (levels 3) (steps 4000)
  (faces (x (free 1m/s 0 0)) (y (free 1m/s 0 0)) (z (free 1m/s 0 0))){more})"
        )
    };
    let s = flow_of(&src(""), 0.5).unwrap();
    let r = &s.report;
    eprintln!("refined ball: force {:?} N, warnings {:?}", r.force, r.warnings);
    // (started from rest, the free stream comes up over the first check: its
    // drag the ball's, of the order of 1/2 rho U^2 A = 6.8e-5 N; a level that
    // took no speed scale from the box ran at lattice speed 0 and read 1e-7)
    eprintln!("lattice speed {}", r.u_lb);
    assert!(r.u_lb > 0.02 && r.force[0].is_finite() && r.warnings.iter().any(|w| w.contains("4 levels") && w.contains("0.5 mm [")), "{:?} {:?} {}", r.force, r.warnings, r.u_lb);
    let heat = " (heat (solid (- 5 (len3 x y z))) (k 100W/m/K) (source s (power 1W) (region (- 4 (len3 x y z)))))";
    let e = flow_of(&src(heat), 0.5).err().expect("refused");
    assert!(e.message.contains("refined"), "{e:?}");
}

/// A model's view at `overrides`, with its declared tolerances applied (as
/// `ink require`).
fn toleranced(src: &str, overrides: &[(String, ink::lang::Given)]) -> Result<ink::view::ModelView, ink::InkError> {
    let d = load_with_std(src).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = d.ctx(overrides, 0.0).unwrap();
    let mut v = ink::view::ModelView::new(d, ctx);
    let spans = v.declared_spans()?;
    v.set_param_spans(&spans)?;
    Ok(v)
}

/// The example manifold (water, Reynolds 500 in its supply, 0.4 mm cells,
/// tau 0.5018) settles steady. Its narrowest branch, 6 cells across, rang
/// at its outlet's edge, where the smoothness sensor read none of the
/// port's nodes, and it ran 200,000 steps unsteady (each check's change
/// 2e-3 to 5e-3); reading them it settles at 90,480 (GB10), its outlets
/// taking 281 / 596 / 1123 mm^3/s. (At 0.2 mm cells it settled either way:
/// the ringing was the coarse lattice's, not the flow's.)
#[test]
fn the_manifold_example_settles() {
    let src = std::fs::read_to_string(Path::new(ROOT).join("examples/manifold.ink")).unwrap();
    let mut d = ink::load_str(&src, "manifold", Path::new(ROOT)).unwrap();
    let ctx = d.ctx(&[], 0.0).unwrap();
    let s = ink::flow::run(&mut d, &ctx, "split", None).unwrap();
    let r = &s.report;
    eprintln!("manifold: {:?} at {} steps; ports {:?}", r.regime, r.steps, r.ports.iter().map(|p| p.2).collect::<Vec<_>>());
    assert!(r.regime == ink::flow::Regime::Steady, "{:?} after {} steps", r.regime, r.steps);
}

/// A periodic axis's lattice spans its period, exactly. A cylinder 10 mm
/// across at Reynolds 40 (air at 60 mm/s) in a box 30 by 20 diameters, its
/// slab 4 mm deep and periodic: its drag per span reads Cd 1.62 against
/// 1.50-1.60 unconfined (Dennis and Chang 1.52, Fornberg 1.50, Tritton
/// 1.59), its 5% blockage a few % more; a momentum balance on its own field
/// read 1.60. Its lattice took the field's loose bounds along the slab, 5 to
/// 8 cells for its 4, and read Cd 2.02 here, 3.18 in a box twice as long.
/// A row of tubes, periodic across the stream: two in two pitches drag as
/// two of one in one. A period not a whole number of cells is refused. A
/// wall at the end of the period is kept.
#[test]
fn a_periodic_axis_spans_its_period() {
    let cyl = |pitch: f64, tubes: usize, slab: f64| {
        let row: Vec<String> = (0..tubes).map(|k| format!("(- 5 (len2 x (- y {})))", (k as f64 + 0.5) * pitch)).collect();
        format!(
            "(flow p (shape (max {} (- (abs (- x 50)) 150) (neg y) (- y {}) (- (abs z) {}))) (fluid air)\n  \
             (faces (x (free 60mm/s 0 0)) (y (periodic {})) (z (periodic {}))))",
            row.join(" "),
            pitch * tubes as f64,
            slab / 2.0,
            pitch * tubes as f64,
            slab
        )
    };
    // (dynamic pressure times diameter times span: N)
    let cd = |s: &ink::flow::Solution, span: f64| s.report.force[0] / (0.5 * 1.204 * 0.06f64.powi(2) * 0.01 * span * 1e-3);
    let one = |src: &str| {
        let s = flow_of(src, 1.0).unwrap();
        assert!(s.failure().is_none() && s.report.converged, "{:?}", s.failure());
        s
    };
    // the cylinder: free faces across the stream, 200 mm
    let free = "(flow p (shape (max (- 5 (len2 x y)) (- (abs (- x 50)) 150) (- (abs y) 100) (- (abs z) 2))) (fluid air)\n  \
                (faces (x (free 60mm/s 0 0)) (y (free 60mm/s 0 0)) (z (periodic 4))))";
    let s = one(free);
    eprintln!("cylinder at Reynolds 40: Cd {:.4} on {:?} cells", cd(&s, 4.0), s.dims);
    assert_eq!(s.dims[2], 4, "the lattice is not the slab's 4 mm: {:?}", s.dims);
    assert!((1.50..=1.65).contains(&cd(&s, 4.0)), "Cd {}", cd(&s, 4.0));
    // the row: one tube a 40 mm pitch, two in two
    let (a, b) = (one(&cyl(40.0, 1, 4.0)), one(&cyl(40.0, 2, 4.0)));
    let (fa, fb) = (a.report.force[0], b.report.force[0]);
    eprintln!("a row of tubes: one in 40 mm {fa:.4e} N on {:?} cells, two in 80 mm {fb:.4e} N on {:?}", a.dims, b.dims);
    assert!(a.dims[1] == 40 && b.dims[1] == 80, "{:?} {:?}", a.dims, b.dims);
    assert!((fb / (2.0 * fa) - 1.0).abs() < 5e-3, "two tubes {fb}, one {fa}");
    // a period of 4.3 mm on 1 mm cells
    let e = flow_of(&free.replace("(periodic 4)", "(periodic 4.3)").replace("(- (abs z) 2)", "(- (abs z) 2.15)"), 1.0).err().expect("refused");
    assert!(e.message.contains("4.3 mm along z") && e.message.contains("not whole cells"), "{e:?}");
    // A stack of ducts 2 by 2.5 mm, their walls 0.5 mm thick: oil through a
    // period of 3 mm whose fluid fills 2.5 of it. Its pressure drop is a
    // rectangular duct's, 652 Pa over the 28 mm between its ports (the
    // series solution). Spanning where the fluid begins and ends, its
    // lattice joined the ducts' walls away and read 336 Pa, a plane channel
    // 2.5 mm deep's.
    let stack = "(flow p (shape (max (- (abs y) 1) (- (abs x) 16) (- (abs z) 1.5) (- z 1))) (fluid oil)\n  \
                 (inlet in (region (+ x 14)) (flow-rate 200mm3/s)) (outlet out (region (- 14 x))) (faces (z (periodic 3))))";
    let s = flow_of(stack, 0.25).unwrap();
    assert!(s.failure().is_none() && s.report.converged, "{:?}", s.failure());
    let dp = (s.report.ports[0].1 - s.report.ports[1].1) * 1e6;
    eprintln!("a stack of ducts: {dp:.1} Pa against 652.2 on {:?} cells", s.dims);
    assert!(s.dims[2] == 12 && (0.97..1.12).contains(&(dp / 652.2)), "{dp} Pa on {:?}", s.dims);
}

/// A periodic flow driven by a body force alone (`(body-force ...)`, a
/// pressure gradient over the density), water (nu 1 mm^2/s) at 0.5 mm
/// cells: its flux, summed from one x slice of cell velocities (mm^3/s),
/// and the run.
fn body_force_flux(shape: &str, faces: &str, g: f64, speed: f64) -> (f64, ink::flow::Solution) {
    let src = format!(
        "(import \"std\")\n(flow f (shape {shape}) (fluid (viscosity 0.001Pa*s) (density 1000kg/m3)) (res 0.5)
  (faces {faces}) (body-force {g}mm/s2 0 0) (speed {speed}mm/s))"
    );
    let mut d = ink::load_str(&src, "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = d.ctx(&[], 0.0).unwrap();
    let s = ink::flow::run(&mut d, &ctx, "f", None).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(s.report.regime == ink::flow::Regime::Steady && s.failure().is_none(), "{:?} {:?}", s.report.regime, s.failure());
    let [_, ny, nz] = s.dims;
    let q: f64 =
        (0..ny).flat_map(|j| (0..nz).map(move |k| (j, k))).map(|(j, k)| s.velocity[ink::grid::index([0, j, k], s.dims)][0]).filter(|u| u.is_finite()).sum::<f64>() * s.h * s.h;
    (q, s)
}

/// `(body-force ...)` drives a closed periodic flow (no port, no free
/// face), its flux Poiseuille's: between plates 8 mm apart (16 cells), q =
/// g H^3 / 12 nu per width, and through a round pipe of radius 4 mm (8
/// cells), Q = pi g R^4 / 8 nu, each at Reynolds 80 on its centreline speed
/// (10 mm/s). Read -0.060% between the plates and -0.57% through the pipe
/// (RTX 3080). A body force must say how fast it drives (`speed`), and is
/// an acceleration with its unit: a force, a bare number or nothing to
/// drive the flow is refused.
#[test]
fn a_body_force_drives_a_periodic_flow_at_poiseuilles_flux() {
    let nu = 1.0;
    // plates at y = 0 and 8, periodic along x and z (4 mm each)
    let g = 8.0 * nu * 10.0 / 64.0;
    let (q, s) = body_force_flux("(max (- (abs (- y 4)) 4) (- (abs x) 2) (- (abs z) 2))", "(x (periodic 4)) (z (periodic 4))", g, 10.0);
    let want = g * 512.0 / (12.0 * nu) * 4.0;
    let plates = q / want - 1.0;
    eprintln!("plates: {q:.5} mm^3/s for {want:.5} ({:+.4}%), {} steps, tau {:.4}, mass {:+.1e}", 100.0 * plates, s.report.steps, s.report.tau, s.report.mass_change);
    // a round pipe along x
    let g = 4.0 * nu * 10.0 / 16.0;
    let (q, s) = body_force_flux("(max (- (len2 y z) 4) (- (abs x) 2))", "(x (periodic 4))", g, 10.0);
    let want = std::f64::consts::PI * g * 256.0 / (8.0 * nu);
    let pipe = q / want - 1.0;
    eprintln!("pipe: {q:.4} mm^3/s for {want:.4} ({:+.3}%), {} steps, tau {:.4}, mass {:+.1e}", 100.0 * pipe, s.report.steps, s.report.tau, s.report.mass_change);
    assert!(plates.abs() < 1e-3 && pipe.abs() < 1e-2, "flux off Poiseuille's: plates {plates:+.2e}, pipe {pipe:+.2e}");
    assert!(s.report.mass_change.abs() < 1e-5, "a closed pipe's mass changed by {:e}", s.report.mass_change);
    // refused at load: no speed scale; a force for an acceleration; nothing to drive it
    let load = |extra: &str| {
        let src = format!("(import \"std\")\n(flow f (shape (max (- (len2 y z) 4) (- (abs x) 2))) (fluid water) (res 0.5) (faces (x (periodic 4))) {extra})");
        ink::load_str(&src, "test", Path::new(ROOT)).err().map(|e| e.message).unwrap_or_default()
    };
    for (extra, says) in [
        ("(body-force 2.5mm/s2 0 0)", "(speed v)"),
        ("(body-force 2.5N 0 0) (speed 10mm/s)", "acceleration"),
        ("(body-force 2.5 0 0) (speed 10mm/s)", "say its unit"),
        ("(body-force 0 0 0) (speed 10mm/s)", "a body force to drive it"),
    ] {
        let e = load(extra);
        assert!(e.contains(says), "{extra}: {e:?}");
    }
}

#[test]
fn a_heat_source_with_negative_power_is_refused() {
    let src = "(import \"std\")
(def ch (max (- (len2 y z) 1.5) (- (abs x) 5)))
(flow cool (shape ch) (fluid water)
  (inlet in (region (+ x 4)) (pressure 20Pa)) (outlet out (region (- 4 x)))
  (heat (solid (subtract (box 8 6 5) ch)) (k 167W/m/K)
        (source cooler (power -1W) (region (box 2 2 2))))
  (res 1))";
    let e = ink::load_str(src, "test", Path::new(ROOT)).err().expect("refused");
    assert!(e.message.contains("cannot be negative"), "{e:?}");
}

/// Each claim in `src` (with std) by name: its status and what it read.
fn claims_of(src: &str) -> Vec<(String, ink::claims::Check)> {
    claims_in(&format!("(import \"std\")\n{src}"))
}

/// Each claim in `src` as it stands.
fn claims_in(src: &str) -> Vec<(String, ink::claims::Check)> {
    let mut v = test_view(src);
    let answers = ink::claims::run_asserts(&mut v, None, false, ink::claims::ClaimOptions::default()).unwrap().asserts;
    answers.into_iter().map(|a| (a.name, a.check)).collect()
}

fn test_view(src: &str) -> ink::view::ModelView {
    let d = ink::load_str(src, "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = d.ctx(&[], 0.0).unwrap();
    ink::view::ModelView::new(d, ctx)
}

/// What a claim on a metric read: its value and band (low, high).
fn read(c: &ink::claims::Check) -> (f64, f64, f64) {
    let ink::claims::Evidence::Metric { measured, .. } = &c.evidence else { panic!("{c:?}") };
    let b = measured.band.as_ref().unwrap_or_else(|| panic!("{c:?}"));
    (*measured.value.as_ref().unwrap_or_else(|e| panic!("{e}: {c:?}")), b.low, b.high)
}

/// `ink flow`'s answer for `src`'s flow, given `args` as well.
fn ink_flow(src: &str, args: &[&str]) -> serde_json::Value {
    use ink::lang::Package;
    let mut v = test_view(src);
    let ink::lang::command::Run::Model(run) = ink::flow::Flow.commands()[0].run else { panic!("ink flow reads a model") };
    let words: Vec<String> = ["flow", "test"].iter().chain(args).map(|w| w.to_string()).collect();
    run(&mut v, &ink::lang::command::Args::parse(&words)).unwrap_or_else(|e| panic!("{e:?}"))
}

/// Why `src`'s claims are refused as it loads.
fn refused(src: &str) -> String {
    let e = load_with_std(src).err().expect("refused");
    format!("{} ({})", e.message, e.hint.unwrap_or_default())
}

/// A block 8 mm across and one 4 mm across side by side in a free stream
/// of air at 187.5 mm/s (Reynolds 100 on the larger), 1 mm cells: `drag`
/// of each, `(of NAME)`, is its own, the larger's over the smaller's, the
/// two together the whole flow's; a name its shape lacks, and a part of
/// a metric of the whole, are refused as it loads. Read on an RTX 3080:
/// big 2.24, small 0.80, whole 3.03 uN, their placements' parts +-0.23,
/// 0.06 and 0.29.
#[test]
fn a_pieces_drag_is_claimed_of_it_alone() {
    let wind = "(def big (move (box 8 8 8) 0 -8 0))
(def small (move (box 4 4 4) 0 8 0))
(flow wind (shape (subtract (move (box 64 48 32) 12 0 0) (min big small))) (fluid air) (res 1)
  (faces (x (free 187.5mm/s 0 0)) (y (free 187.5mm/s 0 0)) (z (free 187.5mm/s 0 0))))";
    let c = claims_of(&format!(
        "{wind}\n(require big-heavy (drag wind > 1e-6N (of big)))\n(require small-light (drag wind < 1.2e-6N (of small)))\n\
         (require small-heavy (drag wind > 1.2e-6N (of small)))\n(require whole-light (drag wind < 1e-5N))"
    ));
    use ink::claims::Status::*;
    for (name, check) in &c {
        eprintln!("{name}: {:?} {:?}", check.status, read(check));
    }
    assert_eq!(c.iter().map(|c| c.1.status).collect::<Vec<_>>(), [Holds, Holds, Fails, Holds], "{c:?}");
    let ((big, ..), (small, ..), (whole, ..)) = (read(&c[0].1), read(&c[1].1), read(&c[3].1));
    assert!(big > 2.0 * small && (big + small - whole).abs() < 0.02 * whole, "big {big}, small {small}, whole {whole}");
    let e = refused(&format!("{wind}\n(require b (drag wind < 1N (of bogus)))"));
    assert!(e.contains("has no 'drag' of 'bogus'") && e.contains("big, small"), "{e}");
    let e = refused(&format!("{wind}\n(require b (max-speed wind < 1m/s (of big)))"));
    assert!(e.contains("takes no (of ...)"), "{e}");
}

/// A tee of oil fed 2000 mm^3/s, its straight run 4 mm across and its
/// branch 3 (Reynolds ~6), 0.25 mm cells: each port's flow is its own,
/// `flow-in` positive into the fluid and negative leaving it, `flow-out`
/// its negation. A port's flow asked of no port, or of one the flow lacks,
/// is refused as it loads, naming its ports. Read on an RTX 3080: 1496
/// mm^3/s straight on and 504 into the branch, each +-65 with its grid
/// error.
///
/// What it is fed is known: its inlet's flow read 2000.000084, 2000.000136
/// and 2000.000158 mm^3/s on cells of 0.25, 0.5 and 1 mm, their placements'
/// half-width 1.1e-4. No placements tell those means apart, yet read by the
/// order they fall in they "move apart" (the kernel's reading, at the solves'
/// tolerance), and `(flow-in tee > 1990mm3/s (of in))` was unknown. Alike
/// within what the two finest means resolve, it holds, 1999.9998 to
/// 2000.0004; and that claim's band and the straight run's (its means 1496,
/// 1498 and 1586, the first two alike) are the ones `ink flow` states, their
/// grid errors read alike by both (2026-11-29).
#[test]
fn a_ports_flow_is_claimed_of_it_alone() {
    let tee = "(def run (max (- (len2 y z) 2) (- (abs x) 10)))
(def side (max (- (len2 x z) 1.5) (- y 10) (neg y)))
(flow tee (shape (min run side)) (fluid oil)
  (inlet in (region (+ x 9.5)) (flow-rate 2000mm3/s)) (outlet straight (region (- 9.5 x))) (outlet branch (region (- 9.5 y))) (res 0.25))";
    let c = claims_of(&format!(
        "{tee}\n(require most (flow-out tee > 1000mm3/s (of straight)))\n(require less (flow-out tee < 1000mm3/s (of branch)))\n\
         (require more (flow-out tee > 1000mm3/s (of branch)))\n(require leaves (flow-in tee < 0mm3/s (of straight)))\n\
         (require fed (flow-in tee > 1990mm3/s (of in)))"
    ));
    use ink::claims::Status::*;
    for (name, check) in &c {
        eprintln!("{name}: {:?} {:?}", check.status, read(check));
    }
    assert_eq!(c.iter().map(|c| c.1.status).collect::<Vec<_>>(), [Holds, Holds, Fails, Holds, Holds], "{c:?}");
    // the band each was decided on is the one `ink flow` states for that
    // port's flow (flow-out: negated, its ends turned), the grid's part
    // read alike by both
    let stated = ink_flow(&format!("(import \"std\")\n{tee}"), &[]);
    for (k, port, sign) in [(4, "in", 1.0), (0, "straight", -1.0)] {
        let of = format!("results.ports.{port}.flow_in_mm3_s");
        let row = stated["band"]["rows"].as_array().unwrap().iter().find(|r| r["of"] == of.as_str()).unwrap_or_else(|| panic!("{}", stated["band"]));
        let f = |j: &serde_json::Value| j.as_f64().unwrap_or_else(|| panic!("{row}"));
        let (low, high) = if sign > 0.0 { (f(&row["low"]), f(&row["high"])) } else { (-f(&row["high"]), -f(&row["low"])) };
        let ink::claims::Evidence::Metric { grid_error: Some((e, how)), .. } = &c[k].1.evidence else { panic!("{port}: {:?}", c[k].1) };
        let band = &ink::lang::answer::check_json(&c[k].1, &[])["band"];
        eprintln!("{port}: {low} to {high} by `ink flow`, {} to {} by its claim, grid error {e:e} ({how})", band["low"], band["high"]);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9 * f(&row["mean"]).abs();
        assert!(near(f(&band["low"]), low) && near(f(&band["high"]), high), "{port}: {band} against {row}");
        assert!(near(*e, f(&row["grid"]["half_width"])) && row["grid"]["how"] == *how && how.contains("the two finest alike"), "{port}: {e} ({how}) against {}", row["grid"]);
    }
    let ((out, lo, hi), (branch, ..), (inn, ilo, ihi)) = (read(&c[0].1), read(&c[1].1), read(&c[3].1));
    // (flow-in is flow-out negated, its band turned with it; what goes in comes out)
    assert!(inn == -out && ilo == -hi && ihi == -lo && lo < out && out < hi, "out {out} {lo}..{hi}, in {inn} {ilo}..{ihi}");
    assert!(out > 2.0 * branch && ((out + branch) / 2000.0 - 1.0).abs() < 0.01, "straight {out}, branch {branch}");
    let e = refused(&format!("{tee}\n(require q (flow-in tee > 0mm3/s))"));
    assert!(e.contains("must name a part with (of NAME)") && e.contains("in, straight, branch"), "{e}");
    let e = refused(&format!("{tee}\n(require q (flow-out tee > 0mm3/s (of bogus)))"));
    assert!(e.contains("has no 'flow-out' of 'bogus'") && e.contains("in, straight, branch"), "{e}");
}

/// examples/pipe.ink (a bore 8 cells per radius; Hagen-Poiseuille 605 Pa):
/// a claim on its pressure drop is decided on the band `ink flow` states
/// for it, both by one rule (`Package::metric_grid_error` ->
/// `lattice_error`). Its means on cells of 0.25, 0.5 and 1 mm
/// (611.8, 639.2, 752.8 Pa) converge past the lattice's order, where `ink
/// flow` takes 1.25 |x - x2| and a claim took the kernel's rule for
/// elements, 3 |x - x4|: 574.7 to 649.0 Pa (+-6.07%) by the one and 186.0
/// to 1037.7 (+-69.6%) by the other, so `< 700Pa` and `> 560Pa` were
/// unknown beside an answer that settled both (RTX 3080, 2026-11-28).
#[test]
fn a_claim_on_a_flow_is_decided_on_the_band_ink_flow_states() {
    let pipe = std::fs::read_to_string(format!("{ROOT}/examples/pipe.ink")).unwrap();
    let stated = ink_flow(&pipe, &[]);
    let row = stated["band"]["rows"].as_array().unwrap().iter().find(|r| r["of"] == "results.pressure_drop_mpa").unwrap_or_else(|| panic!("{}", stated["band"]));
    let f = |j: &serde_json::Value| j.as_f64().unwrap_or_else(|| panic!("{row}"));
    let (mean, low, high) = (f(&row["mean"]), f(&row["low"]), f(&row["high"]));
    eprintln!("ink flow: {mean:.6e}, {low:.6e} to {high:.6e} (+-{:.2}%), {}", 50.0 * (high - low) / mean, row["grid"]["how"]);
    assert!(low < 605e-6 && 605e-6 < high && (high - low) / 2.0 < 0.08 * mean, "{row}");
    let c = claims_in(&format!("{pipe}\n(require under (pressure-drop feed < 700Pa))\n(require over (pressure-drop feed > 560Pa))\n(require near (pressure-drop feed < 640Pa))"));
    use ink::claims::Status::*;
    assert_eq!(c.iter().map(|c| c.1.status).collect::<Vec<_>>(), [Holds, Holds, Unknown], "{c:?}");
    for (name, check) in &c {
        let ink::claims::Evidence::Metric { grid_error: Some((e, how)), measured, .. } = &check.evidence else { panic!("{name}: {check:?}") };
        let band = &ink::lang::answer::check_json(check, &[])["band"];
        eprintln!("{name}: {:?}, {:.6e} to {:.6e}, grid error {e:.6e} ({how})", check.status, f(&band["low"]), f(&band["high"]));
        let near = |a: f64, b: f64| (a - b).abs() < 1e-8 * mean;
        assert!(near(*measured.value.as_ref().unwrap(), mean) && near(f(&band["low"]), low) && near(f(&band["high"]), high), "{name}: {band} against {row}");
        assert!(near(*e, f(&row["grid"]["half_width"])) && row["grid"]["how"] == *how, "{name}: {e} ({how}) against {}", row["grid"]);
    }
}

/// A block over a bar riding the free stream (unspun, at the stream's
/// velocity: a track's guide rail in a car's frame), air at 5 mm/s
/// (Reynolds 3), 1 mm cells on two levels: the bar runs the box's length,
/// past the finest level's end, so its force is not settled
/// (`ink_lbm::RIDING_CUT`), and `ink flow` says so. That force is its
/// piece's alone: the walls' force, and so the whole flow's `drag`, leaves
/// out walls riding the stream. So on those cells the whole flow's drag is
/// the block's to the bit, by `ink flow` and by the value a claim on each
/// reads (its own grid's), and a claim on the whole is not unknown for the
/// bar's; one on the bar's is unknown, saying why. Read on an RTX 3080: the
/// block 17.6 nN, the bar -3.4 nN (19% of it), the whole 17.6 nN.
///
/// To the bit on a claim's other grids too, where the 3 mm between block
/// and bar is 1.5 and 0.75 of a cell and the nodes there have links to both
/// walls: a piece's force is its own links' (ink-lbm `pieces`,
/// `a_pieces_force_across_a_gap_under_two_cells_is_its_own`), as the
/// whole's is every link's but the bar's (ink-lbm `Records::body_sums`). So
/// the two claims are one answer, decided alike: 17.61 nN, with 17.34 and
/// 17.11 on 2 and 4 mm, which move apart (the step from 2 to 1 mm, 0.27 nN,
/// larger than that from 4 to 2, 0.23), so both are unknown, for their
/// grids and not for the bar. (Until a piece's force was its links', a
/// node's whole force went to the piece of its nearest crossing, the block's
/// piece read 16.76 and 15.32 nN on those grids, 3.3% and 10.5% under its
/// own, its three "converged" and its claim held beside the whole's
/// unknown: this asserted that it held, as it stood, 2026-11-29.) (The
/// whole's held while its grid at twice the cells mixed two sizes: the gap
/// under the block, 3 cells of 1 mm, took no level on the claim's own
/// cells, and on cells of 2 mm took one at two placements of four, 1.5
/// cells there, so that grid's mean, 17.380 nN, was of runs on 2, 1, 2 and
/// 1 mm.)
#[test]
fn a_riding_walls_unsettled_force_is_not_in_the_whole_flows_drag() {
    let lane = "(import \"std\")\n(def car (box 8 8 8))\n(def rail (move (box 200 4 4) 0 0 -9))
(flow lane (shape (subtract (move (box 48 32 32) 8 0 0) (min car rail))) (fluid air) (res 1) (levels 2)
  (faces (x (free 5mm/s 0 0)) (y (free 5mm/s 0 0)) (z (free 5mm/s 0 0)))
  (moving-wall (region (- rail 1)) (velocity 5mm/s 0 0)))";
    let stated = ink_flow(lane, &["--placements", "1"]);
    let results = &stated["results"];
    let piece = |name: &str| results["forces"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap_or_else(|| panic!("{results}"));
    let (whole, car, rail) = (results["drag_n"].as_f64().unwrap(), piece("car")["drag_n"].as_f64().unwrap(), piece("rail")["drag_n"].as_f64().unwrap());
    eprintln!("ink flow: whole {whole:e} N, car {car:e}, rail {rail:e}");
    assert!(piece("rail")["settled"] == false && piece("car")["settled"].is_null(), "{}", results["forces"]);
    assert!(rail.abs() > 0.05 * car && (whole - car).abs() < 1e-9 * car, "whole {whole}, car {car}, rail {rail}");
    let c = claims_in(&format!("{lane}\n(require whole (drag lane > 1.2e-8N))\n(require block (drag lane > 1.2e-8N (of car)))\n(require strip (drag lane < 1N (of rail)))"));
    // the whole's and the block's: one value, one band, one reading of its
    // grids, so one verdict
    let grids = |c: &ink::claims::Check| {
        let ink::claims::Evidence::Metric { grid_error, .. } = &c.evidence else { panic!("{c:?}") };
        grid_error.unwrap_or_else(|| panic!("{c:?}"))
    };
    let (whole, block) = (read(&c[0].1), read(&c[1].1));
    eprintln!("claims: whole {whole:?} ({:?}, {:?}), block {block:?} ({:?}, {:?})", c[0].1.status, grids(&c[0].1), c[1].1.status, grids(&c[1].1));
    let alike = |a: f64, b: f64| a == b || (a - b).abs() < 1e-9 * block.0;
    assert!(alike(whole.0, block.0) && alike(whole.1, block.1) && alike(whole.2, block.2), "whole {whole:?}, block {block:?}");
    assert!(alike(grids(&c[0].1).0, grids(&c[1].1).0) && grids(&c[0].1).1 == grids(&c[1].1).1, "whole {:?}, block {:?}", grids(&c[0].1), grids(&c[1].1));
    assert_eq!(c[0].1.status, c[1].1.status, "{c:?}");
    assert_eq!(c[2].1.status, ink::claims::Status::Unknown, "{c:?}");
    let ink::claims::Evidence::Metric { measured, .. } = &c[2].1.evidence else { panic!("{:?}", c[2].1) };
    assert!(measured.value.as_ref().is_err_and(|e| e.contains("the force on 'rail' is not settled") && e.contains("ride the free stream")), "{measured:?}");
}

/// A piece's drag is its own where its wall lies under two cells from
/// another piece's. The block of
/// `a_riding_walls_unsettled_force_is_not_in_the_whole_flows_drag`, 3 mm
/// over its riding bar, on one level of cells: the whole flow's drag is
/// every wall link's but the bar's, so it is the block's own on any cells,
/// and the block's piece is its own links' too, a node between the two
/// walls giving each its links (ink-lbm `pieces`, `Records::shares`). On 1
/// mm cells (3 across the gap: no node has a link to both walls) the two
/// are one to the bit, 17.782 nN, and on 2 mm (1.5 across) and 4 mm (0.75)
/// to a rounding of their sums, 17.581 and 17.572 nN; and so on two
/// levels, 17.381 and 17.290 nN. A node's whole force to the piece of its
/// nearest crossing, the block's piece read 16.470 nN on 2 mm, 6.3% under,
/// and 14.664 on 4 mm, 16.5% under (on two levels 16.266 and 14.394, 6.4%
/// and 16.7%); and the bar's, -3.275, -3.633 and -3.274 nN now, read
/// -3.275, -2.523 and -0.367 (RTX 3080, 2026-11-29).
#[test]
fn a_pieces_force_across_a_gap_under_two_cells_is_its_own() {
    for (res, levels, expected) in [(1, 1, 17.782e-9), (2, 1, 17.581e-9), (4, 1, 17.572e-9), (2, 2, 17.381e-9), (4, 2, 17.290e-9)] {
        let lane = format!(
            "(import \"std\")\n(def car (box 8 8 8))\n(def rail (move (box 200 4 4) 0 0 -9))
(flow lane (shape (subtract (move (box 48 32 32) 8 0 0) (min car rail))) (fluid air) (res {res}) (levels {levels})
  (faces (x (free 5mm/s 0 0)) (y (free 5mm/s 0 0)) (z (free 5mm/s 0 0)))
  (moving-wall (region (- rail 1)) (velocity 5mm/s 0 0)))"
        );
        let results = &ink_flow(&lane, &["--placements", "1"])["results"];
        let car = results["forces"].as_array().unwrap().iter().find(|p| p["name"] == "car").unwrap_or_else(|| panic!("{results}"))["drag_n"].as_f64().unwrap();
        let whole = results["drag_n"].as_f64().unwrap();
        eprintln!("{res} mm cells, {levels} levels: whole {whole:e} N, car {car:e} ({:+.2}%)", 100.0 * (car / whole - 1.0));
        assert!((whole - expected).abs() < 0.01 * expected, "{res} mm cells, {levels} levels: whole {whole:e} vs {expected:e}");
        assert!((whole - car).abs() < 1e-9 * whole, "{res} mm cells, {levels} levels: whole {whole}, car {car}");
    }
}

/// A block 8 mm across over a bar riding the free stream 3 mm under it
/// (unspun, at the stream's velocity), air at 187.5 mm/s (Reynolds 100 on
/// the block: its laminar layer's scale 0.8 mm), `(res 1) (levels 2)`: it
/// takes a level of its own (the layer is 0.8 of a cell: 0.5 mm cells
/// round the block), so `ink flow` answers `res` 1 on a lattice of 0.5 mm.
/// Its band's runs are sized from that `res`, each with the level round
/// what the answer's run put its own round: the placements on levels of 2,
/// 1 and 0.5 mm, twice the size on 4, 2 and 1, four times on 8, 4 and 2,
/// which `cells_mm` states (0.5, 1 and 2); and a claim on its drag is
/// decided on grids of the same cells, named so.
///
/// Sized from the answer's finest cells, the placements after the first
/// ran at `--res 0.5` (levels of 1 and 0.5 mm: no such level there),
/// "twice" at the flow's own `res` and level again, "four times" on 1 mm:
/// `cells_mm` 0.5, 1 and 2 with means 2.2769, 2.2727 and 2.3706 uN, the
/// first two on the same cells, and a claim unknown, its grids' cells "0.5,
/// 0.5, 1 mm ... not each at least twice the last". Read now on an RTX
/// 3080 (2026-11-29), four placements: 2.2727, 2.3707 and 2.6493 uN on 0.5,
/// 1 and 2 mm, 2.053 to 2.493 uN by `ink flow` and by a claim, `ink flow`
/// in 66 s for 157. (Of its four placements on 4 mm, one gives no answer,
/// one node of its 2 mm level across the 3 mm under the block: with two
/// placements, as here, both answer.)
#[test]
fn a_flow_with_a_level_of_its_own_is_banded_and_claimed_on_cells_each_twice_the_last() {
    let lane = "(import \"std\")\n(def car (box 8 8 8))\n(def rail (move (box 200 4 4) 0 0 -9))
(flow lane (shape (subtract (move (box 48 32 32) 8 0 0) (min car rail))) (fluid air) (res 1) (levels 2)
  (faces (x (free 187.5mm/s 0 0)) (y (free 187.5mm/s 0 0)) (z (free 187.5mm/s 0 0)))
  (moving-wall (region (- rail 1)) (velocity 187.5mm/s 0 0)))";
    // (two placements: the band's runs, not its width, are what this asks)
    let stated = ink_flow(lane, &["--placements", "2"]);
    assert_eq!((stated["res"].as_f64(), stated["solver"]["lattice"]["dx_mm"].as_f64()), (Some(1.0), Some(0.5)), "{}", stated["solver"]["lattice"]);
    let band = &stated["band"];
    // Each run answered: one that cannot put the level where the answer's
    // run put its own is refused, and gives none (ink-lbm `own_level`).
    assert!(band["res"] == 1.0 && band["incomplete"].is_null(), "{band}");
    assert!(band["placements"].as_array().unwrap().iter().all(|p| (0..3).all(|l| p["answered"][l] == true)), "{}", band["placements"]);
    let row = band["rows"].as_array().unwrap().iter().find(|r| r["of"] == "results.drag_n").unwrap_or_else(|| panic!("{band}"));
    let [x, x2, x4] = [0, 1, 2].map(|k| row["grid"]["means"][k].as_f64().unwrap_or_else(|| panic!("{row}")));
    eprintln!("ink flow: {x:.4e}, {x2:.4e}, {x4:.4e} N on cells of 0.5, 1 and 2 mm ({})", row["grid"]["how"]);
    // (three grids' means: on the same cells the first two were 0.2% apart)
    assert!(row["grid"]["cells_mm"] == serde_json::json!([0.5, 1.0, 2.0]) && x2 > 1.02 * x && x4 > 1.02 * x2, "{row}");

    // (one claim: each on a flow runs its grids again)
    let c = claims_in(&format!("{lane}\n(require drags (drag lane > 1.5e-6N))"));
    let check = &c[0].1;
    let ink::claims::Evidence::Metric { grid_error: Some((e, how)), measured, estimate: Some(estimate), .. } = &check.evidence else { panic!("{check:?}") };
    eprintln!("{:?}, {estimate}", check.status);
    assert_eq!(check.status, ink::claims::Status::Holds, "{check:?}");
    // (its cells as asked, and its level's)
    assert_eq!((measured.res, measured.finest), (Some(1.0), Some(0.5)), "{measured:?}");
    assert!(e.is_finite() && *e < 0.5 * measured.value.as_ref().unwrap(), "{e} ({how})");
    assert!(estimate.contains("on cells of 2 mm split to 1 mm") && estimate.contains("on cells of 4 mm split to 2 mm"), "{estimate}");
}

/// And a flow that takes no such level: a cube 8 mm across in air at 75
/// mm/s (Reynolds 40: its layer 1.26 mm), `(res 1) (levels 2)`. On its own
/// cells the layer is 1.26 of a cell, on cells of 2 and 4 mm 0.63 and 0.32:
/// judged each on its own, the runs at twice and four times its cells took
/// the level, and read the cube on 1 and 2 mm, the first the answer's own
/// cells again: `ink flow` stated 1, 2 and 4 mm with means 0.4958, 0.4942
/// and 0.5260 uN, and a claim was unknown ("cells of 1, 1, 2 mm"). Told the
/// claim's own grid takes none (found again on its cells, without a GPU),
/// its other grids take none: a claim is decided on 1, 2 and 4 mm. Read on
/// an RTX 3080 (2026-11-29): 0.4958, 0.5254 and 0.6208 uN, 0.442 to 0.549,
/// in 20 s (`ink flow` in 22 s for 56).
#[test]
fn a_flow_with_no_level_of_its_own_is_claimed_on_grids_that_take_none() {
    let wind = "(import \"std\")\n(def cube (box 8 8 8))
(flow wind (shape (subtract (move (box 112 48 48) 24 0 0) cube)) (fluid air) (res 1) (levels 2)
  (faces (x (free 75mm/s 0 0)) (y (free 75mm/s 0 0)) (z (free 75mm/s 0 0))))";
    let mut d = ink::load_str(wind, "test", Path::new(ROOT)).unwrap();
    let ctx = d.ctx(&[], 0.0).unwrap();
    let mut takes = |res: f64| ink::flow::level_taken(&mut d, &ctx, "wind", res, [0.0; 3], None).unwrap().1.is_some();
    assert!(!takes(1.0) && takes(2.0) && takes(4.0), "a layer of 1.26 mm on cells of 1, 2 and 4 mm");
    let c = claims_in(&format!("{wind}\n(require drags (drag wind > 3e-7N))"));
    let check = &c[0].1;
    let ink::claims::Evidence::Metric { grid_error: Some((e, how)), measured, estimate: Some(estimate), .. } = &check.evidence else { panic!("{check:?}") };
    eprintln!("{:?}, {estimate}", check.status);
    assert_eq!(check.status, ink::claims::Status::Holds, "{check:?}");
    assert_eq!((measured.res, measured.finest), (Some(1.0), None), "{measured:?}");
    assert!(e.is_finite() && *e < 0.5 * measured.value.as_ref().unwrap(), "{e} ({how})");
    assert!(estimate.contains("on cells of 2 mm,") && estimate.contains("on cells of 4 mm)") && !estimate.contains("split"), "{estimate}");
}

/// A refined flow's level of its own goes round the same walls on every
/// lattice its answer is read from (ink-lbm `LevelAs`): the cells the
/// answer's run put it round are carried to each other run, which puts its
/// own round those of its cells that meet them. Three flows whose coarser
/// runs, told only that the answer's took one and left to find what to put
/// it round, found other things, each `(res 1) (levels 2)`, as their run on
/// 1 mm at 8 places of the lattice on cells of 0.5, 1, 1.41, 2 and 4 mm,
/// set up as `ink flow` and a claim set them up, without a GPU:
///
/// - a sphere at Reynolds 100 (its layer 0.8 mm) with two plates 2.6 mm
///   apart 60 mm downstream (their gap 0.65 of a 4 mm cell): on 4 mm the
///   level went round the sphere alone, the plates on 4 mm cells, yet its
///   finest cells were its size's, so the run counted: the whole's drag
///   read 8.164 uN there for the 7.204 of a level round both, and a claim
///   held on it;
/// - a wheel on a moving floor, rolling, and a sphere 0.5 mm over one: the
///   shape is read half a cell in where it meets a moving face (`ink flow`'s
///   lattice), so the contact is another on other cells, and the wheel's
///   level was left at 2 of 8 places on 2 and on 4 mm (a claim on the
///   sphere read nothing on its grid of 4 mm and stepped to cells of 0.5
///   mm: 398 s for 70).
///
/// Each takes the level at every one, round every cell the 1 mm run put its
/// own round and the walls named here; and a flow whose 1 mm run takes none
/// (a cube at Reynolds 40) takes none on any, where cells of 2 and 4 mm
/// judged alone would (2026-11-29).
#[test]
fn a_level_of_its_own_is_round_the_same_walls_on_every_lattice_of_its_band() {
    // (ink flow's placement k: command.rs `shift`)
    let placed = |k: usize| -> [f64; 3] { std::array::from_fn(|a| (k as f64 / 1.220_744_084_605_759_5f64.powi(a as i32 + 1)).fract()) };
    let floor = "(faces (x (free 75mm/s 0 0)) (y (free 75mm/s 0 0)) (+z (free 75mm/s 0 0)) (-z (moving 75mm/s 0 0)))";
    let free = |u: f64| format!("(faces (x (free {u}mm/s 0 0)) (y (free {u}mm/s 0 0)) (z (free {u}mm/s 0 0)))");
    let flows: [(&str, String, &[[f64; 3]]); 4] = [
        (
            "a sphere and two plates",
            format!(
                "(def a (move (sphere 4) -30 0 0))\n(def p (move (box 20 16 6) 30 0 4.3))\n(def q (move (box 20 16 6) 30 0 -4.3))
(flow f (shape (subtract (move (box 144 48 48) 8 0 0) (min a (min p q)))) (fluid air) (res 1) (levels 2) {})",
                free(187.5)
            ),
            // on the sphere, between the plates and on each one's far face
            &[[-34.0, 0.0, 0.0], [-26.0, 0.0, 0.0], [30.0, 0.0, 0.0], [21.0, 7.0, 0.0], [30.0, 0.0, 7.3], [30.0, 0.0, -7.3], [40.0, 0.0, 4.3]],
        ),
        (
            "a wheel rolling on a moving floor",
            format!(
                "(def w (move (cylinder-y 6 4) 0 0 6))
(flow f (shape (subtract (move (box 96 48 32) 16 0 16) w)) (fluid air) (res 1) (levels 2) {floor}
  (moving-wall (region (- w 0.5)) (spin 0 -12.5 0) (about 0 0 6)))"
            ),
            // its contact, and the wedge before and behind it
            &[[0.0, 0.0, 0.25], [-3.0, 0.0, 0.25], [3.0, 0.0, 0.25], [0.0, 1.9, 0.25]],
        ),
        (
            "a sphere 0.5 mm over a moving floor",
            format!("(def w (move (sphere 5) 0 0 5.5))\n(flow f (shape (subtract (move (box 96 48 32) 16 0 16) w)) (fluid air) (res 1) (levels 2) {floor})"),
            &[[0.0, 0.0, 0.25], [-2.0, 0.0, 0.25], [2.0, 0.0, 0.25]],
        ),
        ("a cube at Reynolds 40", format!("(def b (box 8 8 8))\n(flow f (shape (subtract (move (box 112 48 48) 24 0 0) b)) (fluid air) (res 1) (levels 2) {})", free(75.0)), &[]),
    ];
    for (name, src, walls) in &flows {
        let mut d = load_with_std(src).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let ctx = d.ctx(&[], 0.0).unwrap();
        let (answer, held) = ink::flow::level_taken(&mut d, &ctx, "f", 1.0, [0.0; 3], None).unwrap();
        let round = match &answer {
            ink::flow::LevelAs::Round(cells) => Some(cells.clone()),
            ink::flow::LevelAs::Left => None,
        };
        assert_eq!(round.is_some(), !walls.is_empty(), "{name}: on 1 mm cells");
        assert!(walls.iter().all(|p| held.as_ref().unwrap().holds(*p)), "{name}: the 1 mm run's level is not round every wall named");
        for h in [0.5, 1.0, std::f64::consts::SQRT_2, 2.0, 4.0] {
            for k in 0..8 {
                let (told, cells) =
                    ink::flow::level_taken(&mut d, &ctx, "f", h, placed(k), Some(answer.clone())).unwrap_or_else(|e| panic!("{name}, {h} mm cells, place {k}: {}", e.message));
                assert_eq!(told, answer, "{name}, {h} mm cells, place {k}");
                let Some(round) = &round else {
                    assert!(cells.is_none(), "{name}: a level on {h} mm cells, place {k}, where the 1 mm run took none");
                    continue;
                };
                let cells = cells.unwrap_or_else(|| panic!("{name}: no level on {h} mm cells, place {k}"));
                assert!((cells.h - h / 2.0).abs() < 1e-12, "{name}, {h} mm cells: a level of {} mm", cells.h);
                let missed: Vec<&[f64; 3]> = walls.iter().filter(|p| !cells.holds(**p)).collect();
                assert!(missed.is_empty(), "{name}, {h} mm cells, place {k}: its level does not hold the walls at {missed:?}");
                let out = round.middles().filter(|p| !cells.holds(*p)).count();
                assert_eq!(out, 0, "{name}, {h} mm cells, place {k}: {out} of the {} cells the 1 mm run put its level round are outside it", round.count());
            }
        }
    }
    // (judged alone, the cube's runs on 2 and 4 mm take one)
    let mut d = load_with_std(&flows[3].1).unwrap();
    let ctx = d.ctx(&[], 0.0).unwrap();
    assert!([2.0, 4.0].iter().all(|&h| ink::flow::level_taken(&mut d, &ctx, "f", h, [0.0; 3], None).unwrap().1.is_some()));
}

#[test]
fn duplicate_port_names_are_refused() {
    let e = refused(
        "(def pipe (max (- (len2 y z) 2) (- (abs x) 4)))
(flow p (shape pipe) (fluid oil) (res 0.5) (inlet a (region (+ x 3.5)) (pressure 20Pa)) (outlet a (region (- 3.5 x))))",
    );
    assert!(e.contains("two ports named 'a'"), "{e}");
}
