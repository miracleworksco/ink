//! The link closures (walls, box faces, ports) and the port's mass, and the moving wall's frame.

use super::*;

/// Link j's motion (`geometry::motion`), from the record's words `wv{k}`.
fn link_motion(j: usize) -> String {
    format!("((wv{} >> {}u) & 31u)", j / 6, 5 * (j % 6))
}

/// The value the link closed by code `q` (a variable) brings into f{j}, as
/// statements assigning `f{j}`, reading only the previous state.
///
/// A field wall at q (0, 1]: linear interpolated bounce-back (Bouzidi,
/// Firdaouss and Lallemand 2001): with t = f_i*(x) the population that
/// left toward the wall (i opposite j),
///   q >= 1/2: f_j = t / 2q + (1 - 1/2q) f_j*(x);
///   q < 1/2:  f_j = 2q t + (1 - 2q) f_i*(x + c_j), from the next node into
///             the fluid; where there is none (a gap under two cells
///             across), the geometry gives q = 1/2 (see `geometry::link`).
/// With `faces`, the box's codes too (`Grid::codes`), every one of them: a
/// wall face (resting or moving: 6 w_j rho c_j . u_wall, Ladd, with the
/// node's own density), bounce-back, free-slip reflection, and a free face
/// (`Face::Free`): the equilibrium at the state the free stream far away
/// and the node's outgoing waves make there, a characteristic condition:
/// the node's velocity (where the stream comes in, its own along the face,
/// the vortical waves it brings), and the pressure p_inf + rho c_s (u_n -
/// u_inf,n) (n outward), so a wave leaving along n (p' = rho c_s u'_n)
/// passes and none comes back (Izquierdo and Fueyo 2008, as the pressure
/// ports let sound out). With `ports`, a
/// link from a port's region (`port_link`). A field wall link's mass
/// defect (what left along c_i less what returns) is added to `dm`.
pub(super) fn close_link(g: &Grid, j: usize, walls: bool, faces: bool, ports: bool, s: &mut String) {
    let i = opp(j);
    let cj = C[j];
    if !walls {
        // (the links after it are `else if`s)
        s.push_str("    if (false) { }\n");
    } else {
        writeln!(
        s,
        "    if (q > 0.0) {{ {}let t = vec2<f32>(a{i}[id], a{li}[id]); var fw: vec2<f32>; if (q < 0.5) {{ let q2 = gd(2.0 * q); fw = dd_add(dd_mulf(t, q2), dd_mulf(vec2<f32>(a{i}[{nb}], a{li}[{nb}]), gd(1.0 - q2))); }} else {{ let h = gd(0.5 / q); fw = dd_add(dd_mulf(t, h), dd_mulf(vec2<f32>(a{j}[id], a{lj}[id]), gd(1.0 - h))); }}{}{} f{j} = fw.x; l{j} = fw.y; }}",
        if g.wall_moving { format!("var fx = 0.0; let mj = {}; ", link_motion(j)) } else { String::new() },
        // a wall moving in its surface: Bouzidi's scheme with what it
        // returns in its own frame (`WALL_FRAME`) for t, over 2q past the
        // wall's midpoint (Lallemand and Luo 2003's scaling of Ladd's term,
        // which is that difference's equilibrium share), the frame the
        // wall's rigid motion at the node: along the link that is its
        // motion where the link meets it (c . (w x s c) = 0), and one frame
        // for all its links
        if g.wall_moving {
            format!(
                " if (mj != 0u) {{ let mo = 3u * (mj - 1u); let un = u.drive * u.g.w * (motions[mo].xyz + cross(motions[mo + 1u].xyz, vec3<f32>(f32(x) + 0.5, f32(y) + 0.5, f32(z) + 0.5) - motions[mo + 2u].xyz)); let sq = select(1.0, 0.5 / q, q >= 0.5); fx = sq * ({}); fw = dd_addf(fw, sq * {} * rwv * dot(vec3<f32>({}, {}, {}), un) + fx); }}",
                frame_beyond_ladd(j, "un"), lit(6.0 * w(j)), cj[0] as f64, cj[1] as f64, cj[2] as f64
            )
        } else {
            String::new()
        },
        // (a moving wall's defect stays in the fluid: `Lbm::hold_mass`)
        if g.wall_moving { " if (mj == 0u) { dm = dd_add(dm, dd_sub(t, fw)); } else { dm = dd_addf(dm, -fx); }" } else { " dm = dd_add(dm, dd_sub(t, fw));" },
        li = LO + i,
        lj = LO + j,
        // the next node into the fluid: the one the link bringing -c_j pulls from
        nb = at(Link::Pull.source(neg(cj)).unwrap()),
    )
    .unwrap();
    }
    if ports {
        // a port's link (`port_mass`). Where the flow comes in: what left,
        // and the equilibrium's difference between the two directions at
        // the port's velocity (none but a velocity inlet's). Where it leaves:
        // the node's own population along c_j, its equilibrium moved to that
        // of the node's neighbour along the edge (`sm`: the source less its
        // step along the axis nearest the port's normal), where the link
        // from that neighbour is one the geometry pulls (`Link::Pull`: fluid,
        // in the box or across a periodic face, no wall between); else the
        // node itself. Geometry alone says which cells a link joins: across
        // a free-slip face or a wall there is no neighbour.
        let pick: Vec<String> = (0..3)
            .map(|a| {
                let mut d = neg(cj);
                d[a] = 0;
                if d == [0; 3] {
                    String::new()
                } else {
                    // the link from x + d brings -d
                    let k = crate::d3q27::dir(neg(d));
                    format!("if (c{k} == {}) {{ sm = {}; }}", lit(Link::Pull.code() as f64), at(Link::Pull.source(C[k]).unwrap()))
                }
            })
            .collect();
        let sa = |k: usize| format!("a{k}[sm]");
        let eq = equilibrium_poly(j);
        let [gx, gy, gz] = g.accel();
        writeln!(
            s,
            "    else if (q <= -100.0) {{
      var e = re * ({});
      if (out) {{
        var sm = id; if (ax == 0u) {{ {} }} else if (ax == 1u) {{ {} }} else {{ {} }}
        let ds = {};
        let us = vec3<f32>({}, {}, {}) / (1.0 + ds) - 0.5 * vec3<f32>({gx}, {gy}, {gz});
        e = a{j}[id] - a{i}[id] + {} * (ds - rs) + (1.0 + ds) * ({}) - re * ({});
      }}
      let pf = dd_addf(vec2<f32>(a{i}[id], a{li}[id]), e); f{j} = pf.x; l{j} = pf.y; mt += e; ws += {};
    }}",
            reflected(j).wgsl(["ue.x", "ue.y", "ue.z"]),
            pick[0],
            pick[1],
            pick[2],
            (0..Q).map(sa).collect::<Vec<_>>().join(" + "),
            moment(0, sa),
            moment(1, sa),
            moment(2, sa),
            lit(w(j)),
            eq.wgsl(["us.x", "us.y", "us.z"]),
            eq.wgsl(["uo.x", "uo.y", "uo.z"]),
            lit(w(j)),
            li = LO + i,
        )
        .unwrap();
    }
    if !faces {
        return;
    }
    for l in &g.codes {
        let body = match *l {
            Link::Bounce => format!("f{j} = a{i}[id]; l{j} = a{}[id];", LO + i),
            Link::Face(f) => {
                // (where the wall meets a port, the fluid it brings crosses
                // the port's edge: the port's, `port_mass`)
                if g.moving[f] {
                    format!(
                        "let uw = u.drive * u.wall[{f}].xyz; let e = {} * dot(vec3<f32>({}, {}, {}), uw) * rho_w; let fx = {}; let mf = dd_addf(vec2<f32>(a{i}[id], a{li}[id]), e + fx); f{j} = mf.x; l{j} = mf.y; dm = dd_addf(dm, -fx); if (((wp >> {j}u) & 1u) != 0u) {{ mt += e; }}",
                        lit(6.0 * w(j)),
                        cj[0] as f64,
                        cj[1] as f64,
                        cj[2] as f64,
                        frame_beyond_ladd(j, "uw"),
                        li = LO + i,
                    )
                } else {
                    format!("f{j} = a{i}[id]; l{j} = a{}[id];", LO + i)
                }
            }
            Link::Slip(m) => {
                if (0..3).any(|a| m & (1 << a) != 0 && cj[a] == 0) {
                    continue; // a link along a face never crosses it
                }
                // reflected off the axes in m, from the cell the geometry
                // names
                let (src, r) = (at(l.source(cj).unwrap()), reflect(j, m));
                format!("f{j} = a{r}[{src}]; l{j} = a{}[{src}];", LO + r)
            }
            Link::Free(f) => {
                // the outward normal; the free stream as the drives come up
                let mut n = [0.0f64; 3];
                n[f / 2] = if f % 2 == 0 { -1.0 } else { 1.0 };
                format!(
                    "let nf = vec3<f32>({}, {}, {}); let uf = u.drive * u.wall[{f}].xyz;
      let dn = dot(u_fr - uf, nf); var ub = u_fr; if (dot(uf, nf) < 0.0) {{ ub = uf + nf * dn; }}
      let db = {} * dn; f{j} = (1.0 + db) * ({}) + {} * db; l{j} = 0.0;",
                    n[0],
                    n[1],
                    n[2],
                    lit(3f64.sqrt()),
                    equilibrium_poly(j).wgsl(["ub.x", "ub.y", "ub.z"]),
                    lit(w(j))
                )
            }
            Link::Pull | Link::Wall(_) | Link::Port(_) => unreachable!("not a box code"),
        };
        writeln!(s, "    else if (q == {}) {{ {body} }}", lit(l.code() as f64)).unwrap();
    }
}

