use super::*;
use crate::compiled::{
    Step, piece_in, piece_words,
    tests::{timed_paint, union_reading_its_chain},
};
use crate::shapes::Moving;

/// A table and the tail after it (`Moving::tail`, whose words it names) within 32-bit offsets.
#[test]
fn table_rejects_word_offset_overflow() {
    let mut m = Moving { t0: 0.0, t1: 1.0, parts: vec![], grids: Default::default(), boxed: vec![] };
    let mut notes = Vec::new();
    // (Four words, then a word of moments, the fence and the table's place: the grids' after it.)
    assert_eq!(m.tail_words(), 3);
    let at = u32::MAX - 7;
    assert_eq!(table(&m, at, &mut notes).unwrap(), [0, at + 6, 0, 0]);
    assert!(table(&m, at + 1, &mut notes).unwrap_err().contains("32-bit"));

    let formula = Changing::new(vec![Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 }]);
    m.parts.push(crate::shapes::MovingPart { body: 0, name: "body".into(), bodies: vec![0], formula, paint: None, own: vec![], first: 0 });
    let words = (table(&m, 0, &mut notes).unwrap().len() + m.tail_words()) as u32;
    let at = u32::MAX - words;
    assert!(table(&m, at, &mut notes).is_ok());
    assert!(table(&m, at + 1, &mut notes).unwrap_err().contains("32-bit"));
}

fn run(code: &[u32], prg: &[u32], p: [f32; 3], pieces: u32) -> (f32, Vec<f32>) {
    let mut r = vec![0f32; 256];
    let mut fs = vec![f32::NAN; slots(code) as usize];
    let (n, out) = (code[0] as usize, code[1]);
    let kind = out >> 8 & 255;
    r[..3].copy_from_slice(&p);
    let base = 4;
    let get = |r: &[f32], k: u32| -> f32 { r[k as usize] };
    let mut acc = if kind == 19 { f32::MAX } else { -f32::MAX };
    let mut i = 0;
    while i < n {
        let (w0, w1) = (code[base + 2 * i], code[base + 1 + 2 * i]);
        i += 1;
        let op = w0 & 31;
        if op == PIECE {
            let on = match (w0 & SWAP != 0, w0 & WORD != 0) {
                (false, _) => pieces & w1 != 0,
                (true, _) if pieces == u32::MAX => true,
                (true, true) => prg[pieces as usize + w1 as usize] != 0,
                (true, false) => piece_in(&prg[pieces as usize..], w1 as usize),
            };
            if !on {
                i += (w0 >> 8) as usize;
            }
            continue;
        }
        let a = get(&r, w0 >> 16 & 255);
        if op == JOIN {
            acc = if kind == 19 { acc.min(a) } else { acc.max(a) };
            continue;
        }
        if op == SPILL {
            fs[w1 as usize] = a;
            continue;
        }
        let b = if w0 & B_CONST != 0 {
            f32::from_bits(w1)
        } else if w0 & B_MOMENT != 0 {
            f32::from_bits(prg[w1 as usize])
        } else {
            get(&r, w0 >> 24)
        };
        let (a, b) = if w0 & SWAP != 0 && (15..=23).contains(&op) { (b, a) } else { (a, b) };
        let v = match op {
            0 => f32::from_bits(w1),
            MOMENT => f32::from_bits(prg[w1 as usize]),
            RELOAD => fs[w1 as usize],
            5..=23 => plain_op(op, a, b),
            24 => {
                if a < 0.0 {
                    get(&r, w0 >> 24)
                } else {
                    get(&r, w1 & 255)
                }
            }
            op => panic!("op {op} not in this test's interpreter"),
        };
        let o = w0 >> 8 & 255;
        if o != NO_STORE {
            r[o as usize] = v;
        }
    }
    (if kind != 0 { acc } else { get(&r, out & 255) }, r)
}

fn run_masked(f: &Changing, code: &[u32], mut prg: Vec<u32>, p: [f32; 3], mask: u32) -> f32 {
    let pieces = if f.indexed() && mask != u32::MAX {
        let at = prg.len() as u32;
        prg.extend(piece_words(f.closures().len(), |k| mask & 1 << k.min(31) != 0));
        at
    } else {
        mask
    };
    run(code, &prg, p, pieces).0
}

