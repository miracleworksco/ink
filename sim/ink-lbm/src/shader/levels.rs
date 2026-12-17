//! The refinement's kernels: the ledger and the levels' interpolation.

use super::*;

/// The populations a collision leaves at density 1 + `drho`, velocity
/// (ux, uy, uz) and post-collision stress deviator nxx .. nyz (nzz =
/// -(nxx + nyy)), every central moment past the second the Maxwellian's (the
/// cumulant at rates 1: a Gaussian with that stress, Isserlis' moments),
/// written to p{i}[id] by the backward chimera transform (`refine::interp`).
fn gaussian_populations(s: &mut String) {
    let th = lit(1.0 / 3.0);
    let nn = |a: usize, b: usize| {
        let (a, b) = (a.min(b), a.max(b));
        format!("n{}{}", ["x", "y", "z"][a], ["x", "y", "z"][b])
    };
    s.push_str("  let nzz = -(nxx + nyy); let ri = 1.0 / (1.0 + drho);\n");
    for k in 0..27usize {
        let e = [k % 3, (k / 3) % 3, k / 9];
        let order: usize = e.iter().sum();
        let odd = e.iter().filter(|&&v| v == 1).count();
        let v = match (order, odd) {
            (0, _) => "drho".to_string(),
            (2, 0) => {
                let a = e.iter().position(|&v| v == 2).unwrap();
                format!("{th} * drho + {}", nn(a, a))
            }
            (2, _) => {
                let ab: Vec<usize> = (0..3).filter(|&a| e[a] == 1).collect();
                nn(ab[0], ab[1])
            }
            (4, 0) => {
                let ab: Vec<usize> = (0..3).filter(|&a| e[a] == 2).collect();
                let (a, b) = (ab[0], ab[1]);
                format!("{} * drho + {th} * ({} + {}) + ({} * {} + 2.0 * {} * {}) * ri", lit(1.0 / 9.0), nn(a, a), nn(b, b), nn(a, a), nn(b, b), nn(a, b), nn(a, b))
            }
            (4, 2) => {
                let a = e.iter().position(|&v| v == 2).unwrap();
                let bc: Vec<usize> = (0..3).filter(|&x| e[x] == 1).collect();
                let (b, c) = (bc[0], bc[1]);
                format!("{th} * {} + ({} * {} + 2.0 * {} * {}) * ri", nn(b, c), nn(a, a), nn(b, c), nn(a, b), nn(a, c))
            }
            (6, _) => format!(
                "{} * drho + {th} * (nxx * nyy + nyy * nzz + nzz * nxx + 2.0 * (nxy * nxy + nxz * nxz + nyz * nyz)) * ri \
                 + (nxx * nyy * nzz + 2.0 * (nxx * nyz * nyz + nyy * nxz * nxz + nzz * nxy * nxy) + 8.0 * nxy * nxz * nyz) * ri * ri",
                lit(1.0 / 27.0)
            ),
            _ => "0.0".to_string(),
        };
        writeln!(s, "  let nk{}{}{} = {v};", e[0], e[1], e[2]).unwrap();
    }
    let u = ["ux", "uy", "uz"];
    for line in chimera("n") {
        let [k0, k1, k2] = &line.from;
        let (uu, kk) = (u[line.axis], lit(line.rest));
        let [m, z, p] = &line.to;
        writeln!(
            s,
            "  let {z} = {k0} * (1.0 - {uu} * {uu}) - {k2} - 2.0 * {uu} * {k1} - {uu} * {uu} * {kk};
  let {p} = 0.5 * ({k2} + {k1} * (1.0 + 2.0 * {uu}) + ({k0} + {kk}) * ({uu} * {uu} + {uu}));
  let {m} = 0.5 * ({k2} + {k1} * (2.0 * {uu} - 1.0) + ({k0} + {kk}) * ({uu} * {uu} - {uu}));"
        )
        .unwrap();
    }
    for (i, c) in C.iter().enumerate() {
        writeln!(s, "  p{i}[id] = {}; o{i}[id] = p{i}[id]; p{lo}[id] = 0.0; o{lo}[id] = 0.0;", pop("n", *c), lo = LO + i).unwrap();
    }
}

