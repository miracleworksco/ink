//! Viewport-vs-kernel semantics parity:
//! - `the_viewers_values_are_the_kernels` (CPU): `Changing::at`, folded constants,
//!   and `Changing::moment` match `ink-core` bit for bit across special values and grids,
//!   and `support::kernel` matches `ink-core`'s `Graph`/`Tape`/`eval_point`.
//! - `the_kernel_makes_no_nan_but_from_nan` (CPU): non-NaN leaves never yield NaN.
//! - `a_finite_formula_always_makes_a_shader` (CPU): constants across f64's range compile
//!   and validate through naga.
//! - `special_points_are_the_kernels` (GPU): every operator's special points are enclosed
//!   by the compiled shader's interval bounds both as moments and as constants.
use super::{harness, kernel};

use harness::*;
use ink_viewport::compiled::{Changing, PRELUDE, Step, arity, moment_word};
use ink_viewport::grids::Grid;

fn specials() -> Vec<f64> {
    vec![
        0.0,
        -0.0,
        1.0,
        -1.0,
        0.5,
        -0.5,
        2.0,
        3.0,
        -2.0,
        std::f64::consts::PI,
        -std::f64::consts::PI,
        std::f64::consts::FRAC_PI_2,
        1e-300,
        -1e-300,
        5e-324,
        f64::MIN_POSITIVE,
        1e-40,
        f32::MIN_POSITIVE as f64,
        7.888609e-31,
        1e-36,
        1e18,
        -1e18,
        1e19,
        f32::MAX as f64,
        -(f32::MAX as f64),
        1e300,
        f64::MAX,
        -f64::MAX,
        709.8,
        710.0,
        -746.0,
        1024.0,
        1e5,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
    ]
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 11
    }
    fn pick(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn tape(r: &mut Rng, leaves: &[f64], grids: bool) -> Vec<Step> {
    let mut code = vec![
        Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 },
        Step { op: 2, a: 0, b: 0, c: 0, v: 0.0 },
        Step { op: 3, a: 0, b: 0, c: 0, v: 0.0 },
        Step { op: 4, a: 0, b: 0, c: 0, v: 0.0 },
    ];
    let n = 6 + r.pick(14);
    for _ in 0..n {
        if r.pick(4) == 0 {
            code.push(Step { op: 0, a: 0, b: 0, c: 0, v: leaves[r.pick(leaves.len())] });
            continue;
        }
        let op = 5 + r.pick(if grids { 21 } else { 20 }) as u32;
        let len = code.len() as u32;
        let mut o = || r.pick(len as usize) as u32;
        let (a, b, c) = (o(), o(), o());
        let k = arity(op);
        let v = if op == 25 { r.pick(8) as f64 } else { 0.0 };
        code.push(Step { op, a, b: if k > 1 { b } else { 0 }, c: if k > 2 { c } else { 0 }, v });
    }
    code
}

fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

