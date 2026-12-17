//! The sampling, reduction, inflow and monitor kernels.

use super::*;

/// The per-cell running means of velocity, pressure and squared speed.
pub const MEANS: [&str; 5] = ["m0", "m1", "m2", "m3", "m4"];

/// The per-cell arrays of the averaging window's means (`sample`):
/// velocity, pressure and the squared speed.
pub const WINDOW: [&str; 5] = ["c0", "c1", "c2", "c3", "c4"];

const CELL_MAIN: &str = "@compute @workgroup_size(256)\nfn main(@builtin(global_invocation_id) gid: vec3<u32>) {\n";

/// Running means from the stored state at sample time; the averaging
/// window uses every local step's field sums when fields are requested.
/// Otherwise it too uses the stored state at sample time. Keep squared speed
/// separate: squaring a mean velocity can hide oscillating motion.
pub fn sample(g: &Grid) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.populations("a", false, g.sets).add("kind", "array<u32>", false);
    for m in TOTAL.into_iter().chain(MEANS).chain(WINDOW) {
        b.add(m, "array<f32>", true);
    }
    b.grid_header(g, &mut s);
    s.push_str(CELL_MAIN);
    s.push_str(
        "  let id = gid.x + gid.y * u.size.x;
  if (id >= u.grid.w || (kind[id] & 3u) == 1u) { return; }
",
    );
    moments_stored(g, &mut s);
    s.push_str(
        "  m0[id] += (ux - m0[id]) * u.w; m1[id] += (uy - m1[id]) * u.w; m2[id] += (uz - m2[id]) * u.w;
  m3[id] += (drho / 3.0 - m3[id]) * u.w; m4[id] += (ux * ux + uy * uy + uz * uz - m4[id]) * u.w;
  if (u.collect.x != 0u) {
    if (u.wc > 0.0) {
      let n = f32(u.off);
      c0[id] += (t0[id] / n - c0[id]) * u.wc; c1[id] += (t1[id] / n - c1[id]) * u.wc; c2[id] += (t2[id] / n - c2[id]) * u.wc;
      c3[id] += (t3[id] / n - c3[id]) * u.wc; c4[id] += (t4[id] / n - c4[id]) * u.wc;
    }
    t0[id] = 0.0; t1[id] = 0.0; t2[id] = 0.0; t3[id] = 0.0; t4[id] = 0.0;
  } else if (u.wc > 0.0) {
    c0[id] += (ux - c0[id]) * u.wc; c1[id] += (uy - c1[id]) * u.wc; c2[id] += (uz - c2[id]) * u.wc;
    c3[id] += (drho / 3.0 - c3[id]) * u.wc; c4[id] += (ux * ux + uy * uy + uz * uz - c4[id]) * u.wc;
  }
}
",
    );
    b.kernel(s)
}

/// Velocity and pressure (lattice units) of cells off .. off + cnt from the
/// stored state, into `out` (solid cells: whatever; the host masks them).
pub fn snapshot(g: &Grid) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.populations("a", false, g.sets).add("out", "array<vec4<f32>>", true);
    b.grid_header(g, &mut s);
    s.push_str(CELL_MAIN);
    s.push_str(
        "  let t = gid.x + gid.y * u.size.x;
  if (t >= u.cnt) { return; }
  let id = u.off + t;
",
    );
    moments_stored(g, &mut s);
    s.push_str("  out[t] = vec4<f32>(ux, uy, uz, drho / 3.0);\n}\n");
    b.kernel(s)
}

/// Fold exact local-step stride sums into the running and window means,
/// then clear them. The series reads these sums first, with the same divisor.
pub fn sample_records(g: &Grid) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.records(g);
    b.records_header(g, &mut s);
    s.push_str(CELL_MAIN);
    writeln!(s, "  let r = gid.x + gid.y * u.size.x;\n  if (r >= u.nrec) {{ return; }}\n  let n = f32(max(u.off, 1u));").unwrap();
    let mut fold = |src: usize, dst: usize, window: Option<usize>| {
        writeln!(s, "  {{ let t = rget(r, {src}u) / n; rset(r, {dst}u, rget(r, {dst}u) + (t - rget(r, {dst}u)) * u.w);").unwrap();
        if let Some(w) = window {
            writeln!(s, "    if (u.wc > 0.0) {{ rset(r, {w}u, rget(r, {w}u) + (t - rget(r, {w}u)) * u.wc); }}").unwrap();
        }
        s.push_str("  }\n");
    };
    for a in 0..3 {
        fold(R_FI + a, R_F + a, None);
    }
    fold(R_MI, R_FLUX, None);
    fold(R_PI, R_P, None);
    for a in 0..5 {
        fold(R_WS + a, R_WT + a, Some(R_WW + a));
    }
    for i in (R_FI..R_FI + 3).chain([R_MI, R_PI]).chain(R_WS..R_WS + 5) {
        writeln!(s, "  rset(r, {i}u, 0.0);").unwrap();
    }
    s.push_str("}\n");
    b.kernel(s)
}