fn plain_op(op: u32, a: f32, b: f32) -> f32 {
    match op {
        5 => -a,
        6 => a.abs(),
        7 => a.max(0.0).sqrt(),
        8 => a * a,
        9 => a.exp(),
        10 => {
            if a > 0.0 {
                a.ln()
            } else {
                0.0
            }
        }
        11 => a.sin(),
        12 => a.cos(),
        13 => {
            if a.cos() != 0.0 {
                a.tan()
            } else {
                0.0
            }
        }
        14 => a.floor(),
        15 => a + b,
        16 => a - b,
        17 => a * b,
        18 => {
            if b != 0.0 {
                a / b
            } else {
                0.0
            }
        }
        19 => a.min(b),
        20 => a.max(b),
        21 => a.atan2(b),
        22 => {
            let v = if a > 0.0 {
                a.powf(b)
            } else if a == 0.0 {
                if b == 0.0 { 1.0 } else { 0.0 }
            } else if b.floor() == b {
                (-a).powf(b) * if (b.abs() * 0.5).fract() == 0.5 { -1.0 } else { 1.0 }
            } else {
                0.0
            };
            if v.abs() < 3.0e38 { v } else { 0.0 }
        }
        23 => {
            let m = a.max(b);
            if m > 0.0 { (a.max(0.0).powi(2) + b.max(0.0).powi(2)).sqrt() } else { m }
        }
        op => panic!("op {op}"),
    }
}

fn reference(f: &Changing, t: f64, p: [f32; 3], pieces: u32) -> f32 {
    let v = values(f, t, p);
    let (op, roots) = f.pieces();
    if op == 0 {
        return v[f.code.len() - 1];
    }
    let mut r = if op == 19 { f32::MAX } else { -f32::MAX };
    for (k, &root) in roots.iter().enumerate() {
        if pieces & 1 << k.min(31) != 0 {
            r = if op == 19 { r.min(v[root as usize]) } else { r.max(v[root as usize]) };
        }
    }
    r
}

pub(crate) fn values(f: &Changing, t: f64, p: [f32; 3]) -> Vec<f32> {
    let at: std::collections::HashMap<u32, usize> = f.frontier.iter().enumerate().map(|(k, &i)| (i, k)).collect();
    let m = f.moment(t);
    let mut v = vec![0f32; f.code.len()];
    let get = |v: &[f32], j: u32| -> f32 {
        match f.kinds[j as usize] {
            0 => plain(f.code[j as usize].v),
            1 => m[at[&j]],
            _ => v[j as usize],
        }
    };
    for (i, st) in f.code.iter().enumerate() {
        if f.kinds[i] != 2 {
            v[i] = if f.kinds[i] == 0 { plain(st.v) } else { at.get(&(i as u32)).map_or(f32::NAN, |&k| m[k]) };
            continue;
        }
        v[i] = match st.op {
            1..=3 => p[st.op as usize - 1],
            5..=14 => plain_op(st.op, get(&v, st.a), 0.0),
            15..=23 => plain_op(st.op, get(&v, st.a), get(&v, st.b)),
            24 => {
                if get(&v, st.a) < 0.0 {
                    get(&v, st.b)
                } else {
                    get(&v, st.c)
                }
            }
            op => panic!("op {op}"),
        };
    }
    v
}

