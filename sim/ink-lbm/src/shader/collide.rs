//! The collision: the cumulant relaxation in double-float (`DF64`), with the sigma model.

use super::*;

/// The sigma model's constant (Nicoud et al. 2011: C_sigma 1.5, as in AVBP),
/// the filter width one cell.
pub(super) const C_SIGMA: f64 = 1.5;

/// The sigma model's differential operator (WGSL).
pub(super) const SIGMA_OP: &str = "/// The sigma model's operator D = s3 (s1 - s2) (s2 - s3) / s1^2 of the velocity gradient with
/// columns a, b, c (s1 >= s2 >= s3 its singular values; Nicoud et al. 2011, appendix method B
/// for the largest, then the others from tr G - l1 and det G / l1, G = g^T g, so that s3 =
/// |det g| / (s1 s2) is exactly 0 where a row or column of g is: any 2D or two-component flow).
/// Scaled by the largest entry first (D is linear in g).
fn sigma_op(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> f32 {
  let sc = max(max(max(abs(a.x), abs(a.y)), max(abs(a.z), abs(b.x))), max(max(abs(b.y), abs(b.z)), max(abs(c.x), max(abs(c.y), abs(c.z)))));
  if (sc <= 0.0) { return 0.0; }
  let m = mat3x3<f32>(a / sc, b / sc, c / sc);
  let g = transpose(m) * m;
  let i1 = g[0].x + g[1].y + g[2].z;
  let t2 = dot(g[0], g[0]) + dot(g[1], g[1]) + dot(g[2], g[2]);
  let i2 = 0.5 * (i1 * i1 - t2);
  let dm = determinant(m);
  let i3 = dm * dm;
  let a1 = i1 * i1 / 9.0 - i2 / 3.0;
  let a2 = i1 * i1 * i1 / 27.0 - i1 * i2 / 6.0 + i3 / 2.0;
  var l1 = i1 / 3.0;
  if (a1 > 0.0) { l1 = i1 / 3.0 + 2.0 * sqrt(a1) * cos(acos(clamp(a2 / (a1 * sqrt(a1)), -1.0, 1.0)) / 3.0); }
  if (l1 <= 0.0) { return 0.0; }
  let s = max(i1 - l1, 0.0);
  let p = i3 / l1;
  let l2 = 0.5 * (s + sqrt(max(s * s - 4.0 * p, 0.0)));
  var l3 = 0.0;
  if (l2 > 0.0) { l3 = p / l2; }
  let s1 = sqrt(l1); let s2 = sqrt(l2); let s3 = sqrt(max(l3, 0.0));
  return sc * s3 * (s1 - s2) * (s2 - s3) / (s1 * s1);
}
";

/// Double-f32 arithmetic (Dekker 1971): a value as the pair hi + lo of
/// f32s, |lo| at most half an ulp of hi, near twice f32's digits on any
/// device (WGSL has no f64 on Metal, nor on many GPUs).
///
/// Why the step needs it: a steady flow repeats its step, so each step's
/// roundings repeat, and they add up over the time it takes to settle. An
/// off-grid pipe at tau 0.501 (`an_off_grid_pipe_holds_its_flow_to_reynolds_1000`)
/// read -1.493% of its flow on an RTX 3080, -1.349% on lavapipe and -1.303%
/// on a Radeon iGPU in f32 (each compiler fuses and rounds the step's sums
/// its own way: its body force adds 4e-7 a step to a speed of 0.04, whose
/// f32 spacing is 4e-9), and -1.55433% on all three in f64. What the
/// answer needs (measured, f64 against f32 a part at a time): each
/// population stored as hi + lo (f32 alone costs 0.035 points); the
/// density, velocity and forward transform in double precision (each in
/// f32 brought the spread back); the collision's increment, small, in
/// f32, added to hi + lo exactly, its stress and omega in double-f32 and
/// its moments to the second held exact (`collide`). With these, -1.55433,
/// -1.55433 and -1.55432% on the three, at 507 M cell updates a second on
/// the 3080 for f32's 1399 (1.6 M cells).
///
/// Each step's result goes through `gd`, which xors its bits with
/// `u.collect.w`, a uniform the host keeps 0: the compiler cannot see
/// through it, so it can neither fuse a product into a sum (FMA, which
/// each device takes where it likes) nor fold an error term: Mesa folds
/// f32(x - f64(f32(x))) to 0, and the same algebra takes TwoSum's (s - a)
/// - b to 0.
pub(super) const DF64: &str = "fn gd(x: f32) -> f32 { return bitcast<f32>(bitcast<u32>(x) ^ u.collect.w); }
fn dd_ts(a: f32, b: f32) -> vec2<f32> { let s = gd(a + b); let bb = gd(s - a); return vec2<f32>(s, gd(gd(a - gd(s - bb)) + gd(b - bb))); }
fn dd_fs(a: f32, b: f32) -> vec2<f32> { let s = gd(a + b); return vec2<f32>(s, gd(b - gd(s - a))); }
fn dd_split(a: f32) -> vec2<f32> { let c = gd(4097.0 * a); let h = gd(c - gd(c - a)); return vec2<f32>(h, gd(a - h)); }
fn dd_tp(a: f32, b: f32) -> vec2<f32> {
  let p = gd(a * b); let x = dd_split(a); let y = dd_split(b);
  return vec2<f32>(p, gd(gd(gd(gd(gd(x.x * y.x) - p) + gd(x.x * y.y)) + gd(x.y * y.x)) + gd(x.y * y.y)));
}
fn dd_acc(a: vec2<f32>, b: f32) -> vec2<f32> { let t = dd_ts(a.x, b); return vec2<f32>(t.x, gd(a.y + t.y)); }
fn dd_add(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> { let s = dd_ts(a.x, b.x); return dd_fs(s.x, gd(s.y + gd(a.y + b.y))); }
fn dd_sub(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> { return dd_add(a, -b); }
fn dd_addf(a: vec2<f32>, b: f32) -> vec2<f32> { let s = dd_ts(a.x, b); return dd_fs(s.x, gd(s.y + a.y)); }
fn dd_mulf(a: vec2<f32>, b: f32) -> vec2<f32> { let p = dd_tp(a.x, b); return dd_fs(p.x, gd(p.y + gd(a.y * b))); }
fn dd_mul(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> { let p = dd_tp(a.x, b.x); return dd_fs(p.x, gd(p.y + gd(gd(a.x * b.y) + gd(a.y * b.x)))); }
fn dd_recip(a: vec2<f32>) -> vec2<f32> { let y = 1.0 / a.x; let e = dd_addf(-dd_mulf(a, y), 1.0); return dd_addf(vec2<f32>(y, 0.0), gd(y * e.x)); }
";

/// `v` as a double-f32 literal (`DF64`).
fn dd_lit(v: f64) -> String {
    let h = v as f32;
    format!("vec2<f32>({}, {})", lit(h as f64), lit((v - h as f64) as f32 as f64))
}

/// The populations' moments and the collision, writing b{i}[id].
///
/// The cumulant collision (Geier, Schoenherr, Pasquali and Krafczyk 2015,
/// Comput. Math. Appl. 70, 507) with the rates and fourth-order targets of
/// Geier, Pasquali and Schoenherr (2017, J. Comput. Phys. 348, 862) that
/// make its diffusion fourth-order accurate at low viscosity, as
/// VirtualFluids' K17 takes them. The moments are central (about the
/// moving fluid's velocity u) and from the fourth order on cumulants:
/// - the stress's deviator relaxes at omega = 1 / tau, which sets the
///   viscosity, with the correction of D3Q27's diagonal moments' Galilean
///   error (Geier et al. 2015, appendix H); its trace at once (a bulk
///   viscosity that damps sound);
/// - the third-order cumulants at rates omega_3, 4, 5 of omega, which go
///   to 0 as tau nears 1/2: taken back toward 1 where they are not smooth
///   on the grid (`sensor`), as they rise past their own running mean, and
///   at a node a port or a moving wall drives as they grow (`LIMITER`);
/// - the fourth-order cumulants to targets proportional to the strain
///   (their A and B), the fifth and sixth to zero.
///
/// So it is Galilean invariant on D3Q27 where ink's projected collision on
/// D3Q19 was not: a uniform stream near tau 1/2 is linearly stable under it
/// in every direction up to lattice speed 0.1 (`d3q27`). And a laminar flow near tau 1/2
/// keeps its flow: with every rate past the second at 1 (the plain
/// cumulant, or a regularized collision) the diffusion's truncation error,
/// relative to the viscous term, grows as 1 / (tau - 1/2), invisible in a
/// plane channel's quadratic profile and not in a square duct's: water at
/// Reynolds 150 (tau 0.5038) carried 30% too little; under this one, 1.3%
/// (`sensor`, `LIMITER`).
///
/// Computed in the populations' deviations from rest (fp32 holds those to
/// their own precision), by Geier et al.'s "chimera" transform, one axis
/// at a time, each line's rest value K carried so that only deviations are
/// summed (their appendix J).
///
/// A node a port's links reach takes the mean of its shear stress after
/// this collision and the last (kept in its record): its port links,
/// bounced back, return its normal stress unchanged, so near tau 1/2 the
/// collision only flips that stress's sign each step, and the flipping
/// stress drove the node's velocity until the flow diverged (a plug flow
/// into a pressure port, from rest). The two-step mean has no such mode,
/// and is the stress itself wherever it changes slowly: steady, exactly.
/// (Relaxing the edge's shear at once instead, its viscosity that of tau
/// 1, read a creeping oil bore's pressure 17% high.) A node a moving
/// wall's links reach takes the same mean (`WALL_FRAME`).
///
/// The body force F = rho g: the velocity is (j + F / 2) / rho, the
/// moments are central about it, and after the collision the first central
/// moment is F / 2 (it was -F / 2): the momentum gains F, and the stress's
/// non-equilibrium measured about that velocity is Guo, Zheng and Shi's
/// (2002) in central moments; the third-order moments take the force's
/// share F_a prod_b mu(e_b) (the first-order Hermite term's) by Guo's (1 -
/// w / 2) for their rate w (Fei and Luo 2017), so a fluid at rest under
/// gravity has no stress. `moments_stored` reads the velocity back.
///
/// The viscosity is the fluid's plus a subgrid eddy viscosity, the sigma
/// model (Nicoud et al. 2011): nu_t = (C dx)^2 s3 (s1 - s2) (s2 - s3) /
/// s1^2, s1 >= s2 >= s3 the singular values of the velocity gradient, C
/// 1.5 (`sigma_op`). It is zero for any two-dimensional or two-component
/// flow (pure shear, solid rotation, a cylinder's wake), for axisymmetric
/// or isotropic expansion, and falls as y^3 at a wall. The gradient is
/// central differences of the six face neighbours' velocities at this step
/// (`velocity`'s pass), one-sided (the node's own) where the streaming
/// pulls from no neighbour (a wall, however thin, a box face that is not
/// periodic, a port), as Musubi does at solid ones. In a wall-modelled
/// channel at Re_tau 1000 it carries the resolved stress the wall needs,
/// where the shear-improved Smagorinsky model ran unstable or out of
/// balance; Vreman's model, which did too, killed a cylinder's shedding at
/// Reynolds 100.
pub(super) fn collide(g: &Grid, s: &mut String) {
    let (v0, v1, v2) = (V0, V0 + 1, V0 + 2);
    // each population as its pair (`DF64`)
    for i in 0..Q {
        writeln!(s, "  var F{i} = vec2<f32>(f{i}, l{i});").unwrap();
    }
    if g.gain {
        // the density the levels' edges missed, at rest (`refine::Ledger`)
        s.push_str("  let gn = gain[0];\n");
        for i in 0..Q {
            writeln!(s, "  F{i} = dd_addf(F{i}, {} * gn);", lit(w(i))).unwrap();
        }
    }
    if g.held || g.wall_moving || g.moving.contains(&true) {
        // a closed flow's mass held (`Lbm::hold_mass`): each population
        // w_i + f_i scaled
        s.push_str("  if (u.mass != 0.0) {\n");
        for i in 0..Q {
            writeln!(s, "    F{i} = dd_addf(F{i}, u.mass * ({} + f{i}));", lit(w(i))).unwrap();
        }
        s.push_str("  }\n");
    }
    let sum = |terms: Vec<(i32, usize)>| -> String {
        terms.iter().fold("vec2<f32>(0.0)".to_string(), |acc, (sg, i)| if *sg > 0 { format!("dd_add({acc}, F{i})") } else { format!("dd_sub({acc}, F{i})") })
    };
    writeln!(s, "  let Drho = {};", sum((0..Q).map(|i| (1, i)).collect())).unwrap();
    let [gx, gy, gz] = g.accel();
    for (a, nm) in ["x", "y", "z"].iter().enumerate() {
        let terms = C.iter().enumerate().filter(|(_, c)| c[a] != 0).map(|(i, c)| (c[a], i)).collect();
        writeln!(s, "  let J{nm} = {};", sum(terms)).unwrap();
    }
    writeln!(
        s,
        "  let Ri = dd_recip(dd_addf(Drho, 1.0));
  let Ux = dd_addf(dd_mul(Jx, Ri), 0.5 * {gx});
  let Uy = dd_addf(dd_mul(Jy, Ri), 0.5 * {gy});
  let Uz = dd_addf(dd_mul(Jz, Ri), 0.5 * {gz});
  let drho = Drho.x; let ri = Ri.x; let ux = Ux.x; let uy = Uy.x; let uz = Uz.x;
  let rho = 1.0 + drho;
  b{v0}[id] = ux; b{v1}[id] = uy; b{v2}[id] = uz;",
        v0 = V0,
        v1 = V0 + 1,
        v2 = V0 + 2,
    )
    .unwrap();
    let forced = g.forced;
    if forced {
        writeln!(s, "  let fx = rho * {gx}; let fy = rho * {gy}; let fz = rho * {gz};").unwrap();
    }
    let u = ["ux", "uy", "uz"];
    let uu_dd = ["Ux", "Uy", "Uz"];
    // the central moments before the collision, less the rest state's:
    // the forward chimera transform, z then y then x, in double-f32
    for (i, c) in C.iter().enumerate() {
        writeln!(s, "  let {} = F{i};", pop("M", *c)).unwrap();
    }
    for nm in uu_dd {
        writeln!(s, "  let {nm}2 = dd_mul({nm}, {nm});").unwrap();
    }
    for line in chimera("M").iter().rev() {
        let [k0, k1, k2] = &line.from;
        let [m, z, p] = &line.to;
        let (uu, kk) = (uu_dd[line.axis], dd_lit(line.rest));
        writeln!(
            s,
            "  let {k0} = dd_add(dd_add({m}, {z}), {p});
  let {k0}d = dd_sub({p}, {m}); let {k0}s = dd_add({k0}, {kk});
  let {k1} = dd_sub({k0}d, dd_mul({uu}, {k0}s));
  let {k2} = dd_add(dd_sub(dd_add({p}, {m}), 2.0 * dd_mul({uu}, {k0}d)), dd_mul({uu}2, {k0}s));"
        )
        .unwrap();
    }
    // each in f32 for the collision (`mk{e}`), and the stress's
    // non-equilibrium, the central second moments less rho / 3 on the
    // diagonal, about the velocity with half the force (Guo's): a_ab =
    // sum_i c_a c_b f_i - delta_ab drho / 3 - rho u_a u_b + (u_a F_b + u_b
    // F_a) / 2, which is the transform's second moment less drho / 3
    for e in (0..27).map(|k| [k % 3, (k / 3) % 3, k / 9]) {
        writeln!(s, "  let mk{0}{1}{2} = Mk{0}{1}{2}.x;", e[0], e[1], e[2]).unwrap();
    }
    for (n, e) in ["200", "020", "002"].iter().enumerate() {
        let a = ["xx", "yy", "zz"][n];
        writeln!(s, "  let A{a} = dd_sub(3.0 * Mk{e}, Drho); let a{a} = A{a}.x / 3.0;").unwrap();
    }
    s.push_str("  let axy = mk110; let axz = mk101; let ayz = mk011;\n");
    // the gradient's columns d u / d x_a from the face neighbours the
    // streaming pulls from (`Link::Pull`: fluid, in the box or across a
    // periodic face, no wall between); where it pulls from none, the
    // one-sided difference with the node itself
    s.push_str("  let gk = k >> 2u; let gb = (k & 3u) == 2u;\n");
    for (a, nm) in ["x", "y", "z"].iter().enumerate() {
        let mut dp = [0; 3];
        dp[a] = 1;
        let dm = neg(dp);
        // the link bringing c_j pulls from x - c_j
        let (jm, jp) = (crate::d3q27::dir(dp), crate::d3q27::dir(dm));
        writeln!(
            s,
            "  let lm{nm} = select({}, id, gb && rget(gk, {}u) != {}); let lp{nm} = select({}, id, gb && rget(gk, {}u) != {});
  let g{nm} = (vec3<f32>(a{v0}[lp{nm}], a{v1}[lp{nm}], a{v2}[lp{nm}]) - vec3<f32>(a{v0}[lm{nm}], a{v1}[lm{nm}], a{v2}[lm{nm}])) * select(0.5, 1.0, lm{nm} == id || lp{nm} == id);",
            at(Link::Pull.source(dp).unwrap()),
            R_Q + jm - 1,
            lit(Link::Pull.code() as f64),
            at(Link::Pull.source(dm).unwrap()),
            R_Q + jp - 1,
            lit(Link::Pull.code() as f64),
        )
        .unwrap();
    }
    writeln!(
        s,
        "  var nut = {cs2} * sigma_op(gx, gy, gz);{layer}
  let omd = dd_recip(dd_addf(vec2<f32>(u.tau, 0.0), 3.0 * nut)); let om = omd.x; let om2 = dd_addf(omd, -2.0).x;
  let tr = (axx + ayy + azz) / 3.0;",
        cs2 = lit(C_SIGMA * C_SIGMA),
        layer = if g.layer {
            // the wall-model layer's eddy viscosity: the inner layer's of
            // two-layer wall models (Balaras, Benocci and Piomelli 1996;
            // Cabot and Moin 2000; Wang and Moin 2002, kappa 0.41, A 19),
            // nu_t = kappa d u_tau (1 - exp(-d+ / A))^2 with the law node's
            // u_tau: its stress nu_t dU/dy is the law's u_tau^2 in the log
            // layer, which near tau 1/2 only resolved eddies carried
            "\n  let wr = wmr[id];
  if (wr != 0u) {
    let sxy = 0.5 * (gy.x + gx.y); let sxz = 0.5 * (gz.x + gx.z); let syz = 0.5 * (gz.y + gy.z);
    let ss = sqrt(2.0 * (gx.x * gx.x + gy.y * gy.y + gz.z * gz.z + 2.0 * (sxy * sxy + sxz * sxz + syz * syz)));
    let wut = rget(wr - 1u, R_UT_U); let wd = wmd[id]; let nuf = (u.tau - 0.5) / 3.0;
    let lm2 = min(0.1681 * wd * wd, 0.04); let yp = wd * wut / (nuf * 25.0); let dmp = 1.0 - exp(-yp * yp * yp);
    let hp = wut / (nuf * 19.0); let wl = 1.0 - exp(-hp * hp * hp);
    nut = mix(nut, lm2 * ss * dmp, wl);
  }
  if (gb && bitcast<u32>(rget(gk, R_L_U)) != 0u) { rset(gk, R_NU_U, (u.tau - 0.5) / 3.0 + nut); }"
                .replace("R_UT_U", &format!("{R_UT}u"))
                .replace("R_L_U", &format!("{R_L}u"))
                .replace("R_NU_U", &format!("{R_NU}u"))
        } else {
            String::new()
        },
    )
    .unwrap();
    wall_stress(s);
    s.push_str("  if (gb) {\n");
    for a in 0..5 {
        writeln!(s, "    rset(gk, {}u, rget(gk, {}u) + rget(gk, {}u));", R_WS + a, R_WS + a, R_WI + a).unwrap();
    }
    writeln!(s, "    rset(gk, {R_PI}u, rget(gk, {R_PI}u) + drho / 3.0);\n  }}").unwrap();
    if g.sources {
        // the state another level reads (`refine::SIDE`): density, velocity,
        // and the strain's combinations from the stress at this omega
        writeln!(
            s,
            "  let sl = src[id];
  if (sl != 0xffffffffu) {{
    let sb = sl * {n}u; side[sb] = drho; side[sb + 1u] = ux; side[sb + 2u] = uy; side[sb + 3u] = uz;
    side[sb + 4u] = -3.0 * om * axy * ri; side[sb + 5u] = -3.0 * om * axz * ri; side[sb + 6u] = -3.0 * om * ayz * ri;
    side[sb + 7u] = -1.5 * om * (axx - ayy) * ri; side[sb + 8u] = -1.5 * om * (axx - azz) * ri;
  }}",
            n = crate::refine::SIDE
        )
        .unwrap();
    }
    // The rates of the third-order cumulants and the fourth-order ones'
    // targets' factors A and B that make the diffusion fourth-order
    // accurate (Geier, Pasquali and Schoenherr 2017, eqs. 111-116, for a
    // bulk rate o2, as lbmpy writes them), where they hold: at a node whose
    // omega (its viscosity's and the subgrid model's) passes 7/4 (`K17`);
    // elsewhere every rate 1 and no targets, the cumulant collision of
    // Geier et al. 2015. And rho times the velocity gradient read from the
    // stress (their eqs. 27-32).
    writeln!(
        s,
        "  let o2 = {o2};
  let o3x = 8.0 * om2 * (o2 * (3.0 * om - 1.0) - 5.0 * om) / (8.0 * (5.0 - 2.0 * om) * om + o2 * (8.0 + om * (9.0 * om - 26.0)));
  let o4x = 8.0 * om2 * (om + o2 * (3.0 * om - 7.0)) / (o2 * (56.0 - 42.0 * om + 9.0 * om * om) - 8.0 * om);
  let o5x = 24.0 * om2 * (4.0 * om * om + om * o2 * (18.0 - 13.0 * om) + o2 * o2 * (2.0 + om * (6.0 * om - 11.0)))
    / (16.0 * om * om * (om - 6.0) - 2.0 * om * o2 * (216.0 + 5.0 * om * (9.0 * om - 46.0)) + o2 * o2 * (om * (3.0 * om - 10.0) * (15.0 * om - 28.0) - 48.0));
  let dab = (om - o2) * (o2 * (2.0 + 3.0 * om) - 8.0 * om);
  let fax = (4.0 * om * om + 2.0 * om * o2 * (om - 6.0) + o2 * o2 * (om * (10.0 - 3.0 * om) - 4.0)) / dab;
  let fbx = (4.0 * om * o2 * (9.0 * om - 16.0) - 4.0 * om * om - 2.0 * o2 * o2 * (2.0 + 9.0 * om * (om - 2.0))) / (3.0 * dab);
  let k17 = om > 1.75;
  var o3 = select(1.0, o3x, k17); var o4 = select(1.0, o4x, k17); var o5 = select(1.0, o5x, k17);
  var fa = select(0.0, fax, k17); var fb = select(0.0, fbx, k17);
  let dxx = -0.5 * om * (2.0 * axx - ayy - azz) - 1.5 * o2 * tr;
  let dyy = dxx + 1.5 * om * (axx - ayy);
  let dzz = dxx + 1.5 * om * (axx - azz);
  let dxy = -3.0 * om * axy; let dxz = -3.0 * om * axz; let dyz = -3.0 * om * ayz;",
        o2 = lit(BULK),
    )
    .unwrap();
    // second order: the deviator at om, the trace at o2, with the correction
    // of D3Q27's diagonal moments' Galilean error (Geier et al. 2015,
    // appendix H; 2017, eqs. 33-35); at a port's edge the deviator's mean
    // of this step's and the last's
    writeln!(
        s,
        "  let gxy = 3.0 * (1.0 - 0.5 * om) * (ux * ux * dxx - uy * uy * dyy);
  let gxz = 3.0 * (1.0 - 0.5 * om) * (ux * ux * dxx - uz * uz * dzz);
  let cxy = (1.0 - om) * (axx - ayy) - gxy;
  let cxz = (1.0 - om) * (axx - azz) - gxz;
  let ntr = (1.0 - o2) * tr - (1.0 - 0.5 * o2) * (ux * ux * dxx + uy * uy * dyy + uz * uz * dzz);
  var nxx = (cxy + cxz) / 3.0; var nyy = (cxz - 2.0 * cxy) / 3.0;
  var nxy = (1.0 - om) * axy; var nxz = (1.0 - om) * axz; var nyz = (1.0 - om) * ayz;"
    )
    .unwrap();
    for (slot, n) in SHEAR.iter().enumerate() {
        writeln!(s, "  if (edge != 0u) {{ let o = rget(edge - 1u, {r}u); rset(edge - 1u, {r}u, n{n}); n{n} = 0.5 * (n{n} + o); }}", r = R_S + slot).unwrap();
    }
    let th = lit(1.0 / 3.0);
    writeln!(
        s,
        "  let nzz = -(nxx + nyy);
  let nk000 = drho;
  let nk100 = -mk100; let nk010 = -mk010; let nk001 = -mk001;
  let nk200 = {th} * drho + nxx + ntr; let nk020 = {th} * drho + nyy + ntr; let nk002 = {th} * drho + nzz + ntr;
  let nk110 = nxy; let nk101 = nxz; let nk011 = nyz;"
    )
    .unwrap();
    // third order: cumulants are central moments; each pair's sum and
    // difference relaxed at o3, o4 (C_111 at o5); the force's share F_a
    // prod_b mu(e_b) (one exponent 1) by Guo's (1 - w / 2). Where the
    // third-order cumulants are not smooth on the grid, the 2015
    // cumulant's rates (`sensor`); each rate taken toward 1 as its
    // cumulant rises past its running mean, and at a node a port or a
    // moving wall drives as it grows past lambda (`LIMITER`)
    sensor(s);
    let lam = lit(LIMITER);
    s.push_str("  let driven = select(0.0, 1.0, edge != 0u);\n");
    let share = |e: [usize; 3]| -> String {
        let a = (0..3).find(|&a| e[a] == 1).unwrap();
        let m: f64 = (0..3).filter(|&b| b != a).map(|b| [1.0, 0.0, 1.0 / 3.0][e[b]]).product();
        if forced && m != 0.0 { format!("{} * f{}", lit(m), ["x", "y", "z"][a]) } else { "0.0".into() }
    };
    let k = |p: &str, e: [usize; 3]| format!("{p}k{}{}{}", e[0], e[1], e[2]);
    for (pair, (a, b)) in [([2, 1, 0], [0, 1, 2]), ([2, 0, 1], [0, 2, 1]), ([1, 2, 0], [1, 0, 2])].into_iter().enumerate() {
        writeln!(
            s,
            "  let sp{pair} = {} + {}; let sm{pair} = {} - {};
  let p{pair} = {ma} + {mb}; let q{pair} = {ma} - {mb};
  let wp{pair} = o3 + (1.0 - o3) * max(gr{pair}, driven * abs(p{pair}) / (abs(p{pair}) + {lam}));
  let wq{pair} = o4 + (1.0 - o4) * max(gr{qg}, driven * abs(q{pair}) / (abs(q{pair}) + {lam}));
  let pn{pair} = (1.0 - wp{pair}) * p{pair} + (1.0 - 0.5 * wp{pair}) * sp{pair};
  let qn{pair} = (1.0 - wq{pair}) * q{pair} + (1.0 - 0.5 * wq{pair}) * sm{pair};
  let {na} = 0.5 * (pn{pair} + qn{pair}); let {nb} = 0.5 * (pn{pair} - qn{pair});",
            share(a),
            share(b),
            share(a),
            share(b),
            ma = k("m", a),
            mb = k("m", b),
            na = k("n", a),
            nb = k("n", b),
            qg = pair + 3,
        )
        .unwrap();
    }
    writeln!(s, "  let w5 = o5 + (1.0 - o5) * max(gr6, driven * abs(mk111) / (abs(mk111) + {lam}));\n  let nk111 = (1.0 - w5) * mk111;").unwrap();
    // fourth order: the cumulants at their targets (rate 1), back to central
    // moments with the relaxed lower ones (Geier et al. 2017, eqs. 43-48,
    // 53-56); fifth and sixth: the cumulants at zero
    writeln!(
        s,
        "  let hq = (u.tau - 0.5) + 3.0 * nut;
  let nk220 = -hq * (dxx + dyy) * fa * {c2o3} + (((nk200 * nk020 + 2.0 * nk110 * nk110) * 9.0 + 3.0 * (nk200 + nk020)) * ri - drho * ri) / 9.0;
  let nk202 = -hq * (dxx + dzz) * fa * {c2o3} + (((nk200 * nk002 + 2.0 * nk101 * nk101) * 9.0 + 3.0 * (nk200 + nk002)) * ri - drho * ri) / 9.0;
  let nk022 = -hq * (dyy + dzz) * fa * {c2o3} + (((nk002 * nk020 + 2.0 * nk011 * nk011) * 9.0 + 3.0 * (nk002 + nk020)) * ri - drho * ri) / 9.0;
  let nk112 = -hq * dxy * fb * {th} + ((3.0 * nk002 + 1.0) * nk110 + 6.0 * nk101 * nk011) * ri / 3.0;
  let nk121 = -hq * dxz * fb * {th} + ((3.0 * nk020 + 1.0) * nk101 + 6.0 * nk110 * nk011) * ri / 3.0;
  let nk211 = -hq * dyz * fb * {th} + ((3.0 * nk200 + 1.0) * nk011 + 6.0 * nk110 * nk101) * ri / 3.0;
  let nk122 = (3.0 * (nk002 * nk120 + nk020 * nk102 + 4.0 * nk011 * nk111 + 2.0 * (nk101 * nk021 + nk110 * nk012)) + (nk120 + nk102)) * ri / 3.0;
  let nk212 = (3.0 * (nk002 * nk210 + nk200 * nk012 + 4.0 * nk101 * nk111 + 2.0 * (nk011 * nk201 + nk110 * nk102)) + (nk210 + nk012)) * ri / 3.0;
  let nk221 = (3.0 * (nk200 * nk021 + nk020 * nk201 + 4.0 * nk110 * nk111 + 2.0 * (nk101 * nk120 + nk011 * nk210)) + (nk021 + nk201)) * ri / 3.0;
  let nk222 = -((-4.0 * nk111 * nk111 - (nk200 * nk022 + nk020 * nk202 + nk002 * nk220)
      - 4.0 * (nk011 * nk211 + nk101 * nk121 + nk110 * nk112) - 2.0 * (nk120 * nk102 + nk210 * nk012 + nk201 * nk021)) * ri
    + (4.0 * (nk101 * nk101 * nk020 + nk011 * nk011 * nk200 + nk110 * nk110 * nk002) + 2.0 * (nk200 * nk020 * nk002) + 16.0 * nk110 * nk101 * nk011) * ri * ri
    - {th} * (nk022 + nk202 + nk220) * ri - (nk200 + nk020 + nk002) * ri / 9.0
    + (2.0 * (nk101 * nk101 + nk011 * nk011 + nk110 * nk110) + (nk002 * nk020 + nk002 * nk200 + nk020 * nk200) + {th} * (nk002 + nk020 + nk200)) * ri * ri * {c2o3}
    + ((drho * drho - drho) * ri * ri) / 27.0);",
        c2o3 = lit(2.0 / 3.0),
    )
    .unwrap();
    // The collision's increment in the moments, dk = nk - mk, in f32: it
    // is small, so f32 holds it to its own precision where nk alone would
    // round to drho's. The mass's none and the momentum's the force, as
    // they are; the rest from mk's pair; the stress's from its
    // non-equilibrium (nk200 is drho / 3 + nxx + ntr, mk200 drho / 3 +
    // axx), its deviator's -om a in double-f32. Near tau 1/2 the viscosity
    // is what is left of a after -om a, about 2 - om of it, so one
    // rounding of om a in common, a sum's or om's own (some compilers take
    // x / 3 as x times f32's 1/3), moves every cell's viscosity by 1e-5
    // and the off-grid pipe's flow by 1e-3 points of its 1.55%. (At a
    // port's edge its stress's two-step mean, in f32.)
    let fv = if forced { ["fx", "fy", "fz"] } else { ["0.0"; 3] };
    writeln!(
        s,
        "  let dk000 = 0.0; let dk100 = {}; let dk010 = {}; let dk001 = {};
  let o9 = dd_mul(omd, {ninth}); let dtr = ntr - tr; let at = edge != 0u;
  let dk200 = select(dtr - (gxy + gxz) / 3.0 - dd_mul(o9, dd_sub(dd_sub(2.0 * Axx, Ayy), Azz)).x, nxx + ntr - axx, at);
  let dk020 = select(dtr + (2.0 * gxy - gxz) / 3.0 - dd_mul(o9, dd_sub(dd_sub(2.0 * Ayy, Axx), Azz)).x, nyy + ntr - ayy, at);
  let dk002 = select(dtr + (2.0 * gxz - gxy) / 3.0 - dd_mul(o9, dd_sub(dd_sub(2.0 * Azz, Axx), Ayy)).x, nzz + ntr - azz, at);
  let dk110 = select(-dd_mul(omd, Mk110).x, nxy - axy, at); let dk101 = select(-dd_mul(omd, Mk101).x, nxz - axz, at); let dk011 = select(-dd_mul(omd, Mk011).x, nyz - ayz, at);",
        fv[0],
        fv[1],
        fv[2],
        ninth = dd_lit(1.0 / 9.0),
    )
    .unwrap();
    for e in (0..27).map(|k| [k % 3, (k / 3) % 3, k / 9]) {
        if e.iter().sum::<usize>() >= 3 {
            writeln!(s, "  let dk{0}{1}{2} = (nk{0}{1}{2} - Mk{0}{1}{2}.x) - Mk{0}{1}{2}.y;", e[0], e[1], e[2]).unwrap();
        }
    }
    // back to the populations' increments, one axis at a time (`chimera`):
    // the transform less its rest terms, linear in the moments
    for line in chimera("d") {
        let [k0, k1, k2] = &line.from;
        let uu = u[line.axis];
        let [m, z, p] = &line.to;
        writeln!(
            s,
            "  let {z} = {k0} * (1.0 - {uu} * {uu}) - {k2} - 2.0 * {uu} * {k1};
  let {p} = 0.5 * ({k2} + {k1} * (1.0 + 2.0 * {uu}) + {k0} * ({uu} * {uu} + {uu}));
  let {m} = 0.5 * ({k2} + {k1} * (2.0 * {uu} - 1.0) + {k0} * ({uu} * {uu} - {uu}));"
        )
        .unwrap();
    }
    // The increments' moments to the second, summed exactly, against what
    // the collision set them to (its mass's none, its momentum's the force,
    // its stress's dk_ab + u_a F_b + u_b F_a): f32's roundings of the
    // transform, each about 1e-7 of the stress's 2a, lean the way each
    // compiler fuses them, and are 1e-3 of the force's step and, near tau
    // 1/2, 1e-4 of the viscosity's share of the stress. What they miss goes
    // to the rest population and the pairs along each axis and diagonal,
    // each moment's own (the others' unchanged).
    let ax = ["x", "y", "z"];
    let fu = if forced { ["fx", "fy", "fz"] } else { ["0.0"; 3] };
    let mut moments: Vec<(String, String, Box<dyn Fn([i32; 3]) -> i32>)> = vec![("m".into(), "0.0".into(), Box::new(|_| 1))];
    for a in 0..3 {
        moments.push((ax[a].into(), ["dk100", "dk010", "dk001"][a].into(), Box::new(move |c: [i32; 3]| c[a])));
    }
    for (a, b) in [(0, 0), (1, 1), (2, 2), (0, 1), (0, 2), (1, 2)] {
        let e: [usize; 3] = std::array::from_fn(|k| usize::from(k == a) + usize::from(k == b));
        let target = format!("dk{}{}{} + {} * {} + {} * {}", e[0], e[1], e[2], u[a], fu[b], u[b], fu[a]);
        moments.push((format!("{}{}", ax[a], ax[b]), target, Box::new(move |c: [i32; 3]| c[a] * c[b])));
    }
    for (nm, target, weight) in &moments {
        write!(s, "  var S{nm} = vec2<f32>(0.0);").unwrap();
        for c in C.iter() {
            match weight(*c) {
                0 => {}
                w => write!(s, " S{nm} = dd_acc(S{nm}, {}{});", if w < 0 { "-" } else { "" }, pop("d", *c)).unwrap(),
            }
        }
        writeln!(s, "\n  let r{nm} = gd(gd(({target}) - S{nm}.x) - S{nm}.y);").unwrap();
    }
    // each population's share: what it adds to each moment's residual
    let share = |c: [i32; 3]| -> String {
        let nz: Vec<usize> = (0..3).filter(|&a| c[a] != 0).collect();
        let sg = |v: i32| if v > 0 { "+" } else { "-" };
        match nz.len() {
            0 => " + (rm - rxx - ryy - rzz)".to_string(),
            1 => format!(" + (0.5 * r{a}{a} {} 0.5 * r{a})", sg(c[nz[0]]), a = ax[nz[0]]),
            2 => format!(" {} 0.25 * r{}{}", sg(c[nz[0]] * c[nz[1]]), ax[nz[0]], ax[nz[1]]),
            _ => String::new(),
        }
    };
    // each added to its pair exactly (TwoSum), and stored hi and lo
    for (i, c) in C.iter().enumerate() {
        let fix = share(*c);
        writeln!(s, "  {{ let t = dd_ts(F{i}.x, {}); let h = dd_fs(t.x, gd(gd(t.y + F{i}.y){fix})); b{i}[id] = h.x; b{}[id] = h.y; }}", pop("d", *c), LO + i).unwrap();
    }
}
