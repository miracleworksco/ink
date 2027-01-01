//! What a motion's run holds stays bounded: a moment's mass moves grow with the measures, not with the
//! measures times the reactions they reach, and the moments kept after a step choice are those its steps
//! are read at.

use super::V3;
use super::moves::{MassMoves, Push, Writing};
use super::sampling::{PEAK_MOMENTS, PRUNE_DURING_CHOOSE};

fn bits(w: &(V3, V3)) -> Vec<u64> {
    w.0.iter().chain(&w.1).map(|x| x.to_bits()).collect()
}

fn lists(m: &MassMoves, reactions: usize) -> Vec<Vec<Vec<u64>>> {
    (0..reactions).map(|r| m.of(r).map(|w| bits(&w)).collect()).collect()
}

fn plain_pushes(ch: &[(usize, V3, V3)]) -> Vec<Push> {
    ch.iter().map(|&(r, df, dm)| (r, df, dm, None)).collect()
}

/// What a change's pushes sum to for each reaction, summed as written, in the order each is first reached.
fn summed(ch: &[Push]) -> Vec<(usize, V3, V3)> {
    let mut each: Vec<(usize, V3, V3)> = Vec::new();
    for &(r, df, dm, _) in ch {
        match each.iter_mut().find(|e| e.0 == r) {
            Some(e) => (0..3).for_each(|k| (e.1[k], e.2[k]) = (e.1[k] + df[k], e.2[k] + dm[k])),
            None => each.push((r, df, dm)),
        }
    }
    each
}

/// The lists as plain vectors: every change's sums, one entry per reaction it reaches, bit for bit.
fn written(changes: &[Vec<Push>], reactions: usize, lines: &[(V3, V3)]) -> (MassMoves, Vec<Vec<Vec<u64>>>) {
    let mut w = Writing::new(reactions);
    w.lines(lines.to_vec());
    let mut plain: Vec<Vec<Vec<u64>>> = vec![Vec::new(); reactions];
    for ch in changes {
        w.change(ch);
        for (r, df, dm) in summed(ch) {
            plain[r].push(bits(&(df, dm)));
        }
    }
    (w.done(), plain)
}

// Read back exactly as written, entry for entry and bit for bit (a -0 is not the shared 0), while
// a change reaching many reactions keeps its wrench once.
#[test]
fn the_lists_read_as_written_and_a_change_is_kept_once() {
    let a = ([1.0, -2.0, 3.0], [0.5, 0.0, -0.25]);
    let b = ([1e-300, 0.0, 0.0], [0.0, 0.0, 7.0]);
    let negative_zero = ([-0.0, 0.0, 0.0], [0.0; 3]);
    let changes: Vec<Vec<(usize, V3, V3)>> = vec![
        (0..5).map(|r| (r, a.0, a.1)).collect(),
        (0..5).map(|r| (r, [0.0; 3], [0.0; 3])).collect(),
        vec![(1, b.0, b.1), (3, a.0, a.1)],
        vec![(4, negative_zero.0, negative_zero.1)],
        (0..5).map(|r| (r, [0.0; 3], [0.0; 3])).collect(),
    ];
    let mut w = Writing::new(5);
    let mut plain: Vec<Vec<Vec<u64>>> = vec![Vec::new(); 5];
    for ch in &changes {
        w.change(&plain_pushes(ch));
        for (r, df, dm) in ch {
            plain[*r].push(bits(&(*df, *dm)));
        }
    }
    let inf = ([f64::INFINITY; 3], [f64::INFINITY; 3]);
    w.only(2, inf);
    plain[2] = vec![bits(&inf)];
    let m = w.done();
    assert_eq!(lists(&m, 5), plain);
    assert_eq!(m.entries(), plain.iter().map(Vec::len).sum::<usize>());
    // The 0, a, b, a again in its own change, -0, and the infinite.
    assert_eq!(m.kept(), 6);
    assert!(!m.is_empty(0) && m.of(0).len() == 3);
    let clone = m.clone();
    assert!(clone.shares(&m));
}