/// Where `cond` holds (a node with a moving wall's link): its populations'
/// step-to-step part, half their change from the state before the last
/// (f*(t - 1) - f*(t - 2)) / 2, in `fb0`..`fb26` by their velocities ((c_x + 1) + 3
/// (c_y + 1) + 9 (c_z + 1)), and its density in `fbr` (`WALL_FRAME`).
pub(super) fn wall_frame_fill(cond: &str, s: &mut String) {
    // (scalars, read at constant places: an array indexed in a loop went
    // to memory, and the records' kernel ran at a third of its speed)
    s.push_str("    var fbr = 0.0;");
    for x in 0..Q {
        write!(s, " var fb{x} = 0.0;").unwrap();
    }
    writeln!(s, "\n    if ({cond}) {{").unwrap();
    for (k, c) in C.iter().enumerate() {
        let x = (c[0] + 1) + 3 * (c[1] + 1) + 9 * (c[2] + 1);
        writeln!(s, "      fb{x} = 0.5 * (a{k}[id] - b{k}[id]); fbr += fb{x};").unwrap();
    }
    s.push_str("    }\n");
}

/// What bounce-back in the wall's frame adds, for the link bringing c_j
/// at a wall moving at `v` (a WGSL vec3), to bounce-back with Ladd's term,
/// on the step-to-step part (`WALL_FRAME`).
fn frame_beyond_ladd(j: usize, v: &str) -> String {
    let i = opp(j);
    let c = C[j];
    let lines: Vec<String> = (0..9).map(|l| format!("vec3<f32>(fb{}, fb{}, fb{})", 3 * l, 3 * l + 1, 3 * l + 2)).collect();
    format!(
        "wframe(orow({}, {v}.x), orow({}, {v}.y), orow({}, {v}.z), {}) - fb{} - {} * fbr * dot(vec3<f32>({}, {}, {}), {v})",
        c[0],
        c[1],
        c[2],
        lines.join(", "),
        (C[i][0] + 1) + 3 * (C[i][1] + 1) + 9 * (C[i][2] + 1),
        lit(6.0 * w(j)),
        c[0] as f64,
        c[1] as f64,
        c[2] as f64
    )
}

