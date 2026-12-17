//! The third-order cumulants' sensor and limiter, the chimera transform, and the stored moments.

use super::*;

/// The third-order cumulant combinations the K17 rates relax (the pairs'
/// sums and differences and C_111), each a field the next step's sensor
/// reads at the neighbours (`sensor`), and after them each one's running
/// mean (`MEMORY`), which its limiter reads at the node (`LIMITER`).
pub const SENSOR: usize = 7;

/// A node's K17 terms (its third-order rates o3, o4, o5 and fourth-order
/// targets' factors fa, fb) blended toward the 2015 cumulant (rates 1, no
/// targets) by how far its third-order cumulants are from smooth on the
/// grid: Jameson, Schmidt and Turkel's (1981) sensor, per combination C and
/// face-neighbour axis |C+ - 2 C + C-| / (|C+| + 2 |C| + |C-| + lambda)
/// (the neighbours' C from the last step, lambda the limiter's), the
/// largest, at most 1. Smooth fields read near 0, a
/// grid-scale zigzag 1.
/// An axis is not read without a fluid neighbour on both sides or with a
/// neighbour a wall closes (no port's), nor is a node with a closed link:
/// a wall's cumulants are its closure's (read, the duct read -2.08% at
/// Reynolds 300 against -1.61%). A port's are what passes through it, and
/// are read: unread, the example manifold's narrowest branch (6 cells
/// across, tau 0.5018) rang at its outlet's edge and never settled.
/// Why: near tau 1/2 K17's third-order rates go to nothing (Geier, Pasquali
/// and Schoenherr 2017), and in a square cylinder's wake at Reynolds
/// 22,000 (16 cells a side) its cumulants burst, Cd swinging +38 / -28.
/// With the sensor: no bursts (uniform, 150 times the stream's passage: Cd
/// 2.86 +- 0.31, its rms 1.19 against 7.35 without; the published LES
/// 1.7-2.8). Water
/// through a square duct 8 cells across at Reynolds 150 reads -1.0% with
/// no sensor, -1.3% with it (the cumulants' own profile is a few cells
/// across), -1.6% where it also read a wall node's neighbours.
pub(super) fn sensor(s: &mut String) {
    let cs = ["mk210 + mk012", "mk201 + mk021", "mk120 + mk102", "mk210 - mk012", "mk201 - mk021", "mk120 - mk102", "mk111"];
    let lam = lit(LIMITER);
    writeln!(s, "  var jw = 0.0;").unwrap();
    for nm in ["x", "y", "z"] {
        writeln!(s, "  let rd{nm} = lm{nm} != id && lp{nm} != id && !walled(lm{nm}) && !walled(lp{nm});").unwrap();
    }
    for (j, c) in cs.iter().enumerate() {
        let i = Q + j;
        let im = Q + SENSOR + j;
        writeln!(s, "  let jc{j} = {c}; b{i}[id] = jc{j}; b{im}[id] = mix(a{im}[id], jc{j}, {});", lit(MEMORY)).unwrap();
        writeln!(s, "  let gr{j} = clamp((abs(jc{j}) - abs(a{im}[id])) / (abs(jc{j}) + {lam}), 0.0, 1.0);").unwrap();
        for nm in ["x", "y", "z"] {
            writeln!(
                s,
                "  if (rd{nm}) {{ let cp = a{i}[lp{nm}]; let cm = a{i}[lm{nm}]; jw = max(jw, abs(cp - 2.0 * jc{j} + cm) / (abs(cp) + 2.0 * abs(jc{j}) + abs(cm) + {lam})); }}"
            )
            .unwrap();
        }
    }
    // a node with a closed link (a wall, a port, a box face) is not read
    // (an off-grid pipe lost 0.4% more flow, -2.17% against -1.80%, where
    // its wall nodes were)
    writeln!(s, "  if ((k & 3u) == 2u) {{ jw = 0.0; }}").unwrap();
    writeln!(s, "  jw = min(jw, 1.0); o3 = mix(o3, 1.0, jw); o4 = mix(o4, 1.0, jw); o5 = mix(o5, 1.0, jw); fa = fa * (1.0 - jw); fb = fb * (1.0 - jw);").unwrap();
}

