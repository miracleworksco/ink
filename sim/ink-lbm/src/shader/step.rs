//! The stream-collide kernel (`step`): its parts, its records' classes, and their closures.

use super::*;

/// The per-cell velocity components the step leaves, after the third-order
/// cumulants in each population set (`a{V0 + a}`, `b{V0 + a}`): the next
/// step's subgrid model's gradient and wall law read its neighbours' (a
/// step behind, as the sensor's cumulants). A pass of its own before each
/// step gave the step's own velocity, at the price of pulling every
/// population twice: 124 of 412 bytes a cell a step.
pub const VELOCITY: usize = 3;
/// The first velocity component's place in a population set.
pub const V0: usize = Q + 2 * SENSOR;

/// The cells a kernel of `pull` steps: those with no record, a thread a
/// cell, built without the records' code; or the records', a thread a
/// record, in waves of one class (`Class`, `rorder`, `wclass`). One kernel
/// for both ran the records' code on every warp holding one record's cell
/// (a port's plane or a body's surface across x, the fastest index, reaches
/// most warps) and held the registers it needs for every cell: 128 and
/// spilling, where the bulk alone takes 80.
/// Together on the GB300 a sphere in a channel (20 M cells) ran at 1.34 G
/// updates/s and a periodic box at 6.3; split, 8.0 and 10.3.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    Bulk,
    Records,
    /// Fused bulk + records step for software/CPU adapters (`DeviceType::Cpu`),
    /// avoiding a full thread-pool dispatch barrier between bulk and boundary
    /// records on every step while keeping each workgroup homogeneous.
    All,
}

/// Workgroups of `wg` threads for `count` threads, in rows of as many as a
/// dispatch takes across: (across, rows).
pub fn rows(count: usize, wg: u32) -> (u32, u32) {
    let g = count.div_ceil(wg as usize).max(1);
    let gx = g.min(65535);
    (gx as u32, g.div_ceil(gx) as u32)
}

/// What a record's links and node take, as bits: a wall of the field
/// (`Link::Wall`), a port, a box code (a face, free, slip, bounce), the
/// wall law. The records kernel closes a record's links with its class's
/// code alone: the records are in waves of one class each (`WAVE` threads,
/// `gpu::classes`), each wave's class in `wclass`, so a wave takes one
/// branch. One closure for every record held the code of all for each of 26
/// links (a port link's extrapolation, a free face's equilibrium): 210-370 KB
/// of machine code and 246 registers, on a car's wall too. The waves keep the records' own
/// order (by cell): sorted by class instead, a 100 M cell channel's port
/// records, whose closures wait longest on memory, ran together at the end
/// with nothing to hide behind, and its records took 3.6 ms a step against
/// 2.4 in their order. (A kernel a class, each dispatch's last wave waited
/// for: the derby car's few hundred records with a wall and a face cost
/// 16-22 us a step, more than its 8100 walls.)
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct Class(pub u8);

impl Class {
    pub const WALL: u8 = 1;
    pub const PORT: u8 = 2;
    pub const FACE: u8 = 4;
    pub const LAW: u8 = 8;
    /// Its wall links' force is summed by kind, down its chain of shares
    /// (`R_SH`), not all in its own sums.
    pub const SPLIT: u8 = 16;
    /// Every record's code: a kernel that takes any record.
    pub const ALL: Class = Class(31);
    fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }
}