#[test]
fn the_viewers_values_are_the_kernels() {
    let s = specials();
    let mut r = Rng(0x5eed_0008);
    let pool = std::sync::Arc::new(vec![Grid::new([-1.0, 0.0, 0.5], 0.75, [3, 2, 4], (0..24).map(|i| [0.0, -0.0, 1.5, -2.0, 1e-40, 3e38, -7.0][i % 7] as f32).collect())]);
    let (mut values, mut moments, mut folds, mut graphs, mut faults) = (0, 0, 0, 0, Vec::new());
    for case in 0..3000 {
        let code = tape(&mut r, &s, case % 3 == 0);
        let f = Changing::with_grids(code.clone(), pool.clone());
        let given = f.given();
        if given.len() != code.len() || given.iter().zip(&code).any(|(a, b)| a.op != b.op || a.a != b.a || a.b != b.b || a.c != b.c || !same(a.v, b.v)) {
            faults.push(format!("case {case}: Changing::given() differed from original tape"));
        }
        let t = s[r.pick(s.len())];
        let k0 = kernel::steps(&code, &pool, 0.0, [0.0; 3]);
        for (i, st) in f.code.iter().enumerate() {
            if f.kinds[i] == 0 && code[i].op != 0 {
                folds += 1;
                if !same(st.v, k0[i]) {
                    faults.push(format!("case {case}: folded step {i} {} for the kernel's {}: {code:?}", st.v, k0[i]));
                }
            }
        }
        let kt = kernel::steps(&code, &pool, t, [0.0; 3]);
        let want: Vec<u32> = f.frontier.iter().map(|&i| moment_word(kt[i as usize]).to_bits()).collect();
        let got: Vec<u32> = f.moment(t).iter().map(|v| v.to_bits()).collect();
        moments += got.len();
        if got != want {
            faults.push(format!("case {case}: moment at t = {t}: {got:x?} for the kernel's {want:x?}: {code:?}"));
        }
        for _ in 0..8 {
            let p = [s[r.pick(s.len())], s[r.pick(s.len())], s[r.pick(s.len())]];
            values += 1;
            let v = f.at(t, p);
            let k = *kernel::steps(&code, &pool, t, p).last().unwrap();
            if !same(v, k) {
                faults.push(format!("case {case}: at t = {t}, p = {p:?}: viewer {v} for the kernel's {k}: {code:?}"));
            }
            if !code.iter().any(|st| st.op == 25 || (st.op == 0 && st.v.is_nan())) && !p.iter().any(|x| x.is_nan()) && !t.is_nan() {
                graphs += 1;
                let e = kernel::eval_point(&code, t, p);
                if !(k == e || (k.is_nan() && e.is_nan())) {
                    faults.push(format!("case {case}: at t = {t}, p = {p:?}: the judge {k}, the kernel's evaluator {e}: {code:?}"));
                }
            }
        }
    }
    eprintln!("{values} values, {moments} moments' numbers, {folds} folded constants, {graphs} against eval_point; {} faults", faults.len());
    for x in faults.iter().take(10) {
        eprintln!("FAULT {x}");
    }
    assert!(faults.is_empty(), "{}", faults[0]);
}

#[test]
fn kernel_oracle_evaluates_unfolded_tape_even_if_folded_code_is_corrupted() {
    let s = |op, a, b, c, v| Step { op, a, b, c, v };
    let code = vec![s(1, 0, 0, 0, 0.0), s(0, 0, 0, 0, 2.0), s(0, 0, 0, 0, 3.0), s(17, 1, 2, 0, 0.0), s(15, 0, 3, 0, 0.0)];
    let mut f = Changing::new(code);
    assert_eq!(f.code[3], s(0, 0, 0, 0, 6.0));
    f.code[3].v = 999.0;
    assert_eq!(f.at(0.0, [1.0, 0.0, 0.0]), 1000.0);
    assert_eq!(kernel::at(&f, 0.0, [1.0, 0.0, 0.0]), 7.0);
    assert_eq!(kernel::values(&f, 0.0, [1.0, 0.0, 0.0])[3], 6.0);
}

#[test]
fn the_kernel_makes_no_nan_but_from_nan() {
    let s: Vec<f64> = specials().into_iter().filter(|v| !v.is_nan()).collect();
    let mut r = Rng(0x0000_4a4e);
    let pool = vec![Grid::new([0.0; 3], 0.5, [2, 3, 2], (0..12).map(|i| [0.0, -1.5, 1e-40, 3e38, -3e38, 2.0][i % 6] as f32).collect())];
    let mut n = 0;
    for case in 0..5000 {
        let code = tape(&mut r, &s, case % 2 == 0);
        for _ in 0..8 {
            let p = [s[r.pick(s.len())], s[r.pick(s.len())], s[r.pick(s.len())]];
            let t = s[r.pick(s.len())];
            let v = kernel::steps(&code, &pool, t, p);
            n += v.len();
            if let Some(i) = v.iter().position(|x| x.is_nan()) {
                panic!("case {case}: step {i} NaN at t = {t}, p = {p:?}: {code:?}");
            }
        }
    }
    eprintln!("{n} kernel values from no NaN leaf: none NaN");
}