// A tension's move of -0 on a line a change does not reach writes 0s of other signs on the reactions its
// coupling acts on: each sign pattern is kept once over every change, not once a change, and every list
// still reads bit for bit as written.
#[test]
fn signed_zeros_are_kept_once_over_every_change() {
    let (minus, mixed) = (([-0.0, 0.0, -0.0], [0.0, -0.0, 0.0]), ([0.0, -0.0, 0.0], [-0.0; 3]));
    let changes: Vec<Vec<(usize, V3, V3)>> = (0..1000)
        .map(|i| {
            let own = ([f64::from(i) + 1.0, 0.0, 0.0], [0.0, 0.0, -2.0]);
            vec![(0, own.0, own.1), (1, minus.0, minus.1), (2, mixed.0, mixed.1), (3, [0.0; 3], [0.0; 3]), (4, minus.0, minus.1)]
        })
        .collect();
    let changes: Vec<Vec<Push>> = changes.iter().map(|ch| plain_pushes(ch)).collect();
    let (m, plain) = written(&changes, 5, &[]);
    assert_eq!(lists(&m, 5), plain);
    // The shared 0, each change's own wrench, and the two sign patterns once each.
    assert_eq!(m.kept(), 1 + 1000 + 2);
    // A run of one entry is one token: 1,000 0s on reaction 3 cost a few bytes, not 4,000.
    assert!(m.bytes() < 48 * (1 + 1000 + 2) + 4 * 1000 + 8 * 10, "{} bytes", m.bytes());
}

// A body's measure moving a train's lines: each reaction the coupling acts on gets the body's own change (where
// the body is on it) plus each line's wrench times minus the line's tension move on that side, and a 0 times the
// lines the measure does not move. Each such sum is kept as its terms, the scalars once a change, and reads back
// to the bit: its zeros' signs, a sum that cancels, an infinite term, a line's term written as something other
// than the line's wrench times its scalar, and the 0s of every line the change does not move.
#[test]
fn a_sum_through_a_trains_lines_reads_back_to_the_bit_from_its_terms() {
    let lines: Vec<(V3, V3)> = vec![
        ([0.6, 0.8, 0.0], [12.5, -3.25, 0.0]),
        ([-0.6, 0.0, 0.8], [0.0, 7.0, -1.0 / 3.0]),
        ([0.0, 0.0, 1.0], [-0.0, 2.0, 0.0]),
        ([1.0 / 3.0, -2.0 / 3.0, 2.0 / 3.0], [5.0, 0.0, -0.0]),
    ];
    let times = |l: usize, s: f64| (lines[l].0.map(|x| -s * x), lines[l].1.map(|x| -s * x));
    let push = |r: usize, l: usize, s: f64| -> Push {
        let (f, m) = times(l, s);
        (r, f, m, Some((l as u32, s)))
    };
    let sides: [(usize, f64); 4] = [(0, 1.0), (1, -1.0), (2, 1.0), (3, -1.0)];
    let mut changes: Vec<Vec<Push>> = Vec::new();
    for i in 0..400 {
        let x = f64::from(i);
        let own = ([0.1 * x - 3.0, 1e-3 / (x + 1.0), 0.0], [x.sin(), 0.0, -(x * 0.37).cos()]);
        let mut ch: Vec<Push> = vec![(0, own.0, own.1, None), (4, own.0, own.1, None)];
        let dx = [if i % 3 == 0 { -0.0 } else { 0.5 + x }, if i % 5 == 0 { 0.0 } else { -1.0 / (x + 2.0) }, 0.0, if i % 7 == 0 { 1e-300 } else { -0.0 }];
        for (l, &d) in dx.iter().enumerate() {
            for &(r, side) in &sides {
                ch.push(push(r, l, side * d));
            }
        }
        match i % 11 {
            // A line's term cancelling another to 0 on one reaction.
            0 => {
                ch.push(push(2, 0, -(0.5 + x)));
                ch.push(push(2, 1, 1.0 / (x + 2.0)));
            }
            // A term said to be a line's that is not its wrench times the scalar.
            1 => ch.push((3, [1.0, 2.0, 3.0], [4.0, 5.0, 6.0], Some((2, 7.0)))),
            // An infinite change on a line's reaction.
            2 => ch.push((1, [f64::INFINITY; 3], [f64::INFINITY; 3], None)),
            // A line that is not known.
            3 => ch.push((2, [1.0; 3], [2.0; 3], Some((99, 1.0)))),
            _ => {}
        }
        changes.push(ch);
    }
    let (m, plain) = written(&changes, 5, &lines);
    assert_eq!(lists(&m, 5), plain);
    assert_eq!(m.entries(), plain.iter().map(Vec::len).sum::<usize>());
    // Read twice and from a clone of the iterator, the same.
    let again: Vec<Vec<u64>> = m.of(2).clone().map(|w| bits(&w)).collect();
    assert_eq!(again, plain[2]);
    // Kept whole: the 0 and its signed patterns, each change's own change and the terms no line explains, not a
    // wrench for each reaction a change's lines reach.
    let whole = plain.iter().flatten().collect::<std::collections::HashSet<_>>().len();
    assert!(m.kept() < whole / 2, "{} wrenches kept whole of {whole} distinct", m.kept());
}