/// Reduce the workgroup's initialized lanes by halving the stride.
pub(super) fn reduce_lanes(sum: &str, lane: &str, stride: &str) -> String {
    format!(
        "  workgroupBarrier();
  for (var {stride} = 128u; {stride} > 0u; {stride} = {stride} >> 1u) {{
    if ({lane} < {stride}) {{ {sum}[{lane}] = {sum}[{lane}] + {sum}[{lane} + {stride}]; }}
    workgroupBarrier();
  }}"
    )
}

/// Per port (a workgroup each), the sum over its edge's records (`edges`,
/// from `eoff[p]` to `eoff[p + 1]`) of their density deviation the last
/// step with the port links bounced (R_D), into `sums[p]`: what a flow-rate
/// inlet's next step needs (`port_mass`).
pub fn reduce(g: &Grid) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.records(g).add("edges", "array<u32>", false).add("eoff", "array<u32>", false).add("sums", "array<f32>", true);
    b.records_header(g, &mut s);
    writeln!(
        s,
        "var<workgroup> acc: array<f32, 256>;
@compute @workgroup_size(256)
fn main(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wid: vec3<u32>) {{
  let p = wid.x;
  var a = 0.0;
  for (var i = eoff[p] + li; i < eoff[p + 1u]; i = i + 256u) {{ a = a + rget(edges[i], {R_D}u); }}
  acc[li] = a;
{reduce}
  if (li == 0u) {{ sums[p] = acc[0]; }}
}}",
        reduce = reduce_lanes("acc", "li", "k")
    )
    .unwrap();
    b.kernel(s)
}

/// Barrier-free single-workgroup `reduce` for CPU/software adapters
/// (`DeviceType::Cpu`): avoids spawning 256-thread workgroups with 8
/// `workgroupBarrier()` stages per port on every step (costly on lavapipe's
/// `lp_cs_tpool`). Sums only flow-rate ports (`ports[p].x == 3.0`).
pub fn reduce_cpu(g: &Grid) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.records(g).add("edges", "array<u32>", false).add("eoff", "array<u32>", false).add("ports", "array<vec4<f32>>", false).add("sums", "array<f32>", true);
    b.records_header(g, &mut s);
    writeln!(
        s,
        "@compute @workgroup_size(1)
fn main() {{
  let nports = arrayLength(&ports);
  for (var p = 0u; p < nports; p = p + 1u) {{
    if (ports[p].x != 3.0) {{ continue; }}
    var a = 0.0;
    for (var i = eoff[p]; i < eoff[p + 1u]; i = i + 1u) {{ a = a + rget(edges[i], {R_D}u); }}
    sums[p] = a;
  }}
}}"
    )
    .unwrap();
    b.kernel(s)
}

/// The PCG hash `inflow::pcg` steps, and a uniform number in [0, 1) from it.
const RANDOM: &str = "fn pcg(s: ptr<function, u32>) -> u32 {
  *s = *s * 747796405u + 2891336453u;
  let w = ((*s >> ((*s >> 28u) + 4u)) ^ *s) * 277803737u;
  return (w >> 22u) ^ w;
}
fn unit(s: ptr<function, u32>) -> f32 { return f32(pcg(s) >> 8u) / 16777216.0; }
";

/// The synthetic eddy method's eddies (`inflow`), one step on: each moves
/// by its port's step; one that has left the port's box by a face is made
/// again on the opposite face (as far in as it went out), at a uniform point
/// of it, with new signs (Jarrin et al.): the eddies stay uniform over the
/// box whatever the flow's angle to it.
pub fn eddies(g: &Grid) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.add("eddies", "array<vec4<f32>>", true).add("seeds", "array<u32>", true).add("tports", "array<vec4<f32>>", false);
    b.grid_header(g, &mut s);
    s.push_str(RANDOM);
    s.push_str(CELL_MAIN);
    s.push_str(
        "  let k = gid.x + gid.y * u.size.x;
  if (k >= arrayLength(&seeds)) { return; }
  let e = eddies[k];
  let p = bitcast<u32>(e.w) & 65535u;
  let lo = tports[3u * p].xyz; let hi = tports[3u * p + 1u].xyz; let n = tports[3u * p + 2u].xyz;
  var x = e.xyz + n;
  var w = e.w;
  if (any(x < lo) || any(x > hi)) {
    var st = seeds[k];
    // the face it left by: the axis it is furthest out along
    var f = 0u; var far = 0.0;
    for (var a = 0u; a < 3u; a = a + 1u) {
      let o = max(lo[a] - x[a], x[a] - hi[a]);
      if (o > far) { far = o; f = a; }
    }
    var q = lo + vec3<f32>(unit(&st), unit(&st), unit(&st)) * (hi - lo);
    q[f] = select(hi[f] - far, lo[f] + far, x[f] > hi[f]);
    x = q;
    w = bitcast<f32>(p | ((pcg(&st) & 7u) << 16u));
    seeds[k] = st;
  }
  eddies[k] = vec4<f32>(x, w);
}
",
    );
    b.kernel(s)
}