fn random(seed: u64) -> Changing {
    struct Rng(u64);
    impl Rng {
        fn next(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n.max(1)
        }
        fn pick(&mut self, n: u64) -> u32 {
            if self.next(4) == 0 { self.next(n) as u32 } else { (n - 1 - self.next(n.min(6))) as u32 }
        }
    }
    let mut r = Rng(seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407));
    let mut c = vec![s(1, 0, 0, 0, 0.0), s(2, 0, 0, 0, 0.0), s(3, 0, 0, 0, 0.0), s(4, 0, 0, 0, 0.0)];
    let mut roots = Vec::new();
    let pieces = 1 + r.next(40) as usize;
    for _ in 0..pieces {
        for _ in 0..1 + r.next(30) {
            let n = c.len() as u64;
            let op = match r.next(10) {
                0 => 0,
                1 | 2 => 5 + r.next(10) as u32,
                3 => 24,
                _ => 15 + r.next(9) as u32,
            };
            let step = match op {
                0 => s(0, 0, 0, 0, (r.next(2001) as f64 - 1000.0) / 37.0),
                5..=14 => s(op, r.pick(n), 0, 0, 0.0),
                24 => s(op, r.pick(n), r.pick(n), r.pick(n), 0.0),
                _ => s(op, r.pick(n), r.pick(n), 0, 0.0),
            };
            c.push(step);
        }
        let n = c.len() as u32;
        c.push(s(15, n - 1, r.next(3) as u32, 0, 0.0));
        roots.push(c.len() as u32 - 1);
    }
    let op = if r.next(2) == 0 { 19 } else { 20 };
    let mut acc = roots[0];
    for &x in &roots[1..] {
        c.push(s(op, acc, x, 0, 0.0));
        acc = c.len() as u32 - 1;
    }
    Changing::new(c)
}

#[test]
fn a_programs_value_is_its_formulas() {
    let mut checked = [0usize; 4];
    for seed in 0..300u64 {
        let f = random(seed);
        let moment = 7;
        let words = |t: f64| -> Vec<u32> {
            let mut prg = vec![0u32; moment as usize];
            prg.extend(f.moment(t).iter().map(|v| v.to_bits()));
            prg
        };
        let pieces = f.pieces().1.len();
        let programs =
            [program_in(&f, moment, None, REGS, false), program_in(&f, moment, None, 12, false), program_in(&f, moment, None, REGS, true), program(&f, moment, None, false)];
        for (way, code) in programs.into_iter().enumerate() {
            let Ok(code) = code else { continue };
            checked[way] += 1;
            for k in 0..6u64 {
                let t = k as f64 * 0.37;
                let p = [(seed % 7) as f32 - 3.1 + k as f32, 1.7 - k as f32 * 0.9, (seed % 5) as f32 * 0.8 - 1.5];
                let ask =
                    if way == 2 { u32::MAX } else { [u32::MAX, 1, 0b101, 0x8000_0001, (seed as u32).wrapping_mul(2654435761), 1 << (k as usize % pieces).min(31)][k as usize] };
                let (want, got) = (reference(&f, t, p, ask), run_masked(&f, &code, words(t), p, ask));
                assert!(
                    want.to_bits() == got.to_bits() || (want.is_nan() && got.is_nan()),
                    "seed {seed}, way {way}, pieces {ask:#x}, t {t}, p {p:?}: the formula {want}, its program {got}"
                );
            }
        }
    }
    assert!(checked[0] > 250 && checked[1] > 30 && checked[2] > 250 && checked[3] == 300, "{checked:?}");
}

fn s(op: u32, a: u32, b: u32, c: u32, v: f64) -> Step {
    Step { op, a, b, c, v }
}

#[test]
fn a_short_shared_expression_runs_once_when_it_fits() {
    let f = Changing::new(vec![s(1, 0, 0, 0, 0.0), s(0, 0, 0, 0, 2.0), s(16, 0, 1, 0, 0.0), s(11, 2, 0, 0, 0.0), s(12, 2, 0, 0, 0.0), s(15, 3, 4, 0, 0.0)]);
    let code = program(&f, 0, None, true).unwrap();
    let repeated = program_in(&f, 0, None, REGS, true).unwrap();
    assert_eq!((code[0], repeated[0]), (4, 5));
    assert!(!wide(&code));
    let p = [3.25, 0.0, 0.0];
    assert_eq!(run(&code, &[], p, u32::MAX).0, run(&repeated, &[], p, u32::MAX).0);
}