fn made(fs: &[Changing], grids: &std::sync::Arc<Vec<Grid>>) -> Result<(), String> {
    use ink_viewport::shapes::{Group, Moving, MovingPart};
    let parts: Vec<MovingPart> = fs
        .iter()
        .enumerate()
        .map(|(k, f)| MovingPart { body: k as u32, bodies: vec![k as u32], formula: f.clone(), name: format!("p{k}"), paint: None, own: vec![], first: k as u32 })
        .collect();
    let n = parts.len();
    let moving = Moving { t0: 0.0, t1: 1.0, parts, grids: grids.clone(), boxed: vec![] };
    let all: Vec<u32> = (0..n as u32).collect();
    for march in [ink_viewport::shapes::Cross::Proof, ink_viewport::shapes::Cross::Sampling] {
        let text = ink_viewport::frame::lit_formula_march(false, &moving.wgsl_group(1000, 100_000, 99_999, &Group { code: all.clone(), mine: all.clone() }), march, 1);
        let module = naga::front::wgsl::parse_str(&text).map_err(|e| e.emit_to_string(&text))?;
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).map_err(|e| format!("{e:?}"))?;
    }
    Ok(())
}

#[test]
fn a_finite_formula_always_makes_a_shader() {
    let st = |op, a, b, v| Step { op, a, b, c: 0, v };
    let reduced = Changing::new(vec![st(2, 0, 0, 0.0), st(0, 0, 0, -1.8258329e26), st(21, 0, 1, 0.0), st(3, 0, 0, 0.0), st(16, 3, 2, 0.0)]);
    made(&[reduced], &Default::default()).unwrap_or_else(|e| panic!("z - atan2(y, -1.8258329e26): {e}"));
    let s = specials();
    let mut r = Rng(0xd0d0);
    let grids = std::sync::Arc::new(vec![Grid::new([0.0; 3], 0.5, [2, 2, 2], vec![1.0; 8])]);
    let mut made_n = 0;
    for batch in 0..12 {
        let mut fs = Vec::new();
        for _ in 0..40 {
            let mut code = tape(&mut r, &s, true);
            let last = code.len() as u32 - 1;
            code.push(Step { op: 16, a: 2, b: last, c: 0, v: 0.0 });
            for op in 15..=23 {
                let k = code.len() as u32;
                code.push(Step { op: 0, a: 0, b: 0, c: 0, v: s[r.pick(s.len())] });
                code.push(Step { op, a: if op % 2 == 0 { 0 } else { k }, b: if op % 2 == 0 { k } else { 1 }, c: 0, v: 0.0 });
            }
            fs.push(Changing::with_grids(code, grids.clone()));
        }
        made(&fs, &grids).unwrap_or_else(|e| panic!("batch {batch}: {e}"));
        made_n += fs.len();
    }
    eprintln!("reduced case and {made_n} formulas with constants across a double's range: every shader made");
}

fn show(v: f64) -> String {
    if v == 0.0 && v.is_sign_negative() {
        "-0".into()
    } else if v.is_infinite() {
        if v > 0.0 { "+inf".into() } else { "-inf".into() }
    } else if v.abs() >= 1e5 || (v != 0.0 && v.abs() < 1e-3) {
        format!("{v:e}")
    } else {
        format!("{v}")
    }
}