/// A turbulent port's velocity at each of its nodes (`inflow`): its mean
/// plus M v, v the sum of the eddies' tents over its sigma, written to the
/// node's record (R_U), which the step's port closure reads. A workgroup a
/// node, its threads summing a share of the eddies each.
pub fn inflow(g: &Grid) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.records(g).add("inodes", "array<vec4<f32>>", false).add("eddies", "array<vec4<f32>>", false);
    b.add("tports", "array<vec4<f32>>", false);
    b.records_header(g, &mut s);
    writeln!(
        s,
        "var<workgroup> acc: array<vec3<f32>, 256>;
@compute @workgroup_size(256)
fn main(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wid: vec3<u32>) {{
  let i = wid.x + wid.y * 65535u;
  if (6u * i >= arrayLength(&inodes)) {{ return; }}
  let a = inodes[6u * i]; let mean = inodes[6u * i + 1u];
  let m0 = inodes[6u * i + 2u]; let m1 = inodes[6u * i + 3u]; let m2 = inodes[6u * i + 4u];
  let p = bitcast<u32>(m2.w);
  let e0 = bitcast<u32>(tports[3u * p].w); let e1 = bitcast<u32>(tports[3u * p + 1u].w);
  var v = vec3<f32>(0.0);
  for (var k = e0 + li; k < e1; k = k + 256u) {{
    let e = eddies[k];
    let d = abs(a.xyz - e.xyz) / a.w;
    if (all(d < vec3<f32>(1.0))) {{
      let b = bitcast<u32>(e.w) >> 16u;
      let sg = select(vec3<f32>(-1.0), vec3<f32>(1.0), vec3<bool>((b & 1u) != 0u, (b & 2u) != 0u, (b & 4u) != 0u));
      v = v + sg * (1.0 - d.x) * (1.0 - d.y) * (1.0 - d.z);
    }}
  }}
  acc[li] = v;
{reduce}
  if (li != 0u) {{ return; }}
  v = acc[0] * tports[3u * p + 2u].w / (a.w * sqrt(a.w));
  let r = bitcast<u32>(mean.w);
  rset(r, {r0}u, mean.x + dot(m0.xyz, v)); rset(r, {r1}u, mean.y + dot(m1.xyz, v)); rset(r, {r2}u, mean.z + dot(m2.xyz, v));
}}",
        reduce = reduce_lanes("acc", "li", "h"),
        r0 = R_U,
        r1 = R_U + 1,
        r2 = R_U + 2
    )
    .unwrap();
    b.kernel(s)
}

/// Each turbulent port's flux through its links, rescaled to the planned
/// one every step (Poletto, Revell, Craft and Jarrin 2011: the eddies'
/// finite sample brings a flux that varies, each eddy's own being none):
/// a workgroup a port sums its nodes' link fluxes W . u (`inflow::plan`;
/// `tflux`: first node, end, the planned sum, bits), then each node's
/// velocity is scaled by planned over that sum.
pub fn influx(g: &Grid, scale: bool) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.records(g).add("inodes", "array<vec4<f32>>", false).add("tports", "array<vec4<f32>>", false);
    b.add("tflux", "array<vec4<f32>>", true);
    b.records_header(g, &mut s);
    let ru = |a: usize| R_U + a;
    if scale {
        writeln!(
            s,
            "@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {{
  let i = gid.x + gid.y * u.size.x;
  if (6u * i >= arrayLength(&inodes)) {{ return; }}
  let p = bitcast<u32>(inodes[6u * i + 4u].w);
  let t = tflux[p];
  let c = t.z / t.w;
  let r = bitcast<u32>(inodes[6u * i + 1u].w);
  rset(r, {}u, c * rget(r, {}u)); rset(r, {}u, c * rget(r, {}u)); rset(r, {}u, c * rget(r, {}u));
}}",
            ru(0),
            ru(0),
            ru(1),
            ru(1),
            ru(2),
            ru(2)
        )
        .unwrap();
    } else {
        writeln!(
            s,
            "var<workgroup> acc: array<f32, 256>;
@compute @workgroup_size(256)
fn main(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wid: vec3<u32>) {{
  let p = wid.x;
  let t = tflux[p];
  var a = 0.0;
  for (var i = bitcast<u32>(t.x) + li; i < bitcast<u32>(t.y); i = i + 256u) {{
    let r = bitcast<u32>(inodes[6u * i + 1u].w);
    a = a + dot(vec3<f32>(rget(r, {}u), rget(r, {}u), rget(r, {}u)), inodes[6u * i + 5u].xyz);
  }}
  acc[li] = a;
{reduce}
  if (li == 0u) {{ tflux[p].w = acc[0]; }}
}}",
            ru(0),
            ru(1),
            ru(2),
            reduce = reduce_lanes("acc", "li", "k")
        )
        .unwrap();
    }
    b.kernel(s)
}

