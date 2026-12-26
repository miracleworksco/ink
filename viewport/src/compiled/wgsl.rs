use super::{Changing, Step, arity, grid_of, interval_of, plain};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

const COORDS: [&str; 3] = ["x", "y", "z"];

/// What a formula's shader code says of it.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Says {
    /// Its value, slope and ranges: what a proving march reads.
    All,
    /// Its value and slope alone.
    Sampled,
}

/// A formula's range as text (`Changing::range_shape`): its steps, a `LEAF` on either side of the kind and the number of each
/// of its `leaves`, in the order they are read.
pub(crate) struct RangeShape {
    pub steps: String,
    pub leaves: Vec<Leaf>,
}

pub(crate) const LEAF: char = '\u{1}';

/// What a range reads that another formula of its shape may read otherwise: a moment of its own, by its number, or a
/// constant, the bits of its interval's ends.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Leaf {
    Moment(u32),
    Const(u32, u32),
}

impl Leaf {
    pub fn wgsl(self) -> String {
        match self {
            Leaf::Moment(i) => format!("iv_moment(changing_moment({i}u))"),
            Leaf::Const(lo, hi) => format!("vec2f({}, {})", lit(f32::from_bits(lo)), lit(f32::from_bits(hi))),
        }
    }
}

/// Step `s`'s range from its operands' (`power`: `Changing::powi`'s of a power), called `i`, and what is written before it.
fn range_step(s: &Step, i: usize, [a, b, c]: [&str; 3], power: Option<i32>) -> (String, String) {
    let mut pre = String::new();
    let r = match s.op {
        1..=3 => {
            let ax = COORDS[s.op as usize - 1];
            format!("iv_coord(a{ax}.x, a{ax}.y)")
        }
        5 => format!("iv_neg({a})"),
        6 => format!("iv_abs({a})"),
        7 => format!("iv_sqrt({a})"),
        8 => format!("iv_sq({a})"),
        9 => format!("iv_exp({a})"),
        10 => format!("iv_log({a})"),
        11 | 12 => {
            pre = format!("let c{i} = iv_sincos({a});");
            format!("c{i}.{}", if s.op == 11 { "xy" } else { "zw" })
        }
        13 => format!("iv_tan({a})"),
        14 => format!("iv_floor({a})"),
        15 => format!("iv_add({a}, {b})"),
        16 => format!("iv_sub({a}, {b})"),
        17 => format!("iv_mul({a}, {b})"),
        18 => format!("iv_div({a}, {b})"),
        19 => format!("iv_min({a}, {b})"),
        20 => format!("iv_max({a}, {b})"),
        21 => format!("iv_atan2({a}, {b})"),
        22 => match power {
            Some(k) => format!("iv_powi({a}, {k})"),
            None => format!("iv_pow({a}, {b})"),
        },
        23 => format!("iv_emax({a}, {b})"),
        24 => format!("iv_select({a}, {b}, {c})"),
        25 => {
            let (g, m) = grid_of(s.v);
            format!("grid_range({g}u, {m}u, {a}, {b}, {c})")
        }
        op => panic!("step {op} in space"),
    };
    (pre, r)
}

impl Changing {
    pub fn wgsl(&self, name: &str, moment: &dyn Fn(usize) -> String) -> String {
        self.text(name, moment, None, Says::All)
    }

    /// Only what a sampling march calls: the value and the slope (no ranges
    /// for the proving marches, which are most of the text).
    pub fn wgsl_sampled(&self, name: &str, moment: &dyn Fn(usize) -> String) -> String {
        self.text(name, moment, None, Says::Sampled)
    }

    /// A whole constant power below 64: `pow` as repeated products.
    fn powi(&self, j: u32) -> Option<i32> {
        (self.kinds[j as usize] == 0).then(|| self.code[j as usize].v).filter(|k| *k == k.floor() && k.abs() < 64.0).map(|k| k as i32)
    }