/// What a wall moving at v sends back on top of bounce-back with Ladd's
/// term: the rest of bounce-back in the wall's own frame, for the
/// populations' step-to-step part (`wall_frame_fill`).
///
/// Why: bounced back in the lattice's frame with Ladd's term (6 w_j rho
/// c_j . v: the equilibrium moved to the wall's frame to first order), a
/// wall moving in its plane is not Galilean invariant near tau 1/2, and is
/// unstable there: a floor moving with a uniform
/// stream grew a disturbance at one node from 10 mm/s to 6400 in 5000
/// steps, alternating node to node and step to step (at rest, or
/// free-slip, it died away); a dipole hitting a wall, the walls and the
/// fluid moving along them at lattice speed 0.05 (a derby floor's), read
/// its energy 15% off the same flow with the walls still and its enstrophy
/// 23% (test a_dipole_hitting_a_wall_is_the_same_with_the_walls_moving_along).
/// It takes both the closure and the collision: with every rate past the
/// second at 1 (no K17) the same closure is Galilean to 0.7% and the floor
/// keeps its stream. The lattice's reflection reverses odd moments about
/// the lattice's rest, not the wall's velocity: out of equilibrium the two
/// differ by the wall's speed times the stress (the third moment by 3
/// sym(v Pi)), fed each step into third-order cumulants K17 near tau 1/2
/// hardly relaxes (their rates go to 0 with tau - 1/2, Geier et al. 2017),
/// while the stress flips sign every step; and the equilibrium is returned
/// at 2 v - u only to first order in v, missing -18 w_j rho ((c_j . v)(c_j
/// . (u - v)) - v . (u - v) / 3), the coupling of the fluid's slip on the
/// wall to its stress. Peng, Geneva, Guo and Wang (2017, Phys. Rev. E 95,
/// 013301) trace a moving wall's Galilean defect to bounce-back itself and
/// correct it in the frame moving with the wall; taking the frame on the
/// step-to-step part only (below), with the two-step stress, is ours.
///
/// Exactly, on D3Q27: a product of three-velocity lines, on each of which
/// the moments 0, 1, 2 about v are the raw ones shifted, (m0, m1 - v m0,
/// m2 - 2 v m1 + v^2 m0) (the central moments the cumulant collision
/// relaxes: Geier et al. 2015's chimera transform); the reflection
/// reverses the first; shifted back, per axis
///   m0' = m0, m1' = -m1 + 2 v m0, m2' = m2 - 4 v m1 + 4 v^2 m0,
/// so the population sent along r of {-1, 0, 1} from those along the line
/// (f-, f0, f+):
///   r = +1: (1 + v)(1 + 2 v) f- + v (1 + 2 v) f0 + v (2 v - 1) f+
///   r =  0: -4 v (1 + v) f- + (1 - 4 v^2) f0 + 4 v (1 - v) f+
///   r = -1: v (1 + 2 v) f- + v (2 v - 1) f0 + (1 - v)(1 - 2 v) f+,
/// taken along each axis in turn (at rest, bounce-back; on the equilibrium
/// at u, the equilibrium at 2 v - u). The frame is the wall's rigid
/// motion at the node, one for all its links (taken at each link's
/// crossing, the frame read a spinning drum's rotation as slip:
/// Taylor-Couette 13% off at tau 0.5025).
///
/// Only on the step-to-step part, (f*(t - 1) - f*(t - 2)) / 2, which the
/// mode is and a steady flow has none of: so steady flows are bounce-back
/// with Ladd's term as before. Whole, the wall's frame moved them where the
/// lattice is isothermal: it returns fluid slipping on the wall at 2 v - u,
/// its kinetic energy too, a normal stress of order v (v - u) wherever
/// fluid slips on a moving wall (a derby car's underside over the moving
/// floor, its still wheels' contact): the kit car's drag +12.6% on 2 mm
/// cells (Cd 1.533 against 1.362, the wheels +17%), a still wheel's
/// contact 5-9% over bounce-back on the front-axle slice; a cavity's lid
/// grew a jet at its downstream corner (twice the lid's speed, Re 400).
/// What it adds past Ladd's term goes back to the node's rest population,
/// as interpolated bounce-back's defect does (none on a flat wall's whole
/// lines).
///
/// And the node's stress is the mean of two steps', as at a port's edge
/// (`collide`): where a moving wall meets a still one (a cavity's lid at
/// its corners, a still wheel on a moving floor) the stress is singular
/// and near tau 1/2 flips step by step, with or without K17. A cavity at
/// Re 5000, 64 cells across (tau 0.5019), lid speed 0.05: in the lattice's
/// frame its lid swung 23 U from step to step and its centrelines'
/// extrema read 12-16% off the same cavity's at 256 cells; with the frame
/// and the mean, 2e-4 U and 1-2%.
///
/// Each half is needed, for a different case: the frame for a wall moving
/// with the fluid (the floor's disturbance: 0.10 mm/s of 10 with the frame
/// alone, 9.6 with the mean alone, a wave left standing), the mean where
/// a moving wall meets a still one (the Re 5000 cavity: the frame alone
/// diverged, the mean alone read as both). The dipole is Galilean to 0.5%
/// with either. Steady, the mean is the stress itself, and the frame acts
/// on nothing. The force on the walls is the exchange each step actually
/// made, frame term included (`closure`'s sums). Measured: the stream over the moving floor 0.04
/// mm/s after 5000 steps, and over a floor of the field riding it 0.04;
/// Taylor-Couette, rigid rotation and the cavity against Ghia as before
/// (1.04% and 2.78%, 0.05%, 0.0048 and 0.0092 U).
pub(super) const WALL_FRAME: &str = "fn orow(r: i32, v: f32) -> vec3<f32> {
  if (r > 0) { return vec3<f32>((1.0 + v) * (1.0 + 2.0 * v), v * (1.0 + 2.0 * v), v * (2.0 * v - 1.0)); }
  if (r < 0) { return vec3<f32>(v * (1.0 + 2.0 * v), v * (2.0 * v - 1.0), (1.0 - v) * (1.0 - 2.0 * v)); }
  return vec3<f32>(-4.0 * v * (1.0 + v), 1.0 - 4.0 * v * v, 4.0 * v * (1.0 - v));
}
fn wframe(ex: vec3<f32>, ey: vec3<f32>, ez: vec3<f32>, l0: vec3<f32>, l1: vec3<f32>, l2: vec3<f32>, l3: vec3<f32>, l4: vec3<f32>, l5: vec3<f32>, l6: vec3<f32>, l7: vec3<f32>, l8: vec3<f32>) -> f32 {
  return ez.x * (ey.x * dot(ex, l0) + ey.y * dot(ex, l1) + ey.z * dot(ex, l2))
    + ez.y * (ey.x * dot(ex, l3) + ey.y * dot(ex, l4) + ey.z * dot(ex, l5))
    + ez.z * (ey.x * dot(ex, l6) + ey.y * dot(ex, l7) + ey.z * dot(ex, l8));
}
";