/// Per series (a workgroup each), the sum over its records of their float
/// `sval[k]` at the last sample times `sscale[k]`: per port (its edge's
/// records, `edges` from `eoff[p]`) its flow (their summed mass, R_MI)
/// and pressure (their mean, R_PI), then the force on the walls along each
/// axis (R_FI of the bodies' walls' sums, listed in `edges` after the
/// ports'), then each piece's (its sums, listed after them); folded with weight `u.w` into its running mean and
/// variance (`acc`: mean, variance; Welford's update, so a small
/// fluctuation of a large mean is not lost to fp32's cancellation).
pub fn series(g: &Grid) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.records(g).add("edges", "array<u32>", false).add("eoff", "array<u32>", false).add("sval", "array<u32>", false);
    b.add("sscale", "array<f32>", false).add("acc", "array<vec2<f32>>", true);
    b.records_header(g, &mut s);
    writeln!(
        s,
        "var<workgroup> sum: array<f32, 256>;
@compute @workgroup_size(256)
fn main(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wid: vec3<u32>) {{
  let k = wid.x;
  var a = 0.0;
  let np = u.cnt;
  let p = select(np + (k - 2u * np) / 3u, k / 2u, k < 2u * np);
  for (var i = eoff[p] + li; i < eoff[p + 1u]; i = i + 256u) {{ a = a + rget(edges[i], sval[k]); }}
  sum[li] = a;
{reduce}
  if (li == 0u) {{
    let x = sum[0] * sscale[k] / f32(max(u.off, 1u));
    let o = acc[k];
    let d = x - o.x;
    let m = o.x + u.w * d;
    acc[k] = vec2<f32>(m, o.y + u.w * (d * (x - m) - o.y));
  }}
}}",
        reduce = reduce_lanes("sum", "li", "h")
    )
    .unwrap();
    b.kernel(s)
}

/// Per workgroup of a body-sorted list of cells (each body's run padded to
/// whole workgroups with u32::MAX), the sums of the mean velocity and its
/// mean squared speed (u.u), and the largest and smallest density deviations (3 p):
/// per body, for the steady-state check, divergence and compressibility.
pub fn monitor() -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.add("order", "array<u32>", false);
    for m in MEANS {
        b.add(m, "array<f32>", false);
    }
    b.add("part", "array<vec4<f32>>", true).wgsl(&mut s);
    write!(
        s,
        "var<workgroup> acc: array<vec4<f32>, 256>;
var<workgroup> top: array<f32, 256>;
var<workgroup> bot: array<f32, 256>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(local_invocation_index) li: u32,
        @builtin(workgroup_id) wid: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {{
  let t = gid.x + gid.y * nw.x * 256u;
  var v = vec4<f32>(0.0);
  var d = -1e30;
  var e = 1e30;
  if (t < arrayLength(&order)) {{
    let id = order[t];
    if (id != 0xffffffffu) {{
      let a = m0[id]; let b = m1[id]; let c = m2[id];
      v = vec4<f32>(a, b, c, m4[id]);
      d = 3.0 * m3[id];
      e = d;
    }}
  }}
  acc[li] = v;
  top[li] = d;
  bot[li] = e;
  workgroupBarrier();
  for (var s = 128u; s > 0u; s = s >> 1u) {{
    if (li < s) {{ acc[li] = acc[li] + acc[li + s]; top[li] = max(top[li], top[li + s]); bot[li] = min(bot[li], bot[li + s]); }}
    workgroupBarrier();
  }}
  let w = wid.x + wid.y * nw.x;
  // (a dispatch's last row runs past the workgroups `part` holds: theirs
  // are not written, where Metal clamped them onto the last)
  if (li == 0u && w < arrayLength(&part) / 2u) {{
    part[2u * w] = acc[0];
    part[2u * w + 1u] = vec4<f32>(top[0], bot[0], 0.0, 0.0);
  }}
}}
"
    )
    .unwrap();
    b.kernel(s)
}