#[test]
fn a_union_runs_the_pieces_asked_for() {
    let f = Changing::new(vec![
        s(1, 0, 0, 0, 0.0),    // 0 x
        s(2, 0, 0, 0, 0.0),    // 1 y
        s(3, 0, 0, 0, 0.0),    // 2 z
        s(8, 0, 0, 0, 0.0),    // 3 x²
        s(8, 1, 0, 0, 0.0),    // 4 y²
        s(8, 2, 0, 0, 0.0),    // 5 z²
        s(15, 4, 5, 0, 0.0),   // 6 y² + z² (both pieces)
        s(15, 3, 6, 0, 0.0),   // 7
        s(7, 7, 0, 0, 0.0),    // 8 |p|
        s(0, 0, 0, 0, 1.0),    // 9
        s(16, 8, 9, 0, 0.0),   // 10 ball one
        s(0, 0, 0, 0, 5.0),    // 11
        s(16, 0, 11, 0, 0.0),  // 12 x - 5
        s(8, 12, 0, 0, 0.0),   // 13
        s(15, 13, 6, 0, 0.0),  // 14
        s(7, 14, 0, 0, 0.0),   // 15
        s(4, 0, 0, 0, 0.0),    // 16 t
        s(0, 0, 0, 0, 2.0),    // 17
        s(15, 16, 17, 0, 0.0), // 18 t + 2: a moment's number
        s(16, 15, 18, 0, 0.0), // 19 ball two
        s(19, 10, 19, 0, 0.0), // 20 the union
    ]);
    assert_eq!(f.pieces(), (19, vec![10, 19]));
    let moment = 100;
    let code = program(&f, moment, None, false).unwrap();
    let mut prg = vec![0u32; 101];
    prg[100] = f.moment(0.5)[f.frontier.iter().position(|&i| i == 18).unwrap()].to_bits();
    for p in [[0.3f32, 0.2, -0.1], [4.0, 1.0, 0.5], [2.5, -1.0, 2.0]] {
        let pd = p.map(|v| v as f64);
        let (one, two) = (f.values(0.5, pd)[10] as f32, f.values(0.5, pd)[19] as f32);
        assert!((run(&code, &prg, p, 1).0 - one).abs() < 1e-5);
        assert!((run(&code, &prg, p, 2).0 - two).abs() < 1e-5);
        assert!((run(&code, &prg, p, 3).0 - one.min(two)).abs() < 1e-5);
        assert!((run(&code, &prg, p, 3).0 - f.at(0.5, pd) as f32).abs() < 1e-5);
        assert_eq!(run(&code, &prg, p, 0).0, f32::MAX);
    }
}

#[test]
fn timed_pieces_and_the_union_chain_can_each_be_read() {
    for extra in [0, 31] {
        let f = union_reading_its_chain(extra);
        let code = program(&f, 0, None, false).unwrap();
        let p = [10.0, 0.0, 0.0];
        for t in [0.5, 2.0] {
            let moment: Vec<_> = f.moment(t).into_iter().map(f32::to_bits).collect();
            let timed = (t + 1.0) as f32;
            for (k, expected) in [(extra + 1, timed), (extra + 2, 2.0), (extra + 3, timed.min(2.0) + 1.0)] {
                let mut prg = moment.clone();
                let pieces = if f.indexed() {
                    let at = prg.len() as u32;
                    prg.extend(piece_words(extra + 4, |j| j == k));
                    at
                } else {
                    1 << k
                };
                assert_eq!(run(&code, &prg, p, pieces).0, expected, "piece {k} of {}, t = {t}", extra + 4);
            }
            assert_eq!(run(&code, &moment, p, u32::MAX).0, timed.min(2.0));
        }
    }
}