/// The mass a port's links bring into a fluid node, added to them once the
/// node's other links are closed: the port's cells are outside the lattice,
/// and the flow meets the port at its edge, half way along each link. Each
/// link first brings (`close_link`), where the flow leaves (the node's
/// running mean normal speed `R_A` outward), what the flow beyond the edge
/// would send: the node's own population along c_j with its equilibrium
/// moved to its neighbour's along the edge, so the flow passes the edge as
/// it is, along it too; and where the flow comes in, what left along c_i
/// and the equilibrium's difference between c_j and c_i at the port's
/// velocity (none: the fluid comes in along the port's normal, from the
/// port at rest; a velocity inlet's own). Then a share of the port's mass
/// by its weight w_j. (Bounced back alone everywhere, a link reversed the
/// tangential momentum that left by it: the edge was a no-slip wall along
/// it, and a uniform oblique flow into a pressure outlet slowed along it
/// from 4.9 mm/s to 0.3, steady, with no warning. The node's own
/// population alone, its equilibrium unmoved, misses the flow's change
/// along the edge (a diagonal link's source is a step along it), a force
/// on the node as large as the shear there, against a viscosity that goes
/// to nothing as tau nears 1/2: a short wide oil bore's centre speed read
/// 12% low at tau 0.511, 2% at 0.61, its profile flattening toward the
/// outlet. The neighbour's population whole carried its non-equilibrium
/// along the edge a step at a time, barely damped near tau 1/2: the
/// example manifold never settled, 1.3% between checks.) The mass is the
/// port's:
/// - a pressure port: w_j (rho_p - rho') / ws, rho' the node's density
///   with its port links closed and ws their weights: the node at the
///   port's pressure every step, its flow what that takes, in or out (Zou
///   and He's pressure condition, 1997, on any node a port reaches);
/// - a flow-rate inlet: the same at the one pressure, across its whole
///   edge, that brings in its mass M (`pp.y`) over its N nodes (`pp.z`):
///   rho_p = (M + sum rho'') / N, rho'' the density with the port links
///   bounced alone (`R_D`), the sum over its edge the last step
///   (`sums`, `reduce`): its flow every step up to the change of that sum
///   from one step to the next, exactly over time. (Its mass spread over
///   its links by weight instead, a uniform inflow meeting the no-slip
///   wall at its rim, read a pressure that grew with each refinement, 6%
///   then 10% over Hagen-Poiseuille's in a bore at 4 and 8 cells per
///   radius, as the rim's singularity resolved.)
/// - a velocity inlet: none (its links' equilibrium difference at its
///   velocity is a wall moving at it: Ladd's 6 w_j rho c_j . u_p, and the
///   third moments' share).
///
/// A node the port reaches only along diagonals, a corner of the port's
/// staircase, takes no share: one or two populations of weight 1/36 would
/// carry it (a spherical port diverged), its links bring the equilibrium's
/// difference at the node's own velocity (its edge moves with it, in or
/// out), and its mass goes into a flow-rate inlet's sum (`R_D` is less it).
/// (Such corners were walls: a uniform flow into an outlet cut at a slope
/// of 1/2 departed by 4.3 mm/s of 10 there, and a port cut at 45 degrees,
/// mostly corners, passed a fifth of its flow. Extrapolated like the rest
/// where the flow leaves, they switched in and out with the sign of their
/// slow normal speeds and the spherical port never settled.)
/// All the links bring, m, is kept in the record (R_M) for the port's flow.
///
/// A pressure port lets sound out (a characteristic condition:
/// Izquierdo and Fueyo 2008, Heubes, Bartel and Ehrhardt 2014): a wave
/// leaving the fluid through a port at normal n (outward, `R_N`) carries dp
/// = rho c_s du_n; a port that holds its pressure reflects it whole, and
/// between a pressure port and an inlet it rang, barely damped at low
/// viscosity (the sphere in a channel at Reynolds 20 still moved 9e-4
/// between check intervals at 200,000 steps). So its node is held at its
/// pressure plus rho c_s (u_n - <u_n>), <> the node's running mean with
/// weight `Grid::ema` a step, the box's lowest sound's angular rate: the
/// waves pass, and on average it holds exactly its pressure. (The sphere
/// settles to 1e-4 in 16,680 steps. A mean four or twelve times slower let
/// less through still, and slowed a creeping bore's approach to steady,
/// 2,760 steps to 5,980 and 16,100: the port answers a change of its flow
/// with rho c_s times it until the mean catches up.) A flow-rate inlet keeps
/// its exact flow, and a velocity inlet its velocity: both reflect, and
/// one end letting the sound out is enough.
///
/// Ports that held their own cells at their state (their equilibrium moved
/// to it each step) took each cell's net inflow out in one step: a pressure
/// step at the port's edge of the order of rho c u, c the lattice's speed
/// (a bore's flow 41% short at 0.01 density spread, worse as the time step
/// shrank). Anti-bounce-back pressure ports, the flow through them free,
/// diverged at tau 0.52 where the flow came in (a square duct between two
/// pressure ports, Reynolds 20); taking the node's own populations at the
/// port's density (non-equilibrium extrapolation) diverged there too. A
/// sponge by each port damping its cells toward their running means took
/// the sound out but slowed every flow's approach to steady (a creeping
/// bore 2,760 -> 13,340 steps; two bores never settled). Holding the node
/// at rho c_s (u_n - <u_n>) from the last step's u_n, the node's own speed,
/// which that pressure sets, fed back with gain 3 c_s > 1 and diverged: it
/// is solved within the step.
pub(super) fn port_mass(g: &Grid, s: &mut String) {
    let links = |body: &dyn Fn(usize) -> String| -> String { (1..Q).map(|j| format!("if (c{j} <= -100.0) {{ {} }}", body(j))).collect::<Vec<_>>().join(" ") };
    let all = (0..Q).map(|i| format!("f{i}")).collect::<Vec<_>>().join(" + ");
    let f = |i: usize| format!("f{i}");
    let [gx, gy, gz] = g.accel();
    let (eps, cs3) = ("u.ema.x", lit(3f64.sqrt()));
    // The node's normal momentum after its links are closed, before the
    // port's mass: j_n, and per unit of that mass, -beta (the port's links
    // point in). Held at rho_p + 3 c_s rho (u_n - <u_n>) with u_n = (j_n -
    // beta m) / rho itself, m = rho_p - d: solved for rho_p at once (taken
    // from the last step's u_n, the node's own velocity, which that density
    // sets, answered with gain 3 c_s > 1 and diverged).
    writeln!(
        s,
        "    if (pid != 0u) {{
      var m = 0.0;
      let d = {all};
      let axial = {axial};
      rset(r, {R_D}u, select(-mt, d - mt, axial));
      let n = vec3<f32>(rget(r, {rn0}u), rget(r, {rn1}u), rget(r, {rn2}u));
      let ra = rget(r, {R_A}u);
      let rho = 1.0 + d;
      if (pp.x != 1.0) {{
        let jn = dot(vec3<f32>({jx}, {jy}, {jz}) - 0.5 * rho * vec3<f32>({gx}, {gy}, {gz}), n);
        var beta = 0.0; {}
        beta = beta / ws;
        var rp = (pp.y + {cs3} * (jn + beta * d - rho * ra)) / (1.0 + {cs3} * beta);
        if (pp.x == 3.0) {{ rp = (u.drive * pp.y + sums[pid - 1u]) / pp.z; }}
        if (axial) {{ m = rp - d; let k = m / ws; {} }}
        rset(r, {R_A}u, ra + {eps} * ((jn - beta * m) / rho - ra));
      }}
      rset(r, {R_M}u, m + mt);
    }}",
        links(&|j| format!("beta -= {} * dot(vec3<f32>({}, {}, {}), n);", lit(w(j)), C[j][0] as f64, C[j][1] as f64, C[j][2] as f64)),
        links(&|j| format!("f{j} += {} * k;", lit(w(j)))),
        rn0 = R_N,
        rn1 = R_N + 1,
        rn2 = R_N + 2,
        axial = (1..=6).map(|j| format!("c{j} <= -100.0")).collect::<Vec<_>>().join(" || "),
        jx = moment(0, f),
        jy = moment(1, f),
        jz = moment(2, f),
    )
    .unwrap();
}