    /// What tells whether a box can hold any of it, every piece looked at: its range there, in an order its shape alone
    /// decides, so that formulas of one shape (the cores of a cable, each along its own bends) are one text.
    pub(crate) fn range_shape(&self) -> RangeShape {
        let mut shape: Vec<u64> = Vec::with_capacity(self.code.len());
        for (i, s) in self.code.iter().enumerate() {
            let mut h = std::hash::DefaultHasher::new();
            self.kinds[i].hash(&mut h);
            if self.kinds[i] == 2 {
                (s.op, if s.op == 25 { s.v.to_bits() } else { 0 }).hash(&mut h);
                let power = if s.op == 22 { self.powi(s.b) } else { None };
                power.hash(&mut h);
                for j in self.range_reads(i as u32, &shape) {
                    shape[j as usize].hash(&mut h);
                }
            }
            shape.push(h.finish());
        }
        let (op, mut pieces, ..) = self.owners();
        let mut out = RangeShape { steps: String::new(), leaves: Vec::new() };
        let mut named = HashMap::new();
        if op == 0 {
            let root = self.range_steps(self.code.len() as u32 - 1, &shape, &mut out, &mut named);
            out.steps += &format!("  return {root};\n");
            return out;
        }
        pieces.sort_by_key(|&p| shape[p as usize]);
        let (least, m) = if op == 19 { ("IV_INF", "min") } else { ("IV_NEG_INF", "max") };
        out.steps += &format!("  var r = vec2f({least});\n");
        for p in pieces {
            let v = self.range_steps(p, &shape, &mut out, &mut named);
            out.steps += &format!("  r = iv_{m}(r, {v});\n");
        }
        out.steps += "  return r;\n";
        out
    }

    /// The steps `i`'s range is worked out from, of a sum, a product, a least or a greatest by their shapes: `a + b` is `b + a`.
    fn range_reads(&self, i: u32, shape: &[u64]) -> Vec<u32> {
        let s = &self.code[i as usize];
        let one = s.op == 22 && self.powi(s.b).is_some();
        let mut reads = [s.a, s.b, s.c][..if one { 1 } else { arity(s.op) }].to_vec();
        if matches!(s.op, 15 | 17 | 19 | 20) {
            reads.sort_by_key(|&j| shape[j as usize]);
        }
        reads
    }

    /// Step `i`'s range and all it is worked out from, each once (`named`): what it is called.
    fn range_steps(&self, i: u32, shape: &[u64], out: &mut RangeShape, named: &mut HashMap<u32, usize>) -> String {
        let s = &self.code[i as usize];
        let leaf = match self.kinds[i as usize] {
            0 => {
                let (lo, hi) = interval_of(s.v);
                Leaf::Const(lo.to_bits(), hi.to_bits())
            }
            1 => Leaf::Moment(self.frontier.binary_search(&i).expect("a moment read is in the frontier") as u32),
            _ => {
                if let Some(k) = named.get(&i) {
                    return format!("r{k}");
                }
                let power = if s.op == 22 { self.powi(s.b) } else { None };
                let mut of = [String::new(), String::new(), String::new()];
                for (of, j) in of.iter_mut().zip(self.range_reads(i, shape)) {
                    *of = self.range_steps(j, shape, out, named);
                }
                let k = named.len();
                named.insert(i, k);
                let (pre, r) = range_step(s, k, [&of[0], &of[1], &of[2]], power);
                if !pre.is_empty() {
                    out.steps += &format!("  {pre}\n");
                }
                out.steps += &format!("  let r{k} = {r};\n");
                return format!("r{k}");
            }
        };
        out.leaves.push(leaf);
        format!("{LEAF}{}{}{LEAF}", if matches!(leaf, Leaf::Const(..)) { 'c' } else { 'm' }, out.leaves.len() - 1)
    }

    pub fn wgsl_paint(&self, name: &str, roots: &[i32; 6], moment: &dyn Fn(usize) -> String) -> String {
        self.text(name, moment, Some(roots), Says::All)
    }