// Changes written at random, of random signs, zeros and lines, read back bit for bit.
#[test]
fn random_sums_read_back_to_the_bit() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let pick = |next: &mut dyn FnMut() -> u64| -> f64 {
        match next() % 8 {
            0 => 0.0,
            1 => -0.0,
            2 => f64::from((next() % 7) as u32) - 3.0,
            3 => f64::INFINITY,
            _ => (next() as f64 / u64::MAX as f64 - 0.5) * 10f64.powi((next() % 9) as i32 - 4),
        }
    };
    let lines: Vec<(V3, V3)> = (0..6).map(|_| (std::array::from_fn(|_| pick(&mut next)), std::array::from_fn(|_| pick(&mut next)))).collect();
    let lines: Vec<(V3, V3)> = lines.into_iter().map(|(u, m)| (u.map(|x| if x.is_finite() { x } else { 1.5 }), m)).collect();
    let mut changes: Vec<Vec<Push>> = Vec::new();
    for _ in 0..3000 {
        let n = (next() % 12) as usize;
        let ch = (0..n)
            .map(|_| {
                let r = (next() % 6) as usize;
                if next() % 2 == 0 {
                    let l = (next() % 6) as usize;
                    let s = pick(&mut next);
                    (r, lines[l].0.map(|x| -s * x), lines[l].1.map(|x| -s * x), Some((l as u32, s)))
                } else {
                    (r, std::array::from_fn(|_| pick(&mut next)), std::array::from_fn(|_| pick(&mut next)), None)
                }
            })
            .collect();
        changes.push(ch);
    }
    let (m, plain) = written(&changes, 6, &lines);
    assert_eq!(lists(&m, 6), plain);
}

fn build_model(src: &str, name: &str, paths: &[&str]) -> super::Model {
    use crate::tests::REGISTRY as REG;
    let d = ink_lang::Doc::load_str_in(&REG, src, name, std::path::Path::new("."), &[]).unwrap();
    let paths: Vec<String> = paths.iter().map(|p| (*p).to_string()).collect();
    crate::build(&d.reloader().unwrap(), "root", [0.0, 0.0, -9.81], 0.0, &paths, true).unwrap()
}

fn bump_frame(t: f64) -> [f64; 12] {
    let d = t - 0.51;
    let bump = 500.0 / (1.0 + 4000.0 * d * d);
    [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, bump, 0.0, 0.0]
}