/// Statements giving `pid`, `pp` (the port its links reach and its
/// parameters) and `rs` (the node's last density deviation) for record `r`
/// at cell `id`, `ws` (the weights of its port links) and `mt` (the mass
/// they bring before the port's, `close_link`) at 0, and for a node its
/// links reach: its density `re` and velocity `uo` the last step, the port's
/// velocity `ue` (a velocity inlet's), whether the flow leaves there (`out`)
/// and the axis nearest the port's normal (`ax`) (`port_mass`), and `edge`
/// (its record + 1, for `collide`).
pub(super) fn port_state(g: &Grid, ports: bool, s: &mut String) {
    let all = (0..Q).map(|i| format!("a{i}[id]")).collect::<Vec<_>>().join(" + ");
    let a = |i: usize| format!("a{i}[id]");
    let [gx, gy, gz] = g.accel();
    writeln!(
        s,
        "    let pid = {pid};
    var pp = vec4<f32>(0.0); var rs = 0.0; var ws = 0.0; var mt = 0.0; var ue = vec3<f32>(0.0); var re = 1.0;
    var out = false; var ax = 0u; var uo = vec3<f32>(0.0);
    if (pid != 0u) {{
      pp = ports[pid - 1u]; rs = {all}; edge = r + 1u; re = 1.0 + rs;
      if (pp.x == 1.0) {{ ue = u.drive * vec3<f32>(rget(r, {ru}u), rget(r, {ru1}u), rget(r, {ru2}u)); }}
      else {{
        uo = vec3<f32>({}, {}, {}) / re - 0.5 * vec3<f32>({gx}, {gy}, {gz});
        out = rget(r, {R_A}u) > 0.0;
        if (!({axial})) {{ ue = uo; out = false; }}
        let an = abs(vec3<f32>(rget(r, {}u), rget(r, {}u), rget(r, {}u)));
        ax = select(select(2u, 1u, an.y >= an.z), 0u, an.x >= an.y && an.x >= an.z);
      }}
    }}",
        moment(0, a),
        moment(1, a),
        moment(2, a),
        R_N,
        R_N + 1,
        R_N + 2,
        axial = (1..=6).map(|j| format!("c{j} <= -100.0")).collect::<Vec<_>>().join(" || "),
        pid = if ports { format!("bitcast<u32>(rget(r, {R_PORT}u))") } else { "0u".to_string() },
        ru = R_U,
        ru1 = R_U + 1,
        ru2 = R_U + 2,
    )
    .unwrap();
}

