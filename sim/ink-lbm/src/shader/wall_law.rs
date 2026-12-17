//! The wall law: Musker's profile and the wall-modelled node's eddy viscosity.

use super::*;

/// Musker's law of the wall (Musker 1979, AIAA J. 17, 655), u+ of y+ from
/// the viscous sublayer through the log layer (kappa 0.41), in the form
/// Haussmann et al. (2019, 2020) and Spinelli et al. (2024) take it:
/// 5.424 atan((2 y+ - 8.15) / 16.7) + log10((y+ + 10.6)^9.6 / (y+^2 -
/// 8.15 y+ + 86)^2) - 3.5072790194, here with its logarithms' arguments
/// over their values at 0 (so fp32 holds them at any y+), and its slope.
pub(super) const MUSKER: &str = "fn musker(yp: f32) -> f32 {
  return 0.434294481903252 * (9.6 * log(0.0943396226415094 * yp + 1.0) - 2.0 * log(0.0116279069767442 * yp * yp - 0.0947674418604651 * yp + 1.0))
    + 5.424 * atan(0.119760479041916 * yp - 0.488023952095808) + 2.46666038465466;
}
fn musker_slope(yp: f32) -> f32 {
  let t = 0.119760479041916 * yp - 0.488023952095808;
  return 0.434294481903252 * (9.6 * 0.0943396226415094 / (0.0943396226415094 * yp + 1.0)
    - 2.0 * (0.0232558139534884 * yp - 0.0947674418604651) / (0.0116279069767442 * yp * yp - 0.0947674418604651 * yp + 1.0))
    + 5.424 * 0.119760479041916 / (1.0 + t * t);
}
";