// Lumps riding an arm that turns on a cart that slides: each lump's measures reach both joints.
fn riding(lumps: usize, motion: &str) -> super::Model {
    let placed: String = (0..lumps).map(|i| format!("(instance l{i} lump (at (move {} 0 10) (frame-of arm)))\n", 10 + 10 * i)).collect();
    let src = format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body cart (shape (box 40 30 10)) (attr density 2.7g/cm3))
(body arm (shape (move (box 100 10 6) 50 0 0)) (attr density 2.7g/cm3))
(body lump (shape (box 5 5 5)) (attr density 7.8g/cm3))
(assembly (sys (s 0))
  (instance cart cart (at) (slide x s) (effort-limits -100N 100N))
  (instance arm arm (at (move 0 0 10) (frame-of cart)) (turn z (* 0.5 s)))
  {placed})
(assembly root (instance sys (sys {motion})))"#
    );
    build_model(&src, "riding.ink", &["root/sys/cart", "root/sys/arm"])
}

// A moment keeps each change's wrench once, so what it holds grows with the measures, not with the
// measures times the reactions they reach; and a moment cloned shares them.
#[test]
fn a_moment_keeps_each_measures_change_once_whatever_it_reaches() {
    let lumps = 8;
    let model = riding(lumps, "(* 100 (/ t 1s) (/ t 1s))");
    let measures: usize = model.bodies.iter().map(|b| b.measure.len()).sum();
    let reaching: usize = model.bodies.iter().map(|b| b.measure.len() * b.of.len()).sum();
    let m = model.at(0.5);
    assert!(m.unsolved.is_none(), "{:?}", m.unsolved);
    let mw = &m.mass_w;
    let nr = model.reactions.len();
    assert!(lumps * 10 <= measures && measures + lumps * 10 <= reaching, "{measures} measures reach {reaching}: each lump rides both joints");
    assert!(mw.entries() > measures, "{} entries, {measures} measures", mw.entries());
    assert!(mw.kept() <= measures + 1, "{} wrenches kept for {measures} measures", mw.kept());
    let bound = std::mem::size_of::<(V3, V3)>() * (measures + 1) + std::mem::size_of::<usize>() * (nr + 1) + 4 * mw.entries();
    assert!(mw.bytes() <= bound, "{} bytes, at most {bound}", mw.bytes());
    let clone = (*m).clone();
    assert!(clone.mass_w.shares(mw));
}

// After the steps are chosen the model keeps the moments they are read at, the span's ends and each
// step's middle, and no others: not the middles of steps split again, nor the turn searches' probes.
#[test]
fn a_step_choice_keeps_only_the_moments_its_steps_are_read_at() {
    let model = riding(2, "(* 100 (/ t 1s) (/ t 1s) (/ t 1s) (/ t 1s))");
    let span = (0.0, 1.0);
    let steps = model.steps(span);
    assert!(steps.ends.len() > crate::steps::START_STEPS + 1, "the steps split: {}", steps.ends.len());
    let mut read: Vec<u64> = [span.0, span.1].into_iter().chain(steps.ends.windows(2).map(|w| ink_core::eval::span_mid((w[0], w[1])))).map(f64::to_bits).collect();
    read.sort_unstable();
    read.dedup();
    let mut kept: Vec<u64> = model.moments.lock().unwrap().keys().map(|k| k.0).collect();
    kept.sort_unstable();
    assert_eq!(kept, read);
    // Read again, the steps' moments are those kept.
    let before = model.at(0.0);
    assert!(std::sync::Arc::ptr_eq(&before, &model.at(0.0)));
}

#[test]
fn step_trim_preserves_moments_outside_the_chosen_span() {
    let model = riding(2, "(* 100 (/ t 1s) (/ t 1s) (/ t 1s) (/ t 1s))");
    let outside = model.at(-1.0);
    let _ = model.steps((0.0, 1.0));
    assert!(std::sync::Arc::ptr_eq(&outside, &model.at(-1.0)), "trimming (0, 1) must not evict cached moment at -1");
}