/// A part of the ledger of the mass a level's edge passes (`refine::Ledger`).
#[derive(Clone, Copy, PartialEq)]
pub enum LedgerPart {
    /// After each fine step: its items' populations (read from the set
    /// before the step, `o`), each signed (in or out), summed per workgroup
    /// into `part_f`.
    Fine,
    /// After the coarse step: its items' so, times 8 (a coarse cell's
    /// volume in fine cells), with `part_f`'s (cleared) into `part_c`.
    Coarse,
    /// Then, one thread: what the parts and the items' weights (`wsum`: the
    /// populations are stored less w_k) do not balance, less, over the
    /// coarsest level's cells (`scale`: one over their count, in its
    /// cells' volume), into its `gain`, which its next step adds at rest
    /// to each of them.
    Apply,
}

/// A ledger kernel (`LedgerPart`): its items (`items`, pairs) over the
/// workgroups dispatched, `sets` the level's population sets.
pub fn ledger(part: LedgerPart, wsum: f64, scale: f64, sets: Packing) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    match part {
        LedgerPart::Fine | LedgerPart::Coarse => {
            b.add("items", "array<u32>", false).add("part_f", "array<f32>", true);
            if part == LedgerPart::Coarse {
                b.add("part_c", "array<f32>", true);
            }
            b.populations("o", false, sets).add("u", "uniform", false);
        }
        LedgerPart::Apply => {
            b.add("part_c", "array<f32>", false).add("gain", "array<f32>", true);
        }
    }
    b.wgsl(&mut s);
    if part == LedgerPart::Apply {
        writeln!(
            s,
            "@compute @workgroup_size(1)
fn main() {{
  var t = {};
  for (var g = 0u; g < arrayLength(&part_c); g = g + 1u) {{ t = t + part_c[g]; }}
  gain[0] = gain[0] - t * {};
}}",
            lit(wsum),
            lit(scale)
        )
        .unwrap();
        return b.kernel(s);
    }
    s.push_str(UNIFORM);
    s.push_str("fn rd(k: u32, c: u32) -> f32 {\n  switch k {\n");
    for k in 0..Q {
        writeln!(s, "    case {k}u: {{ return o{k}[c]; }}").unwrap();
    }
    s.push_str("    default: { return 0.0; }\n  }\n}\n");
    writeln!(
        s,
        "var<workgroup> acc: array<f32, 256>;
@compute @workgroup_size(256)
fn main(@builtin(local_invocation_id) lid: vec3<u32>, @builtin(workgroup_id) wid: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {{
  var m = 0.0;
  for (var i = wid.x * 256u + lid.x; i < arrayLength(&items) / 2u; i = i + nw.x * 256u) {{
    let k = items[2u * i + 1u];
    let v = rd(k & 255u, items[2u * i]);
    if ((k >> 8u) != 0u) {{ m = m - v; }} else {{ m = m + v; }}
  }}
  acc[lid.x] = m;
{reduce}
  if (lid.x == 0u) {{ {} }}
}}",
        if part == LedgerPart::Fine { "part_f[wid.x] = part_f[wid.x] + acc[0];" } else { "part_c[wid.x] = 8.0 * acc[0] + part_f[wid.x]; part_f[wid.x] = 0.0;" },
        reduce = reduce_lanes("acc", "lid.x", "h")
    )
    .unwrap();
    b.kernel(s)
}

/// Clears the coarsest level's `gain` once its step has added it.
pub fn clear_gain() -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.add("gain", "array<f32>", true).wgsl(&mut s);
    s.push_str("@compute @workgroup_size(1)\nfn main() { gain[0] = 0.0; }\n");
    b.kernel(s)
}