/// A polynomial in the velocity (ux, uy, uz): exponents and coefficients.
#[derive(Clone)]
pub(super) struct Poly(pub(super) Vec<([u32; 3], f64)>);

impl Poly {
    fn new() -> Poly {
        Poly(vec![])
    }
    fn mul(&self, o: &Poly) -> Poly {
        let mut r = Poly::new();
        for (e, c) in &self.0 {
            for (f, d) in &o.0 {
                r = r.add(&Poly(vec![(std::array::from_fn(|a| e[a] + f[a]), c * d)]));
            }
        }
        r
    }
    fn add(&self, o: &Poly) -> Poly {
        let mut r = self.0.clone();
        for (e, c) in &o.0 {
            match r.iter_mut().find(|(f, _)| f == e) {
                Some(t) => t.1 += c,
                None => r.push((*e, *c)),
            }
        }
        Poly(r)
    }
    fn scale(&self, k: f64) -> Poly {
        Poly(self.0.iter().map(|(e, c)| (*e, c * k)).collect())
    }
    /// The terms past round-off (a moment orthogonal to the density has no
    /// constant term, so none is left to cancel in fp32).
    fn wgsl(&self, u: [&str; 3]) -> String {
        let t: Vec<String> = self
            .0
            .iter()
            .filter(|(_, c)| c.abs() > 1e-12)
            .map(|(e, c)| {
                let mut f = vec![lit(*c)];
                for a in 0..3 {
                    for _ in 0..e[a] {
                        f.push(u[a].to_string());
                    }
                }
                f.join(" * ")
            })
            .collect();
        if t.is_empty() { "0.0".into() } else { t.join(" + ") }
    }
}