/// The third-order cumulants' limiter. Near tau 1/2 their rates go to
/// nothing, which makes the diffusion accurate and a bounce-back wall hold
/// its place, and lets them grow. A rate goes toward 1 by how far its
/// cumulant has risen past its own running mean, (|C| - |C_mean|) / (|C| +
/// lambda), at least 0: none in a steady flow, walls and all; all of it as
/// a flow starts from rest (the mean starts at 0) or a burst outruns the
/// mean.
/// Geier et al. (2017, section 6, its default lambda) take it by size,
/// |C| / (|C| + lambda), which takes a resolved flow's steady cumulants
/// too: water through a square duct 8 cells across at Reynolds 150 carried
/// 8.8% too little (8.3% of it from the wall nodes, the rest from inside).
/// By the step-to-step growth instead, a square cylinder's wake at
/// Reynolds 22,000 diverged by step 1,360; by the departure from the mean
/// either way, d / (d + lambda), heated and conjugate laminar flows never
/// settled. By size still at a node a port or a moving wall drives (`edge`,
/// which takes the two-step mean of its stress too), whose cumulants its
/// closure sets: without it a turbulent pipe's friction read 14% high in
/// its last diameter before the outlet, and a lid-driven cavity at
/// Reynolds 22,000 (64 cells) gained energy through its lid, its speed 7.5
/// times the lid's by step 18,000, until it diverged; its third-order
/// cumulants grew only 2.4 times meanwhile, so no cap on them told it from
/// a steady flow's (theirs reach 4.4e-3, a start's 7.4e-3, the cavity's
/// 1.2e-2 only at 5 times the lid's speed), nor did taking the rates to 1
/// where a node outran 0.1 cells a step. Also the sensor's floor.
pub(super) const LIMITER: f64 = 0.001;

/// The share of a step's cumulant the running mean takes (`SENSOR`): a mean
/// over about 100 steps. Over 10 (0.1) a dipole at a moving wall read 1.8%
/// from a still one's and three refinement levels' mass drifted 1.2e-3 in
/// 2000 steps; kept in the arrays the sensor reads its neighbours' from
/// (its neighbours' means, not their last step's), a laminar flow round a
/// heated plate held a slow oscillation and never settled.
const MEMORY: f64 = 0.01;

/// The bulk (trace) relaxation rate: 1, as Geier et al. and VirtualFluids
/// take it. For it their parametrization holds where omega passes 7/4
/// (lbmpy notes it; past it one rate leaves (0, 2) and the lattice is
/// linearly unstable, a mode growing 6 times a step at tau 0.65), so a node
/// takes it only there: the low viscosity it was derived for. (A lower bulk
/// rate widens that range, under 1/4 to every omega in [1, 2), but a bulk
/// viscosity that high overdamps sound, and the pressure ports, which let
/// it out, misbehave: a turbulent pipe's outlet diverged.)
pub(super) const BULK: f64 = 1.0;

/// The stress deviator's independent components as a record keeps them
/// (`R_S`, `R_WI`): xx, yy, xy, xz, yz (zz is -(xx + yy)).
pub(super) const SHEAR: [&str; 5] = ["xx", "yy", "xy", "xz", "yz"];

/// The variable holding the population of direction c in the chimera
/// transform's values named `p` (`chimera`).
pub(super) fn pop(p: &str, c: [i32; 3]) -> String {
    let n = |v: i32| ["m", "z", "p"][(v + 1) as usize];
    format!("{p}g{}{}{}", n(c[0]), n(c[1]), n(c[2]))
}

/// One line of the backward chimera transform: the central moments of
/// orders 0, 1, 2 along `axis` (`from`) to the three values at c = -1, 0, 1
/// along it (`to`), less their rest values: the line's rest zeroth moment
/// is `rest` (its second, a third of it).
pub(super) struct Line {
    pub(super) axis: usize,
    pub(super) rest: f64,
    pub(super) from: [String; 3],
    pub(super) to: [String; 3],
}