/// The stream-collide kernel: the pull and the link closures, then the
/// collision.
pub fn step(g: &Grid, part: Part) -> Kernel {
    let mut s = String::new();
    let mut b = Bindings::new();
    b.populations("a", false, g.sets).populations("b", true, g.sets);
    b.add("kind", "array<u32>", false).add("ports", "array<vec4<f32>>", false);
    b.add("sums", "array<f32>", false).records(g);
    match part {
        Part::Bulk | Part::All => b.add("bulk", "array<u32>", false),
        Part::Records => b.add("rorder", "array<u32>", false).add("wclass", "array<u32>", false),
    };
    if g.sources {
        b.add("src", "array<u32>", false).add("side", "array<f32>", true);
    }
    if g.gain {
        b.add("gain", "array<f32>", false);
    }
    if g.layer {
        b.add("wmr", "array<u32>", false).add("wmd", "array<f32>", false);
    }
    if g.wall_moving {
        b.add("motions", "array<vec4<f32>>", false);
    }
    for t in TOTAL {
        b.add(t, "array<f32>", true);
    }
    b.records_header(g, &mut s);
    s.push_str(SIGMA_OP);
    s.push_str(MUSKER);
    s.push_str(DF64);
    writeln!(s, "fn walled(c: u32) -> bool {{ return (kind[c] & 3u) == 2u && bitcast<u32>(rget(kind[c] >> 2u, {R_PORT}u)) == 0u; }}").unwrap();
    // (the records' kernel in workgroups of RWG: at 256 the driver held its
    // registers to 128 and spilled)
    let wg = match part {
        Part::Bulk => WG,
        Part::Records => RWG,
        Part::All => CPU_WG,
    };
    writeln!(s, "@compute @workgroup_size({wg})\nfn main(@builtin(global_invocation_id) gid: vec3<u32>) {{").unwrap();
    match part {
        // k a constant: the records' code folds away
        // the bulk cells alone, a thread each: over the whole box, solid
        // cells' threads ended at once, and a driver that splits a
        // dispatch into one even run of workgroups a thread (lavapipe)
        // left the threads whose runs were mostly solid idle
        Part::Bulk => writeln!(s, "  let i = gid.x + gid.y * u.size.x;\n  if (i >= u.size.y) {{ return; }}\n  let id = bulk[i];\n  let k = 0u;").unwrap(),
        // (a wave's padding, u32::MAX; a record's cell a finer level covers
        // is solid)
        Part::Records => writeln!(
            s,
            "  let rr = gid.x + gid.y * u.size.w;\n  if (rr >= u.size.z) {{ return; }}\n  let r0 = rorder[rr];\n  if (r0 == 0xffffffffu) {{ return; }}\n  let wc = wclass[rr / {WAVE}u];\n  let id = bitcast<u32>(rget(r0, {R_CELL}u));\n  let k = kind[id];\n  if ((k & 3u) == 1u) {{ return; }}",
        )
        .unwrap(),
        // Fused active list (homogeneous pure-bulk and pure-record workgroups
        // interleaved evenly across the dispatch, padded with u32::MAX).
        Part::All => writeln!(
            s,
            "  let i = gid.x + gid.y * u.size.w;\n  if (i >= u.size.z) {{ return; }}\n  let id = bulk[i];\n  if (id == 0xffffffffu) {{ return; }}\n  let k = kind[id];",
        )
        .unwrap(),
    }
    s.push_str(COORDS);
    for (j, c) in C.iter().enumerate() {
        let src = at(Link::Pull.source(*c).unwrap());
        writeln!(s, "  var f{j} = a{j}[{src}]; var l{j} = a{}[{src}];", LO + j).unwrap();
    }
    s.push_str("  var edge = 0u;\n");
    match part {
        Part::Bulk => {
            s.push_str("  if ((k & 3u) == 2u) {\n");
            closure(g, Class::ALL, &mut s);
            s.push_str("  }\n");
        }
        Part::Records => {
            for (n, class) in g.classes.iter().enumerate() {
                writeln!(s, "  {}if (wc == {n}u) {{", if n > 0 { "else " } else { "" }).unwrap();
                closure(g, *class, &mut s);
                s.push_str("  }\n");
            }
        }
        Part::All => {
            let present = Class(g.classes.iter().fold(0u8, |a, c| a | c.0));
            if present.0 != 0 {
                s.push_str("  if ((k & 3u) == 2u) {\n");
                closure(g, present, &mut s);
                s.push_str("  }\n");
            }
        }
    }
    collide(g, &mut s);
    s.push_str("  if (u.collect.x != 0u) { t0[id] += ux; t1[id] += uy; t2[id] += uz; t3[id] += drho / 3.0; t4[id] += ux * ux + uy * uy + uz * uz; }\n");
    s.push_str("}\n");
    b.kernel(s)
}