#[test]
fn reaction_peak_probes_call_serve_frame_once_per_moment() {
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    // Constant vertical load on a motionless arm, read in a translating frame whose X- and Y-moments both peak
    // at t = 0.51 so two reaction brackets search the same off-grid timestamps in parallel.
    let model = riding(1, "0");
    let calls: Mutex<HashMap<u64, usize>> = Default::default();
    let frame = |t: f64| {
        let n = {
            let mut map = calls.lock().unwrap();
            let c = map.entry(t.to_bits()).or_default();
            *c += 1;
            *c
        };
        // Raise X and Y offsets (shifting both X- and Y-moments via vertical force) on repeat visits to any probe.
        let base = 10.0 * (1.0 - 4.0 * (t - 0.51) * (t - 0.51));
        let bump = if n > 1 { 100.0 } else { 0.0 };
        [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, base + bump, base + bump, 0.0]
    };
    let serve = super::Serve { claim: 0, reaction: 0, frame: Some(&frame), turns: &[] };
    let steps = model.steps_for((0.0, 1.0), &serve);
    let on_grid: HashSet<u64> = steps.ends.iter().copied().chain(steps.ends.windows(2).map(|w| ink_core::eval::span_mid((w[0], w[1])))).map(f64::to_bits).collect();
    let probe_calls: Vec<(f64, usize)> = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(k, _)| {
            let t = f64::from_bits(**k);
            !on_grid.contains(k) && (t * 64.0).fract() != 0.0
        })
        .map(|(k, v)| (f64::from_bits(*k), *v))
        .collect();
    assert!(!probe_calls.is_empty(), "expected off-grid peak probes near 0.51");
    assert!(probe_calls.iter().all(|&(_, c)| c == 1), "each off-grid probe must call Serve::frame once: {probe_calls:?}");
    assert!(steps.ends.iter().any(|&t| (t - 0.51).abs() < 1e-3), "peak at 0.51 must be bracketed: {:?}", steps.ends);
}

fn measure_choose<T>(prune: bool, f: impl FnOnce() -> T) -> (T, usize) {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            PRUNE_DURING_CHOOSE.set(self.0);
        }
    }
    let _guard = Reset(PRUNE_DURING_CHOOSE.replace(prune));
    PEAK_MOMENTS.set(0);
    let out = f();
    (out, PEAK_MOMENTS.get())
}

fn assert_steps_bit_identical(a: &ink_lang::Steps, b: &ink_lang::Steps) {
    assert_eq!(a.ends.iter().map(|x| x.to_bits()).collect::<Vec<_>>(), b.ends.iter().map(|x| x.to_bits()).collect::<Vec<_>>(), "step ends differ");
    assert_eq!(
        a.unchecked.iter().map(|&(x, y)| (x.to_bits(), y.to_bits())).collect::<Vec<_>>(),
        b.unchecked.iter().map(|&(x, y)| (x.to_bits(), y.to_bits())).collect::<Vec<_>>(),
        "unchecked steps differ"
    );
    assert_eq!(
        a.loose.iter().map(|&(x, y)| (x.to_bits(), y.to_bits())).collect::<Vec<_>>(),
        b.loose.iter().map(|&(x, y)| (x.to_bits(), y.to_bits())).collect::<Vec<_>>(),
        "loose steps differ"
    );
    assert_eq!(a.basis, b.basis, "step basis differs");
}

fn assert_moment_bit_identical(a: &super::Moment, b: &super::Moment, nr: usize) {
    let fbits = |xs: &[f64]| xs.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(a.t.to_bits(), b.t.to_bits());
    assert_eq!(fbits(&a.effort), fbits(&b.effort));
    assert_eq!(fbits(&a.f), fbits(&b.f));
    assert_eq!(fbits(&a.bound), fbits(&b.bound));
    assert_eq!(fbits(&a.bound_f), fbits(&b.bound_f));
    assert_eq!(fbits(&a.mass), fbits(&b.mass));
    assert_eq!(fbits(&a.mass_t), fbits(&b.mass_t));
    assert_eq!(fbits(&a.tensions), fbits(&b.tensions));
    assert_eq!(fbits(&a.lo), fbits(&b.lo));
    assert_eq!(fbits(&a.hi), fbits(&b.hi));
    assert_eq!(a.reactions.len(), b.reactions.len());
    for (ra, rb) in a.reactions.iter().zip(&b.reactions) {
        assert_eq!(fbits(&ra.force), fbits(&rb.force));
        assert_eq!(fbits(&ra.moment), fbits(&rb.moment));
        assert_eq!(fbits(&ra.frame), fbits(&rb.frame));
    }
    assert_eq!(lists(&a.mass_w, nr), lists(&b.mass_w, nr));
}