/// A transfer between refinement levels (`refine`): per destination cell,
/// the compact interpolation of Geier, Greiner and Korvink (2009; in 3D
/// Kutscher, Geier and Krafczyk 2019, eqs. 79-104) from its 8 sources'
/// density, velocity and strain (`refine::SIDE`, slots in `list`): each
/// velocity component quadratic (its trilinear part from the corners'
/// velocities, its x^2, y^2, z^2 terms from the strains' differences across
/// the cube), the density trilinear; at the destination's place in the
/// cube (`pos`, in source cells from its centre; 0 fine to coarse) its
/// density, velocity and gradient, the gradient `eps` times in destination
/// cells (1/2 coarse to fine, 2 fine to coarse). Its stress is that
/// gradient's at the destination's tau (the fluid's, `u.tau`, and the
/// subgrid model's from the gradient), after a collision: -2 rho c_s^2
/// (tau - 1) dev S; its populations the Gaussian's (`gaussian_populations`).
/// Fine to coarse also writes the coarse cell's own state to its side slot,
/// for coarse to fine to read (`list`'s second entry). A destination a
/// row of `list`, a thread each; `sets`, the destination's.
pub fn interp(fine_to_coarse: bool, sets: Packing) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.add("list", "array<u32>", false);
    if !fine_to_coarse {
        b.add("pos", "array<vec4<f32>>", false);
    }
    b.add("sside", "array<f32>", false);
    if fine_to_coarse {
        b.add("dside", "array<f32>", true);
    }
    // (both population sets: the destination's current, `p`, and the other,
    // `o`, which a moving wall's closure reads as the state before the
    // last step: `wall_frame_fill`)
    b.populations("p", true, sets).populations("o", true, sets);
    b.add("u", "uniform", false).wgsl(&mut s);
    s.push_str(UNIFORM);
    s.push_str(SIGMA_OP);
    let (row, first) = if fine_to_coarse { (10, 2) } else { (9, 1) };
    let n = crate::refine::SIDE;
    writeln!(
        s,
        "@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {{
  let t = gid.x + gid.y * nw.x * 256u;
  if (t >= arrayLength(&list) / {row}u) {{ return; }}
  let id = list[t * {row}u];
  var mr = 0.0; var mu = vec3<f32>(0.0);
  var dr = vec3<f32>(0.0); var du = vec3<f32>(0.0); var dv = vec3<f32>(0.0); var dw = vec3<f32>(0.0);
  var pr = vec3<f32>(0.0); var pu = vec3<f32>(0.0); var pv = vec3<f32>(0.0); var pw = vec3<f32>(0.0);
  var tr = 0.0; var tu = 0.0; var tv = 0.0; var tw = 0.0;
  var dexy = vec3<f32>(0.0); var dexz = vec3<f32>(0.0); var deyz = vec3<f32>(0.0); var de1 = vec3<f32>(0.0); var de2 = vec3<f32>(0.0);
  for (var k = 0u; k < 8u; k = k + 1u) {{
    let sb = list[t * {row}u + {first}u + k] * {n}u;
    let sg = vec3<f32>(f32(k & 1u), f32((k >> 1u) & 1u), f32((k >> 2u) & 1u)) * 2.0 - 1.0;
    let pp = vec3<f32>(sg.x * sg.y, sg.x * sg.z, sg.y * sg.z);
    let tt = sg.x * sg.y * sg.z;
    let r = sside[sb]; let ux = sside[sb + 1u]; let uy = sside[sb + 2u]; let uz = sside[sb + 3u];
    mr += r; mu += vec3<f32>(ux, uy, uz);
    dr += sg * r; du += sg * ux; dv += sg * uy; dw += sg * uz;
    pr += pp * r; pu += pp * ux; pv += pp * uy; pw += pp * uz;
    tr += tt * r; tu += tt * ux; tv += tt * uy; tw += tt * uz;
    dexy += sg * sside[sb + 4u]; dexz += sg * sside[sb + 5u]; deyz += sg * sside[sb + 6u];
    de1 += sg * sside[sb + 7u]; de2 += sg * sside[sb + 8u];
  }}
  // trilinear parts: linear (1/4 sum s Q), pairs (1/2 sum s s Q), the triple
  // (sum s s s Q); D_a Q = 1/4 sum s_a Q, the difference of face means
  mr *= 0.125; mu *= 0.125; dr *= 0.25; du *= 0.25; dv *= 0.25; dw *= 0.25;
  pr *= 0.5; pu *= 0.5; pv *= 0.5; pw *= 0.5;
  dexy *= 0.25; dexz *= 0.25; deyz *= 0.25; de1 *= 0.25; de2 *= 0.25;
  // u: a100 du.x a010 du.y a001 du.z, a110 pu.x a101 pu.y a011 pu.z, a111 tu
  // (v with b, w with c); the quadratic terms from the strains
  let b200 = 0.5 * (dexy.x - pu.x); let a020 = 0.5 * (dexy.y - pv.x);
  let c200 = 0.5 * (dexz.x - pu.y); let a002 = 0.5 * (dexz.z - pw.y);
  let c020 = 0.5 * (deyz.y - pv.z); let b002 = 0.5 * (deyz.z - pw.z);
  let a200 = 0.25 * (de1.x + de2.x + pv.x + pw.y);
  let b020 = 0.25 * (de2.y - 2.0 * de1.y + pu.x + pw.z);
  let c002 = 0.25 * (de1.z - 2.0 * de2.z + pu.y + pv.z);
  let a000 = mu.x - 0.25 * (a200 + a020 + a002);
  let b000 = mu.y - 0.25 * (b200 + b020 + b002);
  let c000 = mu.z - 0.25 * (c200 + c020 + c002);
  let x = {px}; let y = {py}; let z = {pz};
  let ux = a000 + du.x * x + du.y * y + du.z * z + a200 * x * x + a020 * y * y + a002 * z * z + pu.x * x * y + pu.y * x * z + pu.z * y * z + tu * x * y * z;
  let uy = b000 + dv.x * x + dv.y * y + dv.z * z + b200 * x * x + b020 * y * y + b002 * z * z + pv.x * x * y + pv.y * x * z + pv.z * y * z + tv * x * y * z;
  let uz = c000 + dw.x * x + dw.y * y + dw.z * z + c200 * x * x + c020 * y * y + c002 * z * z + pw.x * x * y + pw.y * x * z + pw.z * y * z + tw * x * y * z;
  let drho = mr + dr.x * x + dr.y * y + dr.z * z + pr.x * x * y + pr.y * x * z + pr.z * y * z + tr * x * y * z;
  let eps = {eps};
  // the gradient's columns d (u, v, w) / d x_a, in destination cells
  let gx = eps * vec3<f32>(du.x + 2.0 * a200 * x + pu.x * y + pu.y * z + tu * y * z, dv.x + 2.0 * b200 * x + pv.x * y + pv.y * z + tv * y * z, dw.x + 2.0 * c200 * x + pw.x * y + pw.y * z + tw * y * z);
  let gy = eps * vec3<f32>(du.y + 2.0 * a020 * y + pu.x * x + pu.z * z + tu * x * z, dv.y + 2.0 * b020 * y + pv.x * x + pv.z * z + tv * x * z, dw.y + 2.0 * c020 * y + pw.x * x + pw.z * z + tw * x * z);
  let gz = eps * vec3<f32>(du.z + 2.0 * a002 * z + pu.y * x + pu.z * y + tu * x * y, dv.z + 2.0 * b002 * z + pv.y * x + pv.z * y + tv * x * y, dw.z + 2.0 * c002 * z + pw.y * x + pw.z * y + tw * x * y);
  let taud = u.tau + 3.0 * {cs2} * sigma_op(gx, gy, gz);
  let kk = -2.0 / 3.0 * (1.0 + drho) * (taud - 1.0);
  let st = (gx.x + gy.y + gz.z) / 3.0;
  let nxx = kk * (gx.x - st); let nyy = kk * (gy.y - st);
  let nxy = kk * 0.5 * (gy.x + gx.y); let nxz = kk * 0.5 * (gz.x + gx.z); let nyz = kk * 0.5 * (gz.y + gy.z);",
        px = if fine_to_coarse { "0.0".to_string() } else { "pos[t].x".into() },
        py = if fine_to_coarse { "0.0".to_string() } else { "pos[t].y".into() },
        pz = if fine_to_coarse { "0.0".to_string() } else { "pos[t].z".into() },
        eps = if fine_to_coarse { "2.0" } else { "0.5" },
        cs2 = lit(C_SIGMA * C_SIGMA),
    )
    .unwrap();
    if fine_to_coarse {
        writeln!(
            s,
            "  let db = list[t * {row}u + 1u] * {n}u;
  dside[db] = drho; dside[db + 1u] = ux; dside[db + 2u] = uy; dside[db + 3u] = uz;
  dside[db + 4u] = gy.x + gx.y; dside[db + 5u] = gz.x + gx.z; dside[db + 6u] = gz.y + gy.z;
  dside[db + 7u] = gx.x - gy.y; dside[db + 8u] = gx.x - gz.z;"
        )
        .unwrap();
    }
    gaussian_populations(&mut s);
    s.push_str("}\n");
    b.kernel(s)
}