#[test]
fn registers_are_given_back_and_counted() {
    let held = |n: usize| {
        let mut c = vec![s(1, 0, 0, 0, 0.0)];
        let mut v = Vec::new();
        for k in 0..n {
            c.push(s(0, 0, 0, 0, k as f64));
            let at = c.len() as u32;
            c.push(s(15, 0, at - 1, 0, 0.0));
            c.push(s(11, at, 0, 0, 0.0));
            v.push(at + 1);
        }
        let sum = |c: &mut Vec<Step>, order: &mut dyn Iterator<Item = u32>| {
            let mut acc = order.next().unwrap();
            for j in order {
                c.push(s(15, acc, j, 0, 0.0));
                acc = c.len() as u32 - 1;
            }
            acc
        };
        let a = sum(&mut c, &mut v.clone().into_iter());
        let b = sum(&mut c, &mut v.clone().into_iter().rev());
        c.push(s(16, a, b, 0, 0.0));
        Changing::new(c)
    };
    let f = held(40);
    let code = program(&f, 0, None, false).unwrap();
    assert!(registers(&code) >= 40, "{}", registers(&code));
    let x = 1.5f32;
    assert!((run(&code, &[], [x, 0.0, 0.0], u32::MAX).0 - f.at(0.0, [x as f64, 0.0, 0.0]) as f32).abs() < 1e-3);
    assert!(!wide(&code));
    // (A formula past the group's registers spills, in its group's file.)
    let f = held(REGS + 2);
    let code = program(&f, 0, None, false).unwrap();
    assert!(!wide(&code) && slots(&code) >= 2 && registers(&code) as usize <= REGS, "{} slots, {} registers", slots(&code), registers(&code));
    assert!((run(&code, &[], [x, 0.0, 0.0], u32::MAX).0 - f.at(0.0, [x as f64, 0.0, 0.0]) as f32).abs() < 1e-3);
    let f = held(WIDE + 60);
    let code = program(&f, 0, None, false).unwrap();
    assert!(!wide(&code) && slots(&code) as usize >= WIDE + 60 - REGS && registers(&code) as usize <= REGS, "{} slots, {} registers", slots(&code), registers(&code));
    let (want, got) = (reference(&f, 0.0, [x, 0.0, 0.0], u32::MAX), run(&code, &[], [x, 0.0, 0.0], u32::MAX).0);
    assert_eq!(want.to_bits(), got.to_bits());
}

#[test]
fn a_spilled_programs_value_is_its_formulas() {
    let mut spilled = 0;
    for seed in 0..300u64 {
        let f = random(seed);
        let moment = 7;
        let words = |t: f64| -> Vec<u32> {
            let mut prg = vec![0u32; moment as usize];
            prg.extend(f.moment(t).iter().map(|v| v.to_bits()));
            prg
        };
        let pieces = f.pieces().1.len();
        let regs = [7, 9, 12][seed as usize % 3];
        for (all, code) in [(false, program_spilled(&f, moment, None, regs, false).unwrap()), (true, program_spilled(&f, moment, None, regs, true).unwrap())] {
            assert!(registers(&code) as usize <= regs, "seed {seed}: {} registers of {regs}", registers(&code));
            spilled += (slots(&code) > 0) as usize;
            for k in 0..6u64 {
                let t = k as f64 * 0.37;
                let p = [(seed % 7) as f32 - 3.1 + k as f32, 1.7 - k as f32 * 0.9, (seed % 5) as f32 * 0.8 - 1.5];
                let ask = if all { u32::MAX } else { [u32::MAX, 1, 0b101, 0x8000_0001, (seed as u32).wrapping_mul(2654435761), 1 << (k as usize % pieces).min(31)][k as usize] };
                let (want, got) = (reference(&f, t, p, ask), run_masked(&f, &code, words(t), p, ask));
                assert!(
                    want.to_bits() == got.to_bits() || (want.is_nan() && got.is_nan()),
                    "seed {seed}, all {all}, pieces {ask:#x}, t {t}, p {p:?}: the formula {want}, its program {got}"
                );
            }
        }
        let space: Vec<i32> = (0..f.code.len()).filter(|&i| f.kinds[i] == 2).map(|i| i as i32).collect();
        let at = |q: usize| space[q * (space.len() - 1) / 6];
        let roots = [at(6), at(3), -1, at(2), at(4), at(5)];
        let code = program_spilled(&f, moment, Some(&roots), regs.max(9), false).unwrap();
        let p = [0.7f32, -1.3, 2.1];
        let (_, r) = run(&code, &words(0.4), p, u32::MAX);
        let want = values(&f, 0.4, p);
        let ch = |c: usize| if c < 4 { code[2] >> (8 * c) & 255 } else { code[3] >> (8 * (c - 4)) & 255 };
        for (c, &root) in roots.iter().enumerate() {
            if root >= 0 {
                let (w, g) = (want[root as usize], r[ch(c) as usize]);
                assert!(w.to_bits() == g.to_bits() || (w.is_nan() && g.is_nan()), "seed {seed}: channel {c}, the step {w}, its program {g}");
            }
        }
    }
    assert!(spilled > 300, "{spilled} programs spilled");
}