/// f_j^eq per unit density less its rest weight (w_j drho is the rest):
/// the product form's (`d3q27::equilibrium`), prod_a phi(c_ja, u_a) - w_j.
pub(super) fn equilibrium_poly(j: usize) -> Poly {
    let mut p = Poly(vec![([0; 3], 1.0)]);
    for a in 0..3 {
        let mut x = [0; 3];
        x[a] = 1;
        let mut x2 = [0; 3];
        x2[a] = 2;
        let c = C[j][a];
        let f = if c == 0 { Poly(vec![([0; 3], 2.0 / 3.0), (x2, -1.0)]) } else { Poly(vec![([0; 3], 1.0 / 6.0), (x2, 0.5), (x, 0.5 * c as f64)]) };
        p = p.mul(&f);
    }
    p.add(&Poly(vec![([0; 3], -w(j))]))
}

/// f_j^eq - f_i^eq per unit density (i opposite j), a polynomial in the
/// velocity: twice the odd part of the equilibrium. What a wall moving at
/// that velocity returns along c_j on top of what left along c_i (Ladd's 6
/// w_j c_j . u, and the higher odd moments' share).
pub(super) fn reflected(j: usize) -> Poly {
    equilibrium_poly(j).add(&equilibrium_poly(opp(j)).scale(-1.0))
}