/// A record's closures, with its class's code alone (`Class`): its links
/// (walls, ports, box faces), its port's mass, the wall law (the step's).
pub(super) fn closure(g: &Grid, class: Class, s: &mut String) {
    s.push_str("    let r = k >> 2u;\n    var dm = vec2<f32>(0.0);\n");
    // the record's link codes, read once (`port_state` and the links use them)
    for j in 1..Q {
        writeln!(s, "    let c{j} = rget(r, {}u);", R_Q + j - 1).unwrap();
    }
    let (walls, ports, faces) = (class.has(Class::WALL), class.has(Class::PORT), class.has(Class::FACE));
    port_state(g, ports, s);
    if faces && g.codes.iter().any(|l| matches!(l, Link::Free(_))) {
        // the node's velocity, which a free face's state is taken from
        let a = |i: usize| format!("a{i}[id]");
        let [gx, gy, gz] = g.accel();
        writeln!(
            s,
            "    let r_fr = 1.0 / (1.0 + {});\n    let u_fr = vec3<f32>({}, {}, {}) * r_fr - 0.5 * vec3<f32>({gx}, {gy}, {gz});",
            (0..Q).map(a).collect::<Vec<_>>().join(" + "),
            moment(0, a),
            moment(1, a),
            moment(2, a)
        )
        .unwrap();
    }
    if walls && g.wall_moving {
        // the node's wall's motion (`motions`)
        // and the node's density, which Ladd's term scales with
        // (per link, `geometry::motion`)
        for k in 0..crate::geometry::MOTION_WORDS {
            writeln!(s, "    let wv{k} = bitcast<u32>(rget(r, {}u));", R_V + k).unwrap();
        }
        writeln!(
            s,
            "    let wm = {};\n    let rwv = 1.0 + {};",
            (0..crate::geometry::MOTION_WORDS).map(|k| format!("wv{k}")).collect::<Vec<_>>().join(" | "),
            (0..Q).map(|i| format!("a{i}[id]")).collect::<Vec<_>>().join(" + ")
        )
        .unwrap();
    }
    if faces && g.moving.contains(&true) {
        // the node's density, which Ladd's term scales with
        writeln!(s, "    let rho_w = 1.0 + {};", (0..Q).map(|i| format!("a{i}[id]")).collect::<Vec<_>>().join(" + ")).unwrap();
        writeln!(s, "    let wp = bitcast<u32>(rget(r, {R_W}u));").unwrap();
    }
    // (a node with a moving wall's link: of the field, its motion's bits;
    // a moving face's, its code)
    let mut cond: Vec<String> = vec![];
    if walls && g.wall_moving {
        cond.push("wm != 0u".into());
    }
    if faces {
        for l in &g.codes {
            if let Link::Face(f) = *l
                && g.moving[f]
            {
                cond.extend((1..Q).map(|j| format!("c{j} == {}", lit(l.code() as f64))));
            }
        }
    }
    if !cond.is_empty() {
        wall_frame_fill(&cond.join(" || "), s);
        // (its stress the mean of two steps', as at a port's edge: `collide`)
        writeln!(s, "    if ({}) {{ edge = r + 1u; }}", cond.join(" || ")).unwrap();
    }
    for j in 1..Q {
        writeln!(s, "    {{ let q = c{j};").unwrap();
        close_link(g, j, walls, faces, ports, s);
        s.push_str("    }\n");
    }
    // Interpolated bounce-back does not conserve mass: a closed flow would
    // lose or gain it without end. Each wall link's defect goes to the rest
    // population here (Bao, Yuan and Schaefer 2008), so what leaves for the
    // wall comes back, as with plain bounce-back.
    s.push_str("    { let d0 = dd_add(vec2<f32>(f0, l0), dm); f0 = d0.x; l0 = d0.y; }\n");
    port_mass(g, s);
    if class.has(Class::LAW) {
        wall_law(g, s);
    }
    // Accumulate the exchange of the step actually taken, while its
    // incoming and outgoing populations are in registers: every wall
    // link's into the record's sums, or, where its walls are of more than
    // one kind, each sum's own links' (R_LM) down its chain: the record's,
    // then its shares' (R_SH).
    let e = |j: usize| format!("vec3<f32>({}, {}, {}) * (a{}[id] + f{j})", lit(C[opp(j)][0] as f64), lit(C[opp(j)][1] as f64), lit(C[opp(j)][2] as f64), opp(j));
    let add =
        |t: &str| ["x", "y", "z"].iter().enumerate().map(|(a, axis)| format!("rset({t}, {}u, rget({t}, {}u) + sf.{axis});", R_FI + a, R_FI + a)).collect::<Vec<_>>().join(" ");
    if walls && class.has(Class::SPLIT) {
        s.push_str("    var sm = r;\n    loop {\n");
        writeln!(s, "      let lm = bitcast<u32>(rget(sm, {R_LM}u));\n      var sf = vec3<f32>(0.0);").unwrap();
        for j in 1..Q {
            writeln!(s, "      if ((lm & {}u) != 0u) {{ sf += {}; }}", 1u32 << j, e(j)).unwrap();
        }
        writeln!(s, "      {}\n      sm = bitcast<u32>(rget(sm, {R_SH}u));\n      if (sm == 0u) {{ break; }}\n    }}", add("sm")).unwrap();
    } else if walls {
        s.push_str("    var sf = vec3<f32>(0.0);\n");
        for j in 1..Q {
            writeln!(s, "    if (c{j} > 0.0) {{ sf += {}; }}", e(j)).unwrap();
        }
        writeln!(s, "    {}", add("r")).unwrap();
    }
    writeln!(s, "    rset(r, {R_MI}u, rget(r, {R_MI}u) + rget(r, {R_M}u));").unwrap();
}