#[test]
fn a_formula_of_more_moments_than_registers_runs() {
    let n = 2 * REGS;
    let mut c = vec![s(1, 0, 0, 0, 0.0), s(2, 0, 0, 0, 0.0), s(4, 0, 0, 0, 0.0)];
    let mut acc = None;
    for k in 0..n {
        c.push(s(0, 0, 0, 0, 0.5 + k as f64));
        let m = c.len() as u32;
        c.push(s(17, 2, m - 1, 0, 0.0));
        let v = match k % 3 {
            0 => s(16, 0, m, 0, 0.0),
            1 => s(16, m, 1, 0, 0.0),
            _ => s(11, m, 0, 0, 0.0),
        };
        c.push(v);
        let mut v = c.len() as u32 - 1;
        if k % 3 == 2 {
            c.push(s(15, v, 0, 0, 0.0));
            v += 1;
        }
        acc = Some(match acc {
            None => v,
            Some(a) => {
                c.push(s(15, a, v, 0, 0.0));
                c.len() as u32 - 1
            }
        });
    }
    let f = Changing::new(c);
    assert!(f.frontier.len() >= n, "{} moment's numbers", f.frontier.len());
    let moment = 3;
    let code = program(&f, moment, None, false).unwrap();
    assert!(registers(&code) < 8, "{} registers", registers(&code));
    for t in [0.0, 0.3, 1.7] {
        let mut prg = vec![0u32; moment as usize];
        prg.extend(f.moment(t).iter().map(|v| v.to_bits()));
        let p = [1.25f32, -0.5, 2.0];
        let (want, got) = (reference(&f, t, p, u32::MAX), run(&code, &prg, p, u32::MAX).0);
        assert_eq!(want.to_bits(), got.to_bits(), "t {t}: the formula {want}, its program {got}");
    }
}

#[test]
fn a_paints_channels_are_its_steps() {
    let f = Changing::new(vec![s(1, 0, 0, 0, 0.0), s(0, 0, 0, 0, 0.25), s(17, 0, 1, 0, 0.0), s(2, 0, 0, 0, 0.0), s(15, 3, 2, 0, 0.0)]);
    let code = program(&f, 0, Some(&[2, 4, 1, -1, -1, 2]), false).unwrap();
    let (_, r) = run(&code, &[], [2.0, 3.0, 0.0], u32::MAX);
    let ch = |c: usize| if c < 4 { code[2] >> (8 * c) & 255 } else { code[3] >> (8 * (c - 4)) & 255 };
    assert_eq!(r[ch(0) as usize], 0.5);
    assert_eq!(r[ch(1) as usize], 3.5);
    assert_eq!(r[ch(2) as usize], 0.25);
    assert_eq!((ch(3), ch(4)), (NONE, NONE));
    assert_eq!(r[ch(5) as usize], 0.5);
}

#[test]
fn a_paint_of_constants_is_its_values() {
    // (0.25 and -3.5; x; a moment; 0.25 + x.)
    let f = Changing::new(vec![s(0, 0, 0, 0, 0.25), s(0, 0, 0, 0, -3.5), s(1, 0, 0, 0, 0.0), s(4, 0, 0, 0, 0.0), s(15, 0, 2, 0, 0.0)]);
    for roots in [[0, 1, -1, 0, -1, -1], [-1; 6], [1, 1, 1, 1, 1, 1]] {
        let code = program(&f, 0, Some(&roots), false).unwrap();
        assert!(is_constant(&code) && code.len() == 8 && !wide(&code) && slots(&code) == 0 && runs(&code, u32::MAX) == 0, "{roots:?}: {code:?}");
        // Each channel's bits those the program of instructions leaves in its register.
        let made = allot(make(&f, 0, Some(&roots), false, false, 0), REGS, Some(&roots), false).unwrap();
        let (_, r) = run(&made, &[], [2.0, 3.0, 0.0], u32::MAX);
        for (c, &root) in roots.iter().enumerate() {
            let reg = made[2 + c / 4] >> (8 * (c % 4)) & 255;
            assert_eq!(code[1] >> c & 1 != 0, root >= 0, "{roots:?}: channel {c}");
            assert_eq!(code[2 + c], if root >= 0 { r[reg as usize].to_bits() } else { 0 }, "{roots:?}: channel {c}");
        }
    }
    // A channel a point or a moment gives is run.
    for roots in [[0, 2, -1, -1, -1, -1], [0, 4, -1, -1, -1, -1], [0, 3, -1, -1, -1, -1]] {
        assert!(!is_constant(&program(&f, 0, Some(&roots), false).unwrap()), "{roots:?}");
    }
    let (f, roots) = timed_paint();
    assert!(!is_constant(&program(&f, 1, Some(&roots), false).unwrap()));
}