/// The wall law at a node by a wall of the field where it holds
/// (`Lbm`'s rule, `turbulent`, says where; its record's R_L names the
/// direction to the node it samples), after the node's links are closed:
/// a cap-free local-slip closure with normal-momentum projection on
/// Bouzidi's interpolated bounce-back links, fed by Musker's law at the
/// second node along the wall's normal (Haussmann et al. 2020):
/// - the sample: the next node along the lattice direction nearest the
///   wall's normal n (into the fluid), c_n, at distance y2 = y1 + c_n . n
///   from the wall (y1 the node's own, R_LY), its velocity at this step
///   less its normal part: speed U along the wall;
/// - u_tau from Musker's law there, U = u_tau u+(y2 u_tau / nu), by
///   Newton's method warm-started from the last step's u_tau (R_UT);
/// - local slip velocity u_w = share * t_1 along node 1's own tangential
///   velocity t_1 relative to the moving wall uw0, with
///   share = clamp(1 - nu_m / nu_1, 0, 1), nu_m = max(u_tau^2 y_1 / |t_1|, nu),
///   and nu_1 = nu + nu_t from node 1's last collision (R_NU): steady
///   viscous stress nu_1 (t_1 - u_w) / y_1 matches rho u_tau^2 with no
///   singular matrix inversion, no velocity cap, automatic laminar recovery
///   (share -> 0 when nu_1 <= nu_m), and strictly dissipative local flow
///   direction in separation/recirculation;
/// - normal-momentum projection: on curved or asymmetric wall links,
///   plain Ladd slip 6 w_j rho k_j (c_j . u_w) injects spurious normal
///   momentum rho M_nt . u_w (causing forward nose suction on curved bluff
///   bodies and instability at sharp off-grid corners). Projecting
///   v_w = u_w - (M_nt . u_w / M_nn) n makes sum_j (c_j . n) df_j == 0
///   identically while leaving flat walls untouched (M_nt == 0).
///
/// The node's own populations stay free to follow pressure gradients and
/// separate, wall force accumulation runs after `wall_law` (exact Newton's
/// 3rd law across single and split walls), and the applied wall shear stress
/// (nu_1 (1 - share) / y_1) t_1 is stored in R_WI for y+ reporting.
pub(super) fn wall_law(g: &Grid, s: &mut String) {
    let (v0, v1, v2) = (V0, V0 + 1, V0 + 2);
    let f = |i: usize| format!("f{i}");
    // the wall's own velocity where the law meets it (its nearest link's
    // motion, `geometry::Law::link`): the law takes the flow relative to it
    let frame = if g.wall_moving {
        format!(
            "var wvv = array<u32, {n}>({words}); let wl = wb >> 8u; let mw = (wvv[wl / 6u] >> (5u * (wl % 6u))) & 31u;
      if (mw != 0u) {{ let mo = 3u * (mw - 1u); let pw = vec3<f32>(f32(x) + 0.5, f32(y) + 0.5, f32(z) + 0.5) - rget(r, {R_LY}u) * nn; uw0 = u.drive * u.g.w * (motions[mo].xyz + cross(motions[mo + 1u].xyz, pw - motions[mo + 2u].xyz)); }}",
            n = crate::geometry::MOTION_WORDS,
            words = (0..crate::geometry::MOTION_WORDS).map(|k| format!("wv{k}")).collect::<Vec<_>>().join(", ")
        )
    } else {
        String::new()
    };
    let cv = |j: usize| format!("vec3<f32>({}, {}, {})", C[j][0] as f64, C[j][1] as f64, C[j][2] as f64);
    let pick: Vec<String> = (1..Q).map(|k| format!("if (wd == {k}u) {{ n2 = {}; }}", at(C[k]))).collect();
    writeln!(
        s,
        "    let wb = bitcast<u32>(rget(r, {R_L}u)); let wd = wb & 255u;
    if (wd != 0u) {{
      var n2 = id; {pick}
      let nn = vec3<f32>(rget(r, {l0}u), rget(r, {l1}u), rget(r, {l2}u));
      let y1 = rget(r, {ly1}u);
      let y2 = rget(r, {ly2}u);
      var uw0 = vec3<f32>(0.0); {frame}
      let u2 = vec3<f32>(a{v0}[n2], a{v1}[n2], a{v2}[n2]) - uw0;
      let t2 = u2 - dot(u2, nn) * nn; let us = length(t2);
      let nu = (u.tau - 0.5) / 3.0;
      let rl = 1.0 + {all};
      var ut = 0.0;
      if (us > 0.0) {{
        ut = rget(r, {R_UT}u);
        if (!(ut > 0.0)) {{ ut = sqrt(nu * us / y2); }}
        for (var it = 0; it < 30; it++) {{
          let yp = y2 * ut / nu;
          let gn = ut * musker(yp) - us;
          let dn = musker(yp) + yp * musker_slope(yp);
          var nx = ut - gn / dn;
          if (!(nx > 0.0)) {{ nx = 0.5 * ut; }}
          let dd = abs(nx - ut);
          ut = nx;
          if (dd <= 1e-6 * ut) {{ break; }}
        }}
      }}
      // Local tangential velocity at node 1 relative to the wall: slip at
      // u_w = (1 - nu_m / nu_1) t_1 so steady viscous stress nu_1 (t_1 - u_w) / y_1
      // matches Musker's stress u_tau^2 without a velocity cap or singular matrix.
      let u1 = vec3<f32>(a{v0}[id], a{v1}[id], a{v2}[id]) - uw0;
      let t1 = u1 - dot(u1, nn) * nn;
      let u1s = length(t1);
      let nu1 = max(rget(r, {R_NU}u), nu);
      let num = select(nu, max(ut * ut * y1 / u1s, nu), u1s > 1e-30);
      let share = clamp(1.0 - num / nu1, 0.0, 1.0);
      let uw = share * t1;
      if (share > 0.0) {{
        // Cancel spurious normal momentum M_nt . u_w on curved/asymmetric wall links
        // so wall slip never injects normal suction (e.g. curved nose pressure pull).
        var m_nn = 0.0; var m_ntu = 0.0;",
        pick = pick.join(" else "),
        l0 = R_LN,
        l1 = R_LN + 1,
        l2 = R_LN + 2,
        ly1 = R_LY,
        ly2 = R_LY + 1,
        all = (0..Q).map(f).collect::<Vec<_>>().join(" + "),
    )
    .unwrap();
    for j in 1..Q {
        writeln!(
            s,
            "        if (c{j} > 0.0) {{ let kw = {w6} * select(1.0, 0.5 / c{j}, c{j} >= 0.5); let cn = dot({c}, nn); m_nn += kw * cn * cn; m_ntu += kw * cn * dot({c}, uw); }}",
            w6 = lit(6.0 * w(j)),
            c = cv(j),
        )
        .unwrap();
    }
    s.push_str("        let vw = uw - select(0.0, m_ntu / m_nn, m_nn > 1e-6) * nn;\n        var dmass = vec2<f32>(0.0);\n");
    for j in 1..Q {
        writeln!(
            s,
            "        if (c{j} > 0.0) {{ let df = {w6} * rl * select(1.0, 0.5 / c{j}, c{j} >= 0.5) * dot({c}, vw); let d = dd_addf(vec2<f32>(f{j}, l{j}), df); f{j} = d.x; l{j} = d.y; dmass = dd_addf(dmass, df); }}",
            w6 = lit(6.0 * w(j)),
            c = cv(j),
        )
        .unwrap();
    }
    s.push_str("        { let d0 = dd_sub(vec2<f32>(f0, l0), dmass); f0 = d0.x; l0 = d0.y; }\n      }\n");
    // Applied wall shear stress over density into R_WI: nu_1 (1 - share) t_1 / y_1
    // (equals ut^2 e_1 when slipping, and local viscous shear when share == 0).
    s.push_str("      let tau_s = (nu1 * (1.0 - share) / max(y1, 1e-30)) * t1;\n");
    let comp = [(0, 0), (1, 1), (0, 1), (0, 2), (1, 2)];
    let xyz = ["x", "y", "z"];
    for (slot, (a, b)) in comp.iter().enumerate() {
        writeln!(s, "      rset(r, {}u, tau_s.{} * nn.{} + nn.{} * tau_s.{});", R_WI + slot, xyz[*a], xyz[*b], xyz[*a], xyz[*b]).unwrap();
    }
    writeln!(s, "      rset(r, {R_UT}u, ut);\n    }}").unwrap();
}