fn read_times(span: (f64, f64), steps: &ink_lang::Steps) -> Vec<f64> {
    let mut ts: Vec<f64> = [span.0, span.1].into_iter().chain(steps.ends.windows(2).map(|w| ink_core::eval::span_mid((w[0], w[1])))).collect();
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|a, b| a.to_bits() == b.to_bits());
    ts
}

// Exercise a real hit even when the caller disabled caching or has no writable cache.
fn run_with_step_cache() -> bool {
    const CHILD: &str = "INK_TEST_STEP_CACHE";
    if std::env::var_os(CHILD).is_some() {
        return false;
    }
    let name = std::thread::current().name().unwrap().to_owned();
    let dir = std::env::temp_dir().join(format!("ink-steps-{}-{}", std::process::id(), name.rsplit("::").next().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name])
        .env(CHILD, "1")
        .env_remove("INK_NO_CACHE")
        .env("INK_CACHE_DIR", &dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(dir);
    assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    true
}

#[test]
fn motors_on_one_argument_keep_no_steps_without_a_file_span() {
    if run_with_step_cache() {
        return;
    }
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body cart (shape (box 40 30 10)) (attr density 2.7g/cm3))
(body arm (shape (move (box 100 10 6) 50 0 0)) (attr density 2.7g/cm3))
(assembly (sys (s 0))
  (instance cart cart (at) (slide x s) (effort-limits -100N 100N))
  (instance arm arm (at (move 0 0 10) (frame-of cart)) (turn z (* 0.5 s)) (effort-limits -900N*mm 900N*mm)))
(assembly root (instance sys (sys (* 20 (/ t 1s) (/ t 1s)))))"#;
    let mut m = build_model(src, "shared.ink", &["root/sys/cart", "root/sys/arm"]);
    assert!(!m.drives.is_empty(), "two motors read one argument");
    let (reload, target, _) = m.twin.as_ref().unwrap();
    let paths = ["root/sys/cart".into(), "root/sys/arm".into()];
    let kinematic = |claimed| crate::mechanism::build_as(reload, target, m.gravity, 0.0, &paths, claimed, true, &[]).unwrap();
    assert!(kinematic(false).cache_steps);
    assert!(!kinematic(true).cache_steps);
    let span = (0.0, 1.0);
    assert!(m.step_key(span).is_some());
    m.span = None;
    assert!(m.step_key(span).is_none());
}