/// The backward chimera transform (Geier et al. 2015, appendix J), x then y
/// then z: from the central moments k{ex}{ey}{ez} (`collide`) through
/// values named by their transformed axes (x: m, z, p for c_x = -1, 0, 1;
/// y and z likewise) to the populations (`pop`). A line's rest zeroth
/// moment is the product of the rest state's along its other axes: per
/// component c already transformed its weight's factor `d3q27::w1`, per
/// exponent e not yet transformed mu(e) (1, 0, 1/3).
pub(super) fn chimera(p: &str) -> Vec<Line> {
    let mu = [1.0, 0.0, 1.0 / 3.0];
    let cn = ["m", "z", "p"];
    // a value's name: per axis, its component (transformed) or exponent
    let name = |t: [bool; 3], v: [usize; 3]| -> String {
        if t.iter().all(|&x| !x) {
            format!("{p}k{}{}{}", v[0], v[1], v[2])
        } else if t.iter().all(|&x| x) {
            format!("{p}g{}{}{}", cn[v[0]], cn[v[1]], cn[v[2]])
        } else {
            let part = |a: usize| if t[a] { cn[v[a]].to_string() } else { v[a].to_string() };
            format!("{p}h{}{}{}", part(0), part(1), part(2))
        }
    };
    let mut out = vec![];
    for axis in 0..3 {
        let before: [bool; 3] = std::array::from_fn(|a| a < axis);
        let after: [bool; 3] = std::array::from_fn(|a| a <= axis);
        let others: Vec<usize> = (0..3).filter(|&a| a != axis).collect();
        for o0 in 0..3 {
            for o1 in 0..3 {
                let mut v = [0; 3];
                v[others[0]] = o0;
                v[others[1]] = o1;
                let rest: f64 = others.iter().map(|&a| if before[a] { crate::d3q27::w1(v[a] as i32 - 1) } else { mu[v[a]] }).product();
                let from = std::array::from_fn(|e| {
                    let mut x = v;
                    x[axis] = e;
                    name(before, x)
                });
                let to = std::array::from_fn(|c| {
                    let mut x = v;
                    x[axis] = c;
                    name(after, x)
                });
                out.push(Line { axis, rest, from, to });
            }
        }
    }
    out
}

/// At a node by a wall of the field (its record's R_W bit 0), its viscous
/// stress over its density into R_WI: the deviator of sigma = -(1 - om /
/// 2) a, a the central second moments' non-equilibrium before the
/// collision, about the velocity with half the force, om the fluid's
/// viscosity's and the subgrid model's (Krueger, Varnik and Raabe 2009, eq.
/// 21; Guo's forcing: a flow accelerating uniformly, with no strain, has
/// none, `a_flow_with_no_strain_has_no_stress`). Its xx, yy, xy, xz, yz (zz
/// is -(xx + yy)).
///
/// Where the wall law holds the node (`wall_law`), the law's stress instead,
/// which that wrote.
pub(super) fn wall_stress(s: &mut String) {
    writeln!(s, "  if (gb && (bitcast<u32>(rget(gk, {R_W}u)) & 1u) != 0u && bitcast<u32>(rget(gk, {R_L}u)) == 0u) {{\n    let hs = -(1.0 - 0.5 * om) / rho;").unwrap();
    for (slot, n) in SHEAR.iter().enumerate() {
        let dev = if n.as_bytes()[0] == n.as_bytes()[1] { format!("(a{n} - tr)") } else { format!("a{n}") };
        writeln!(s, "    rset(gk, {}u, hs * {dev});", R_WI + slot).unwrap();
    }
    s.push_str("  }\n");
}

/// Statements giving `drho`, `ux`, `uy`, `uz` of cell `id` from its stored
/// (post-collision) populations: density is conserved by the collision, and
/// the momentum gains the force F = rho g: the velocity, (j + F/2) / rho
/// before, is (j* - F/2) / rho after (a port's included: its equilibrium's
/// velocity).
pub(super) fn moments_stored(g: &Grid, s: &mut String) {
    let all: Vec<String> = (0..Q).map(|i| format!("a{i}[id]")).collect();
    writeln!(s, "  let drho = {};\n  let ri = 1.0 / (1.0 + drho);", all.join(" + ")).unwrap();
    let [gx, gy, gz] = g.accel();
    let a = |i: usize| format!("a{i}[id]");
    writeln!(s, "  let ux = ({}) * ri - 0.5 * {gx}; let uy = ({}) * ri - 0.5 * {gy}; let uz = ({}) * ri - 0.5 * {gz};", moment(0, a), moment(1, a), moment(2, a)).unwrap();
}