    fn text(&self, name: &str, moment: &dyn Fn(usize) -> String, paint: Option<&[i32; 6]>, says: Says) -> String {
        let at: HashMap<u32, usize> = self.moment_frontier(paint).enumerate().map(|(k, i)| (i, k)).collect();
        let opnd = |j: u32| -> String {
            match self.kinds[j as usize] {
                0 => lit(plain(self.code[j as usize].v)),
                1 => moment(at[&j]),
                _ => format!("v{j}"),
            }
        };
        let dop = |j: u32| -> String { if self.kinds[j as usize] == 2 { format!("d{j}") } else { "vec3f(0.0)".into() } };
        let rop = |j: u32| -> String {
            match self.kinds[j as usize] {
                0 => {
                    let (lo, hi) = interval_of(self.code[j as usize].v);
                    format!("vec2f({}, {})", lit(lo), lit(hi))
                }
                1 => format!("iv_moment({})", moment(at[&j])),
                _ => format!("r{j}"),
            }
        };
        let qop = |j: u32| -> String { if self.kinds[j as usize] == 2 { format!("q{j}") } else { "vec2f(0.0)".into() } };
        let mut jumpy = vec![false; self.code.len()];
        for (i, s) in self.code.iter().enumerate() {
            if self.kinds[i] == 2 {
                jumpy[i] = s.op == 14 || s.op == 24 || [s.a, s.b, s.c][..arity(s.op)].iter().any(|&j| jumpy[j as usize]);
            }
        }
        let jop = |j: u32| -> String { if jumpy[j as usize] { format!("j{j}") } else { "vec2f(0.0)".into() } };
        let step = |i: usize, mode: u32, ind: &str| -> String {
            let s = &self.code[i];
            let n = arity(s.op);
            let read = |k: usize, j: u32, f: &dyn Fn(u32) -> String| if k < n { f(j) } else { String::new() };
            if mode == 2 || mode == 4 {
                let (a, b, c) = (read(0, s.a, &rop), read(1, s.b, &rop), read(2, s.c, &rop));
                let (pre, r) = range_step(s, i, [&a, &b, &c], if s.op == 22 { self.powi(s.b) } else { None });
                let pre = if pre.is_empty() { pre } else { format!("{ind}{pre}\n") };
                let mut out = format!("{pre}{ind}let r{i} = {r};\n");
                if mode == 4 {
                    let (qa, qb, qc) = (read(0, s.a, &qop), read(1, s.b, &qop), read(2, s.c, &qop));
                    let q = match s.op {
                        1..=3 => format!("iv_exact(dir.{})", COORDS[s.op as usize - 1]),
                        5 => format!("iv_neg({qa})"),
                        6 => format!("dr_abs({a}, {qa})"),
                        7 => format!("dr_sqrt({a}, {qa})"),
                        8 => format!("iv_mul(iv_mul(vec2f(2.0), {a}), {qa})"),
                        9 => format!("iv_mul(r{i}, {qa})"),
                        10 => format!("dr_log({a}, {qa})"),
                        11 => format!("iv_mul(c{i}.zw, {qa})"),
                        12 => format!("iv_neg(iv_mul(c{i}.xy, {qa}))"),
                        13 => format!("iv_mul(iv_add(vec2f(1.0), iv_sq(r{i})), {qa})"),
                        14 | 24 => "vec2f(0.0)".into(),
                        15 => format!("iv_add({qa}, {qb})"),
                        16 => format!("iv_sub({qa}, {qb})"),
                        17 => format!("iv_add(iv_mul({a}, {qb}), iv_mul({b}, {qa}))"),
                        18 => format!("dr_div({a}, {qa}, {b}, {qb})"),
                        19 => format!("dr_min({a}, {qa}, {b}, {qb})"),
                        20 => format!("dr_min(iv_neg({a}), {qa}, iv_neg({b}), {qb})"),
                        21 => format!("dr_atan2({a}, {qa}, {b}, {qb})"),
                        22 => match self.powi(s.b) {
                            Some(k) => format!("dr_powi({a}, {qa}, {k})"),
                            None => format!("dr_pow({a}, {qa}, {b}, {qb}, r{i})"),
                        },
                        23 => format!("dr_emax({qa}, {qb})"),
                        25 => {
                            let (g, m) = grid_of(s.v);
                            format!("grid_dq({g}u, {m}u, {a}, {b}, {c}, {qa}, {qb}, {qc})")
                        }
                        op => panic!("step {op} in space"),
                    };
                    let (q, j) = if !jumpy[i] {
                        (q, None)
                    } else {
                        let (ja, jb, jc) = (read(0, s.a, &jop), read(1, s.b, &jop), read(2, s.c, &jop));
                        match s.op {
                            5 | 6 => (q, Some(ja)),
                            11 | 12 => (q, Some(format!("iv_min({ja}, vec2f(2.0))"))),
                            8 => (q, Some(format!("iv_add(iv_mul(iv_mul(vec2f(2.0), iv_abs({a})), {ja}), iv_sq({ja}))"))),
                            14 => ("vec2f(0.0)".into(), Some(format!("dr_jfloor({a})"))),
                            15 | 16 | 23 => (q, Some(format!("iv_add({ja}, {jb})"))),
                            17 => (q, Some(format!("iv_add(iv_add(iv_mul(iv_abs({b}), {ja}), iv_mul(iv_abs({a}), {jb})), iv_mul({ja}, {jb}))"))),
                            19 | 20 => (q, Some(format!("iv_hull({ja}, {jb})"))),
                            24 => (
                                format!("select(select(iv_hull({qb}, {qc}), {qc}, {a}.x >= 0.0), {qb}, {a}.y < 0.0)"),
                                Some(format!("select(select(iv_add(iv_hull({jb}, {jc}), iv_abs(iv_sub({b}, {c}))), {jc}, {a}.x >= 0.0), {jb}, {a}.y < 0.0)")),
                            ),
                            _ => ("iv_all()".into(), Some("vec2f(0.0)".into())),
                        }
                    };
                    out += &format!("{ind}let q{i} = {q};\n");
                    if let Some(j) = j {
                        out += &format!("{ind}let j{i} = {j};\n");
                    }
                }
                return out;
            }
            let (a, b, c) = (read(0, s.a, &opnd), read(1, s.b, &opnd), read(2, s.c, &opnd));
            let (da, db, dc) = (read(0, s.a, &dop), read(1, s.b, &dop), read(2, s.c, &dop));
            let v = match s.op {
                1..=3 => format!("p.{}", COORDS[s.op as usize - 1]),
                5 => format!("-{a}"),
                6 => format!("abs({a})"),
                7 => format!("sqrt(max({a}, 0.0))"),
                8 => format!("{a} * {a}"),
                9 => format!("exp({a})"),
                10 => format!("select(0.0, log({a}), {a} > 0.0)"),
                11 => format!("sin({a})"),
                12 => format!("cos({a})"),
                13 => format!("select(0.0, tan({a}), cos({a}) != 0.0)"),
                14 => format!("floor({a})"),
                15 => format!("{a} + {b}"),
                16 => format!("{a} - {b}"),
                17 => format!("{a} * {b}"),
                18 => format!("select(0.0, {a} / {b}, {b} != 0.0)"),
                19 => format!("min({a}, {b})"),
                20 => format!("max({a}, {b})"),
                21 => format!("atan2({a}, {b})"),
                22 => format!("c_power({a}, {b})"),
                23 => format!("emax({a}, {b})"),
                24 => format!("select({c}, {b}, {a} < 0.0)"),
                25 => {
                    let (g, m) = grid_of(s.v);
                    format!("grid_value({g}u, {m}u, vec3f({a}, {b}, {c}))")
                }
                op => panic!("step {op} in space"),
            };
            let mut out = format!("{ind}let v{i} = {v};\n");
            if mode == 1 {
                let d = match s.op {
                    1 => "vec3f(1.0, 0.0, 0.0)".into(),
                    2 => "vec3f(0.0, 1.0, 0.0)".into(),
                    3 => "vec3f(0.0, 0.0, 1.0)".into(),
                    5 => format!("-{da}"),
                    6 => format!("select({da}, -{da}, {a} < 0.0)"),
                    7 => format!("select(vec3f(0.0), {da} * (0.5 / v{i}), {a} > 0.0)"),
                    8 => format!("2.0 * {a} * {da}"),
                    9 => format!("v{i} * {da}"),
                    10 => format!("select(vec3f(0.0), {da} / {a}, {a} > 0.0)"),
                    11 => format!("cos({a}) * {da}"),
                    12 => format!("-sin({a}) * {da}"),
                    13 => format!("select(vec3f(0.0), {da} / (cos({a}) * cos({a})), cos({a}) != 0.0)"),
                    14 => "vec3f(0.0)".into(),
                    15 => format!("{da} + {db}"),
                    16 => format!("{da} - {db}"),
                    17 => format!("{a} * {db} + {b} * {da}"),
                    18 => format!("select(vec3f(0.0), ({da} - v{i} * {db}) / {b}, {b} != 0.0)"),
                    19 => format!("select({db}, {da}, {a} < {b})"),
                    20 => format!("select({db}, {da}, {a} > {b})"),
                    21 => format!("atan2_slope({a}, {b}, {da}, {db})"),
                    22 => format!("select(vec3f(0.0), v{i} * ({b} / {a} * {da} + log(max({a}, 1e-30)) * {db}), {a} > 0.0)"),
                    23 => format!("emax_slope({a}, {b}, {da}, {db}, v{i})"),
                    24 => format!("select({dc}, {db}, {a} < 0.0)"),
                    25 => {
                        let (g, m) = grid_of(s.v);
                        let terms: Vec<String> = [(0, &da), (1, &db), (2, &dc)]
                            .iter()
                            .filter(|(k, d)| m >> k & 1 == 0 && d.as_str() != "vec3f(0.0)")
                            .map(|(k, d)| format!("grid_value({g}u, {}u, vec3f({a}, {b}, {c})) * {d}", m | 1 << k))
                            .collect();
                        if terms.is_empty() { "vec3f(0.0)".into() } else { terms.join(" + ") }
                    }
                    _ => unreachable!(),
                };
                out += &format!("{ind}let d{i} = {d};\n");
            }
            out
        };
        if let Some(roots) = paint {
            let mut out = format!("fn {name}(p: vec3f) -> array<f32, 6> {{\n");
            for i in (0..self.code.len()).filter(|&i| self.kinds[i] == 2) {
                out += &step(i, 0, "  ");
            }
            let ch: Vec<String> = roots.iter().map(|&r| if r < 0 { "-1e30".into() } else { opnd(r as u32) }).collect();
            out += &format!("  return array<f32, 6>({});\n}}\n", ch.join(", "));
            return out;
        }
        let (op, pieces, owner, chain) = self.owners();
        let mut out = String::new();
        let modes: &[u32] = match says {
            Says::All => &[0, 1, 2, 4],
            Says::Sampled => &[0, 1],
        };
        for &mode in modes {
            let (args, ret, sfx) = match mode {
                0 => ("p: vec3f", "f32", ""),
                1 => ("p: vec3f", "vec4f", "_slope"),
                2 => ("ax: vec2f, ay: vec2f, az: vec2f", "vec2f", "_range"),
                _ => ("ax: vec2f, ay: vec2f, az: vec2f, dir: vec3f", "vec4f", "_drange"),
            };
            out += &format!("fn {name}{sfx}({args}, pieces: u32) -> {ret} {{\n");
            if mode >= 2 {
                out += "  iv_begin();\n";
                if self.unprovable.is_some() {
                    out += if mode == 2 { "  return iv_all();\n}\n" } else { "  dr_jump = IV_INF;\n  return vec4f(iv_all(), iv_all());\n}\n" };
                    continue;
                }
            }
            if op == 0 {
                for i in (0..self.code.len()).filter(|&i| self.kinds[i] == 2) {
                    out += &step(i, mode, "  ");
                }
                let n = self.code.len() as u32 - 1;
                out += &match mode {
                    0 => format!("  return {};\n}}\n", opnd(n)),
                    1 => format!("  return vec4f({}, {});\n}}\n", opnd(n), dop(n)),
                    2 => format!("  return {};\n}}\n", rop(n)),
                    _ => format!("  dr_jump = {}.y;\n  return vec4f({}, {});\n}}\n", jop(n), rop(n), qop(n)),
                };
                continue;
            }
            let indexed = self.indexed();
            if !indexed {
                for i in (0..self.code.len()).filter(|&i| owner[i] == Some(usize::MAX) && !chain[i]) {
                    out += &step(i, mode, "  ");
                }
            }
            let (start, better) = if op == 19 { ("0x7f7fffffu", "<") } else { ("0xff7fffffu", ">") };
            let istart = if op == 19 { "IV_INF" } else { "IV_NEG_INF" };
            out += &match mode {
                2 => format!("  var r = vec2f({istart});\n"),
                4 => format!("  var r = vec4f(vec2f({istart}), vec2f(0.0));\n"),
                _ => format!("  var r = bitcast<f32>({start});\n"),
            };
            if mode == 1 {
                out += "  var g = vec3f(0.0);\n";
            }
            if mode == 4 {
                out += "  var rj = vec2f(0.0);\n";
            }
            if indexed {
                out += "  var pw = 0xffffffffu;\n";
            }
            for (k, &root) in pieces.iter().enumerate() {
                if indexed {
                    if k % 32 == 0 {
                        out += &format!("  if pieces != 0xffffffffu {{\n    pw = geo_word(pieces + {}u);\n  }}\n  if pw != 0u {{\n", k / 32);
                    }
                    out += &format!("  if ((pw >> {}u) & 1u) != 0u {{\n", k % 32);
                    for &i in &self.closures()[k] {
                        out += &step(i as usize, mode, "    ");
                    }
                } else {
                    out += &format!("  if (pieces & {}u) != 0u {{\n", 1u32 << k.min(31));
                    for i in (0..self.code.len()).filter(|&i| owner[i] == Some(k) && !chain[i]) {
                        out += &step(i, mode, "    ");
                    }
                }
                let v = if mode == 2 || mode == 4 { rop(root) } else { opnd(root) };
                let m = if op == 19 { "min" } else { "max" };
                out += &match mode {
                    1 => format!("    if {v} {better} r {{\n      r = {v};\n      g = {};\n    }}\n", dop(root)),
                    4 if op == 19 => format!("    r = dr_union(r, vec4f({v}, {}));\n", qop(root)),
                    4 => format!("    r = dr_cut(r, vec4f({v}, {}));\n", qop(root)),
                    2 => format!("    r = iv_{m}(r, {v});\n"),
                    _ => format!("    r = {m}(r, {v});\n"),
                };
                if mode == 4 {
                    out += &format!("    rj = iv_hull(rj, {});\n", jop(root));
                }
                out += "  }\n";
                if indexed && (k % 32 == 31 || k + 1 == pieces.len()) {
                    out += "  }\n";
                }
            }
            out += match mode {
                1 => "  return vec4f(r, g);\n}\n",
                4 => "  dr_jump = rj.y;\n  return r;\n}\n",
                _ => "  return r;\n}\n",
            };
        }
        if says == Says::All {
            out += &format!(
                "fn {name}_err(p: vec3f, pe: vec3f, pieces: u32) -> vec2f {{\n  let b = iv_box(p, pe);\n  return iv_midrad({name}_range(b[0], b[1], b[2], pieces));\n}}\n"
            );
        }
        out
    }
}

pub(super) fn lit(v: f32) -> String {
    if v.is_finite() {
        let s = format!("{v:?}");
        // Rust's shortest round-trip decimal for ±f32::MAX is ±3.4028235e38, whose exact
        // abstract-float value exceeds IEEE-754 f32::MAX and is rejected by strict WGSL
        // parsers (Chrome Tint). Emit bitcast<f32>(bits) whenever the decimal exceeds f32::MAX.
        if s.parse::<f64>().is_ok_and(|x| x.abs() > f32::MAX as f64) {
            return format!("bitcast<f32>({}u)", v.to_bits());
        }
        if s.contains('.') || s.contains('e') { s } else { format!("{s}.0") }
    } else {
        format!("bitcast<f32>({}u)", v.to_bits())
    }
}