#[test]
fn special_points_are_the_kernels() {
    use ink_core::graph::{BinOp as B, UnOp as U};
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let inf = f64::INFINITY;
    let un = |o: U| 5 + kernel::UN.iter().position(|&x| x == o).unwrap() as u32;
    let bin = |o: B| 15 + kernel::BIN.iter().position(|&x| x == o).unwrap() as u32;
    let rows: Vec<(u32, Vec<f64>)> = vec![
        (un(U::Neg), vec![0.0]),
        (un(U::Neg), vec![-inf]),
        (un(U::Abs), vec![-0.0]),
        (un(U::Abs), vec![-inf]),
        (un(U::Sqrt), vec![-1.0]),
        (un(U::Sqrt), vec![-0.0]),
        (un(U::Sqrt), vec![inf]),
        (un(U::Sqrt), vec![-inf]),
        (un(U::Square), vec![1e200]),
        (un(U::Square), vec![-inf]),
        (un(U::Exp), vec![-inf]),
        (un(U::Exp), vec![710.0]),
        (un(U::Exp), vec![-746.0]),
        (un(U::Exp), vec![inf]),
        (un(U::Ln), vec![0.0]),
        (un(U::Ln), vec![-0.0]),
        (un(U::Ln), vec![-1.0]),
        (un(U::Ln), vec![inf]),
        (un(U::Ln), vec![-inf]),
        (un(U::Ln), vec![1e-300]),
        (un(U::Sin), vec![inf]),
        (un(U::Sin), vec![-0.0]),
        (un(U::Cos), vec![-inf]),
        (un(U::Cos), vec![1e300]),
        (un(U::Tan), vec![std::f64::consts::FRAC_PI_2]),
        (un(U::Tan), vec![inf]),
        (un(U::Floor), vec![-0.5]),
        (un(U::Floor), vec![-inf]),
        (bin(B::Add), vec![inf, -inf]),
        (bin(B::Add), vec![1e308, 1e308]),
        (bin(B::Add), vec![-0.0, 0.0]),
        (bin(B::Sub), vec![inf, inf]),
        (bin(B::Mul), vec![0.0, inf]),
        (bin(B::Mul), vec![1e200, -1e200]),
        (bin(B::Div), vec![1.0, 0.0]),
        (bin(B::Div), vec![1.0, -0.0]),
        (bin(B::Div), vec![0.0, 0.0]),
        (bin(B::Div), vec![inf, inf]),
        (bin(B::Div), vec![1.0, 1e-310]),
        (bin(B::Div), vec![-1.0, inf]),
        (bin(B::Min), vec![-0.0, 0.0]),
        (bin(B::Min), vec![-inf, 3.0]),
        (bin(B::Max), vec![inf, -inf]),
        (bin(B::Atan2), vec![0.0, -1.0]),
        (bin(B::Atan2), vec![-0.0, -1.0]),
        (bin(B::Atan2), vec![0.0, 0.0]),
        (bin(B::Atan2), vec![-0.0, -0.0]),
        (bin(B::Atan2), vec![-1e-300, -1.0]),
        (bin(B::Atan2), vec![inf, 1.0]),
        (bin(B::Atan2), vec![inf, inf]),
        (bin(B::Atan2), vec![1.0, -inf]),
        (bin(B::Atan2), vec![-1.0, -inf]),
        (bin(B::Pow), vec![0.0, -1.0]),
        (bin(B::Pow), vec![-0.0, -1.0]),
        (bin(B::Pow), vec![0.0, 0.0]),
        (bin(B::Pow), vec![-2.0, 0.5]),
        (bin(B::Pow), vec![-2.0, 3.0]),
        (bin(B::Pow), vec![2.0, 1024.0]),
        (bin(B::Pow), vec![inf, -1.0]),
        (bin(B::Pow), vec![-8.0, inf]),
        (bin(B::Pow), vec![0.5, inf]),
        (bin(B::Pow), vec![1.0, -inf]),
        (bin(B::Pow), vec![1e-300, -2.0]),
        (bin(B::Emax), vec![3.0, 4.0]),
        (bin(B::Emax), vec![3.0, -4.0]),
        (bin(B::Emax), vec![-1.0, -2.0]),
        (bin(B::Emax), vec![inf, 1.0]),
        (bin(B::Emax), vec![1e200, 1e200]),
        (24, vec![-0.0, 1.0, 2.0]),
        (24, vec![-inf, 1.0, 2.0]),
        (24, vec![inf, 1.0, 2.0]),
    ];
    let op_name = |op: u32| -> String {
        match op {
            5..=14 => format!("{:?}", kernel::UN[op as usize - 5]).to_lowercase(),
            15..=23 => format!("{:?}", kernel::BIN[op as usize - 15]).to_lowercase(),
            _ => "select".into(),
        }
    };
    let mut faults = Vec::new();
    for (op, args) in &rows {
        let k = match *op {
            5..=14 => ink_core::graph::un_f64(kernel::UN[*op as usize - 5], args[0]),
            15..=23 => ink_core::graph::bin_f64(kernel::BIN[*op as usize - 15], args[0], args[1]),
            _ => {
                if args[0] < 0.0 {
                    args[1]
                } else {
                    args[2]
                }
            }
        };
        let st = |op, a, b, c, v| Step { op, a, b, c, v };
        for constants in [false, true] {
            let mut code = vec![st(1, 0, 0, 0, 0.0), st(4, 0, 0, 0, 0.0), st(5, 1, 0, 0, 0.0), st(6, 1, 0, 0, 0.0), st(0, 0, 0, 0, 0.0), st(17, 0, 4, 0, 0.0)];
            let mut ops = Vec::new();
            for (j, &a) in args.iter().enumerate() {
                let src = if constants {
                    code.push(st(0, 0, 0, 0, a));
                    code.len() as u32 - 1
                } else {
                    [1, 2, 3][j]
                };
                if *op == 22 && j == 1 && a == a.floor() && a.abs() < 64.0 {
                    code.push(st(0, 0, 0, 0, a));
                    ops.push(code.len() as u32 - 1);
                    continue;
                }
                code.push(st(15, src, 5, 0, 0.0));
                ops.push(code.len() as u32 - 1);
            }
            code.push(st(*op, ops[0], *ops.get(1).unwrap_or(&0), *ops.get(2).unwrap_or(&0), 0.0));
            let f = Changing::new(code);
            let words: Vec<f32> = args.iter().map(|&a| moment_word(a)).collect();
            let word_of = |k: usize| -> String {
                let step = f.frontier[k];
                let w = match step {
                    1 => words[0],
                    2 => words.get(1).copied().unwrap_or(0.0),
                    3 => words.get(2).copied().unwrap_or(0.0),
                    _ => 0.0,
                };
                format!("bitcast<f32>({}u)", w.to_bits())
            };
            let head = format!("{PRELUDE}{}", f.wgsl("part", &word_of));
            let o =
                run_with(&device, &queue, &head, "out[i] = vec4f(part_range(iv_exact(q.x), iv_exact(q.y), iv_exact(q.z), 0xffffffffu), 0.0, 0.0);", &[[1.0, 0.0, 0.0, 0.0]], &[0]);
            let (lo, hi) = (o[0][0] as f64, o[0][1] as f64);
            let holds = if k.is_nan() {
                lo <= -BIG && hi >= BIG
            } else if k == inf {
                hi >= BIG
            } else if k == -inf {
                lo <= -BIG
            } else {
                (lo <= -BIG || lo <= k) && (hi >= BIG || k <= hi)
            };
            if !holds {
                faults.push(format!(
                    "{}({}) = {}: [{lo:e}, {hi:e}] {}",
                    op_name(*op),
                    args.iter().map(|&a| show(a)).collect::<Vec<_>>().join(", "),
                    show(k),
                    if constants { "as constants" } else { "as moments" }
                ));
            }
        }
    }
    eprintln!("{name}: {} special points checked (moments + constants), {} faults", rows.len(), faults.len());
    for x in &faults {
        eprintln!("FAULT {x}");
    }
    assert!(faults.is_empty(), "{} special points the interval leaves out: {}", faults.len(), faults[0]);
}