#[test]
fn kinematic_steps_keep_the_same_bounds_and_readings() {
    if run_with_step_cache() {
        return;
    }
    let span = (0.0, 1.0);
    let fresh = riding(2, "(* 20 (/ t 1s) (/ t 1s))");
    let steps = fresh.steps(span);
    let (reload, target, _) = fresh.twin.as_ref().unwrap();
    let paths = ["root/sys/cart".into(), "root/sys/arm".into()];
    let model = || crate::mechanism::build_as(reload, target, fresh.gravity, 0.0, &paths, true, true, &[]).unwrap();
    let first = model();
    assert_steps_bit_identical(&steps, &first.steps(span));
    let mut again = model();
    let choices = super::CHOSEN.get();
    // A claim may ask for one pose before asking for the step endpoints.
    assert_moment_bit_identical(&fresh.read(0.5), &again.read(0.5), fresh.reactions.len());
    assert_steps_bit_identical(&steps, &again.steps(span));
    assert_eq!(super::CHOSEN.get(), choices, "a fresh model should reuse the choice");
    for t in read_times(span, &steps) {
        assert_moment_bit_identical(&fresh.over(span, t), &again.over(span, t), fresh.reactions.len());
    }
    let _ = again.steps_eased(span, 0, 1.0);
    assert_eq!(super::CHOSEN.get(), choices + 1, "the default choice cannot serve an eased limit");
    let key = again.step_key(span).expect("cacheable model");
    again.actuators[0].source = "moved.ink:42".into();
    assert_eq!(Some(key), again.step_key(span));
    assert_eq!(Some(key), first.step_key(span));
    assert_ne!(Some(key), again.step_key((0., 0.5)));
    assert_ne!(Some(key), riding(2, "(* 22 (/ t 1s) (/ t 1s))").step_key(span));
    again.bodies[0].mass *= 2.;
    assert_ne!(Some(key), again.step_key(span));
    again.solves.push(0);
    assert!(again.step_key(span).is_none());
}

// During step choice, superseded midpoints of split steps are dropped each round rather than held until
// `choose` finishes, and both the chosen steps and every moment read on them match the unpruned run bit for bit.
#[test]
fn superseded_split_midpoints_are_dropped_during_step_choice() {
    let span = (0.0, 1.0);
    // Sharp off-line bump in a reaction claim's frame: Phase A stops at START_STEPS, then Phase B splits
    // across many rounds.
    let serve = super::Serve { claim: 0, reaction: 0, frame: Some(&bump_frame), turns: &[] };

    let pruned = riding(2, "(* 20 (/ t 1s) (/ t 1s))");
    let unpruned = riding(2, "(* 20 (/ t 1s) (/ t 1s))");

    let (steps_pruned, peak_pruned) = measure_choose(true, || pruned.steps_for(span, &serve));
    let (steps_unpruned, peak_unpruned) = measure_choose(false, || unpruned.steps_for(span, &serve));

    assert_steps_bit_identical(&steps_pruned, &steps_unpruned);
    let read = read_times(span, &steps_pruned);
    assert!(peak_pruned <= read.len(), "pruned peak {peak_pruned} must stay within final read moments {}", read.len());
    assert!(peak_unpruned > peak_pruned + 10, "test must exercise multi-round splitting: pruned peak {peak_pruned} vs unpruned peak {peak_unpruned}");
    let nr = pruned.reactions.len();
    for &t in &read {
        let (ma, sa) = pruned.shaken(span, Some(&serve), 0, t);
        let (mb, sb) = unpruned.shaken(span, Some(&serve), 0, t);
        assert_moment_bit_identical(&ma, &mb, nr);
        assert_eq!(sa.len(), sb.len());
    }
}

// Effort-driven splitting (without Serve, driven by a time-varying effort-limit dip) also drops superseded
// split midpoints per round and returns bit-identical steps, moments, and RMS.
#[test]
fn effort_split_pruning_bounds_peak_and_matches_unpruned() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body cart (shape (box 40 30 10)) (attr density 2.7g/cm3))
(body arm (shape (move (box 100 10 6) 50 0 0)) (attr density 2.7g/cm3))
(fn dip (u) (- 0.5 (* 0.49 (/ 1 (+ 1 (* 8000 (- u 0.37) (- u 0.37)))))))
(assembly (sys (s 0))
  (instance cart cart (at) (slide x s) (effort-limits (* -1N (dip (/ t 1s))) (* 1N (dip (/ t 1s)))))
  (instance arm arm (at (move 0 0 10) (frame-of cart)) (turn z (* 0.2 s))))