#[test]
fn a_paint_texts_registers_slots_and_grids_are_its_paints() {
    // One part's paint of four leaves (a tree of three splits): constants, an instruction
    // into register 17, a grid's read into register 3, and a wide program of 201
    // registers and five spill slots.
    let nop = [NOP, 0].repeat(8);
    let constant = program(&Changing::new(vec![s(0, 0, 0, 0, 0.5)]), 0, Some(&[0, 0, 0, -1, -1, -1]), false).unwrap();
    let narrow = [&[1, NONE, NONE | 17 << 8, u32::MAX, 17 << OUT, 0][..], &nop].concat();
    let grid = [&[1, NONE, NONE | 3 << 8, u32::MAX, 25 | 3 << OUT | 1 << B, 2 << 8][..], &nop].concat();
    let wide = [&[1, NONE | WIDE_BIT | 5 << SLOTS, NONE | 200 << 8, u32::MAX, 200 << OUT, 0][..], &nop].concat();
    let mut t = vec![0, 0, 0, 1, 6, 1, 1 << 2, 0, 3 << 2, 0, 5 << 2, 0];
    t.extend([3, 0].repeat(4));
    for (k, code) in [&constant, &narrow, &grid, &wide].into_iter().enumerate() {
        t[13 + 2 * k] = t.len() as u32;
        t.extend(code);
    }
    assert_eq!(paint_programs(&t, 0, 0).len(), 4);
    let reads = "fn fp_grid(id: u32, m: u32, q: vec3f) -> f32 {\n  return grid_value(";
    let text = Text::of(&t, 0, None);
    assert_eq!((text.paint_regs, text.paint_slots, text.paint_grids, text.paint_wide), (24, 8, true, true), "{text:?}");
    let paint = text.paint();
    assert!(paint.wide && paint.slots == 8 && paint.slope_slots == 0, "{paint:?}");
    assert!(wgsl(paint).starts_with("const F_REGS: u32 = 63u;\nconst F_LANES: u32 = 64u;\n") && wgsl(paint).contains(reads));
    let browser = text.shade_paint();
    assert!(wgsl(browser).starts_with("const F_REGS: u32 = 24u;\nconst F_LANES: u32 = 32u;\n") && wgsl(browser).contains(reads));
    // Without the grid's and the wide one's leaves; then without the narrow one's.
    (t[17], t[19]) = (t[13], t[13]);
    let text = Text::of(&t, 0, None);
    assert_eq!((text.paint_regs, text.paint_slots, text.paint_grids, text.paint_wide), (24, 0, false, false), "{text:?}");
    assert!(!wgsl(text.shade_paint()).contains(reads) && wgsl(text.paint()).contains(reads));
    t[15] = t[13];
    assert_eq!(Text::of(&t, 0, None).paint_regs, 8);
}

#[test]
fn timed_paint_bytecode_reads_each_channels_moment() {
    let (f, roots) = timed_paint();
    let code = program(&f, 1, Some(&roots), false).unwrap();
    for (t, expected) in [(0.25, 0.5), (1.0, 1.0)] {
        let mut prg = vec![0];
        prg.extend(f.moment_paint(t, &roots).into_iter().map(f32::to_bits));
        let (_, r) = run(&code, &prg, [0.0; 3], u32::MAX);
        let ch = |c: usize| code[2 + c / 4] >> (8 * (c % 4)) & 255;
        assert_eq!([r[ch(0) as usize], r[ch(1) as usize], r[ch(2) as usize], r[ch(4) as usize]], [expected, expected * 0.5, 0.0, expected]);
        assert_eq!((ch(3), ch(5)), (NONE, NONE));
    }
}