(assembly root (instance sys (sys (* 20 (/ t 1s) (/ t 1s)))))"#;
    let build = || build_model(src, "dip.ink", &["root/sys/cart", "root/sys/arm"]);
    let span = (0.0, 1.0);
    let pruned = build();
    let unpruned = build();

    let (steps_pruned, peak_pruned) = measure_choose(true, || pruned.steps(span));
    let (steps_unpruned, peak_unpruned) = measure_choose(false, || unpruned.steps(span));

    assert_steps_bit_identical(&steps_pruned, &steps_unpruned);
    let read = read_times(span, &steps_pruned);
    assert!(peak_pruned <= read.len(), "pruned peak {peak_pruned} must stay within final read moments {}", read.len());
    assert!(peak_unpruned > peak_pruned + 5, "expected multi-round effort splitting: pruned peak {peak_pruned} vs unpruned peak {peak_unpruned}");
    let nr = pruned.reactions.len();
    for &t in &read {
        assert_moment_bit_identical(&pruned.over(span, t), &unpruned.over(span, t), nr);
    }
    let (rms_p, band_p) = pruned.rms(0, span).unwrap();
    let (rms_u, band_u) = unpruned.rms(0, span).unwrap();
    assert_eq!(rms_p.to_bits(), rms_u.to_bits());
    assert_eq!(band_p.to_bits(), band_u.to_bits());
}

// When `round_enough` resolves a spinning group (changing `rest` away from all-true), its all-true probe
// moments are dropped before Phase B evaluates the resolved `rest` moments.
#[test]
fn round_enough_resolved_group_drops_rest_moments_before_phase_b() {
    // An eccentric arm spinning on a single turning link: `round_enough` evaluates rest=[true],
    // finds the eccentric departure moves effort past 1%, resolves the group (rest=[false]), and continues.
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body arm (shape (move (box 80 12 8) 40 0 0)) (attr density 2.7g/cm3))
(assembly (sys (a 0))
  (instance arm arm (at) (turn y a) (effort-limits -5000N*mm 5000N*mm)))
(assembly root (instance sys (sys (* 120deg (/ t 1s)))))"#;
    let build = || build_model(src, "spin.ink", &["root/sys/arm"]);
    let span = (0.0, 1.0);
    let pruned = build();
    let unpruned = build();
    assert!(!pruned.groups.is_empty(), "expected spinning group");

    let (steps_pruned, peak_pruned) = measure_choose(true, || pruned.steps(span));
    let (steps_unpruned, peak_unpruned) = measure_choose(false, || unpruned.steps(span));

    assert_steps_bit_identical(&steps_pruned, &steps_unpruned);
    let read = read_times(span, &steps_pruned);
    assert!(peak_pruned <= read.len(), "pruned peak {peak_pruned} must stay within final read moments {}", read.len());
    assert!(peak_unpruned > peak_pruned, "expected round_enough rest=[true] moments to be dropped before Phase B: pruned {peak_pruned} vs unpruned {peak_unpruned}");
    let nr = pruned.reactions.len();
    for &t in &read {
        assert_moment_bit_identical(&pruned.over(span, t), &unpruned.over(span, t), nr);
    }
}

// Incremental pruning during a second choice (`steps_for`) must not evict moments still read by an
// earlier finished choice (`steps`).
#[test]
fn incremental_pruning_preserves_moments_of_earlier_choices() {
    let span = (0.0, 1.0);
    let model = riding(2, "(* 20 (/ t 1s) (/ t 1s))");
    let base_steps = model.steps(span);
    let base_mids: Vec<(f64, std::sync::Arc<super::Moment>)> = base_steps
        .ends
        .windows(2)
        .map(|w| {
            let t = ink_core::eval::span_mid((w[0], w[1]));
            (t, model.at(t))
        })
        .collect();

    let serve = super::Serve { claim: 0, reaction: 0, frame: Some(&bump_frame), turns: &[] };
    let refined = model.steps_for(span, &serve);
    assert!(refined.ends.len() > base_steps.ends.len(), "serve must split base steps further");

    for (t, before) in base_mids {
        assert!(std::sync::Arc::ptr_eq(&before, &model.at(t)), "earlier choice's moment at t={t} was evicted");
    }
}
