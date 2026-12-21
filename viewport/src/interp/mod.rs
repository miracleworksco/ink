use crate::compiled::{Changing, grid_of, plain};

mod allot;
mod ir;
mod table;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::values as test_values;

pub use allot::NO_STORE;
pub use table::{Text, is_wgsl, paint_programs, table, wgsl, wgsl_mine};
pub(crate) use table::{table_cached, wgsl_for, wgsl_membership};

use allot::allot;
use ir::{AGAIN, AGAINS, make};

/// 64 threads' registers take 16,128 bytes of workgroup memory: WebGPU guarantees 16,384 (lit/common.wgsl takes 16).
pub const REGS: usize = 63;
pub const WIDE: usize = NO_STORE as usize;
/// Charged lower, submissions ran long enough that the Radeon 8060S driver reset the device.
pub const COST: u32 = 32;
pub(super) const WIDE_BIT: u32 = 1 << 16;
/// A paint's head's second word (a paint's kind is 0, so the bit is free):
/// a leaf of constants, no instructions (its first word 0), its channels'
/// values the six words after (`constant`; interp.wgsl `changing_paint`).
const CONST_PAINT: u32 = 1 << 15;
pub(super) const SLOTS: u32 = 17;
pub(super) const SPILL: u32 = 30;
pub(super) const RELOAD: u32 = 31;
pub(super) const PINNED: usize = 3;
pub(super) const SWAP: u32 = 1 << 5;
pub(super) const B_CONST: u32 = 1 << 6;
pub(super) const B_MOMENT: u32 = 1 << 7;
pub(super) const MOMENT: u32 = 29;
pub(super) const PIECE: u32 = 26;
pub(super) const WORD: u32 = B_CONST;
pub(super) const JOIN: u32 = 27;
pub(super) const NOP: u32 = 28;
pub(super) const NONE: u32 = 255;
pub(super) const OUT: u32 = 8;
pub(super) const A: u32 = 16;
pub(super) const B: u32 = 24;

pub fn program(f: &Changing, moment: u32, paint: Option<&[i32; 6]>, all: bool) -> Result<Vec<u32>, String> {
    check_grids(f)?;
    if let Some(p) = paint.and_then(|roots| constant(f, roots)) {
        return Ok(p);
    }
    let mut wide = None;
    let mut separate = false;
    for apart in [false, true] {
        if apart && !separate {
            break;
        }
        let kept = make(f, moment, paint, apart, all, 0);
        separate = kept.kind != 0;
        if let Ok(p) = allot(kept, REGS, paint, false) {
            return Ok(p);
        }
        if let Ok(p) = allot(make(f, moment, paint, apart, all, AGAIN), WIDE, paint, false) {
            if registers(&p) as usize <= REGS {
                return Ok(p);
            }
            if wide.is_none() {
                wide = Some(p);
            }
        }
    }
    // (A formula's values past the group's registers are made again or
    // kept in the thread's own memory, loaded again where read
    // (`program_spilled`): instructions more where it is run, where the wide
    // file slows every instruction of every formula its text runs. A paint
    // is run by a loop without spills, interp.wgsl `fp_run`: paint.rs
    // splits it until it fits.)
    let narrow = if paint.is_none() { program_spilled(f, moment, paint, REGS, all).ok() } else { None };
    let mut p = match (narrow, wide) {
        (Some(p), _) => return Ok(p),
        (None, Some(p)) => p,
        (None, None) => program_spilled(f, moment, paint, WIDE, all)?,
    };
    p[1] |= WIDE_BIT;
    Ok(p)
}

/// Fast check equivalent to `program(f, 0, Some(roots), false).is_ok_and(|p| wide(&p))`
/// without running all `AGAINS` spill-minimization passes once a wide schedule is confirmed.
pub(crate) fn is_paint_wide(f: &Changing, roots: &[i32; 6]) -> bool {
    if check_grids(f).is_err() || constant(f, roots).is_some() {
        return false;
    }
    let paint = Some(roots);
    let mut saw_wide = false;
    let mut separate = false;
    for apart in [false, true] {
        if apart && !separate {
            break;
        }
        let kept = make(f, 0, paint, apart, false, 0);
        separate = kept.kind != 0;
        if allot(kept, REGS, paint, false).is_ok() {
            return false;
        }
        if let Ok(p) = allot(make(f, 0, paint, apart, false, AGAIN), WIDE, paint, false) {
            if registers(&p) as usize <= REGS {
                return false;
            }
            saw_wide = true;
        }
    }
    if saw_wide {
        return true;
    }
    for again in AGAINS {
        let made = make(f, 0, paint, false, false, again);
        let sep = made.kind != 0 && !f.indexed();
        if allot(made, WIDE, paint, true).is_ok() {
            return true;
        }
        if sep && allot(make(f, 0, paint, true, false, again), WIDE, paint, true).is_ok() {
            return true;
        }
    }
    false
}

/// A paint whose every channel is a constant (no point's, no moment's): its
/// channels given (the low six bits) with `CONST_PAINT`, then their values,
/// as `make` would load them (most of a painted surface: a label's ground).
fn constant(f: &Changing, roots: &[i32; 6]) -> Option<Vec<u32>> {
    if roots.iter().any(|&r| r >= 0 && f.kinds[r as usize] != 0) {
        return None;
    }
    let mut code = vec![0, CONST_PAINT, 0, 0, 0, 0, 0, 0];
    for (c, &r) in roots.iter().enumerate().filter(|(_, r)| **r >= 0) {
        code[1] |= 1 << c;
        code[2 + c] = plain(f.code[r as usize].v).to_bits();
    }
    Some(code)
}

/// A paint's program is `constant`'s.
pub fn is_constant(code: &[u32]) -> bool {
    code[0] == 0 && code[1] & CONST_PAINT != 0
}

pub fn wide(code: &[u32]) -> bool {
    code[1] & WIDE_BIT != 0
}

pub fn slots(code: &[u32]) -> u32 {
    code[1] >> SLOTS
}

pub fn registers(code: &[u32]) -> u32 {
    (0..code[0] as usize)
        .map(|i| code[4 + 2 * i])
        .filter(|w| w & 31 != PIECE && w & 31 != JOIN && w >> OUT & 255 != NO_STORE)
        .map(|w| (w >> OUT & 255) + 1)
        .max()
        .unwrap_or(0)
        .max(PINNED as u32)
}

pub fn runs(code: &[u32], pieces: u32) -> usize {
    runs_of(code, pieces, None)
}

fn runs_of(code: &[u32], pieces: u32, set: Option<&[u32]>) -> usize {
    let (n, mut i, mut ran) = (code[0] as usize, 0, 0);
    let base = 4;
    while i < n {
        let (w0, w1) = (code[base + 2 * i], code[base + 1 + 2 * i]);
        i += 1;
        if w0 & 31 == PIECE {
            let on = match (w0 & SWAP != 0, w0 & WORD != 0) {
                (false, _) => pieces & w1 != 0,
                _ if pieces == u32::MAX => true,
                (true, true) => set.is_none_or(|s| s.get(w1 as usize).is_none_or(|&w| w != 0)),
                (true, false) => set.is_none_or(|s| crate::compiled::piece_in(s, w1 as usize)),
            };
            if !on {
                i += (w0 >> OUT) as usize;
            }
            continue;
        }
        ran += 1;
    }
    ran
}

pub fn runs_in_set(table: &[u32], at: u32, k: u32, pieces: u32, set: Option<&[u32]>) -> usize {
    let place = table[4 + 3 * k as usize] - at;
    runs_of(&table[place as usize..], pieces, set)
}

#[cfg(test)]
pub fn program_in(f: &Changing, moment: u32, paint: Option<&[i32; 6]>, regs: usize, all: bool) -> Result<Vec<u32>, String> {
    check_grids(f)?;
    let made = make(f, moment, paint, false, all, AGAIN);
    let separate = made.kind != 0 && !f.indexed();
    match allot(made, regs, paint, false) {
        Err(_) if separate => allot(make(f, moment, paint, true, false, AGAIN), regs, paint, false),
        code => code,
    }
}

/// Of the programs spilling past `regs` registers, values made again from
/// the coordinates up to `AGAINS` steps, the one of fewest slots (in eights,
/// as the text holds them), then fewest instructions: a pass reaching the
/// slots zeroes them for every thread it starts (a 1,155-body robot at 1920x1200 on
/// an RTX 3080: its sheets pass 19.5 ms with 200 slots, 12.1 ms with 40),
/// where an instruction more costs only where its formula is run.
pub fn program_spilled(f: &Changing, moment: u32, paint: Option<&[i32; 6]>, regs: usize, all: bool) -> Result<Vec<u32>, String> {
    check_grids(f)?;
    let mut best: Option<Vec<u32>> = None;
    let mut err = None;
    for again in AGAINS {
        let made = make(f, moment, paint, false, all, again);
        let separate = made.kind != 0 && !f.indexed();
        let shared = allot(made, regs, paint, true);
        let apart = separate.then(|| allot(make(f, moment, paint, true, false, again), regs, paint, true));
        for p in std::iter::once(shared).chain(apart) {
            match p {
                Ok(p) => {
                    let cost = |p: &[u32]| (slots(p).next_multiple_of(8), p[0]);
                    if best.as_ref().is_none_or(|b| cost(&p) < cost(b)) {
                        best = Some(p);
                    }
                }
                Err(e) => err = Some(e),
            }
        }
    }
    best.ok_or_else(|| err.unwrap_or_default())
}

fn check_grids(f: &Changing) -> Result<(), String> {
    if f.code.iter().any(|s| s.op == 25 && grid_of(s.v).0 >= 1 << 21) {
        return Err("a grid past the 2^21 an instruction names".into());
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn is_paint_wide_matches_program_wide() {
    use crate::compiled::Step;
    let empty_grids = std::sync::Arc::new(Vec::new());
    // Constant paint: never wide.
    let c = Changing::read_paint_leaf(vec![Step { op: 0, a: 0, b: 0, c: 0, v: 0.5 }], empty_grids.clone()).unwrap();
    let roots = [0, 0, 0, -1, -1, -1];
    assert_eq!(is_paint_wide(&c, &roots), program(&c, 0, Some(&roots), false).is_ok_and(|p| wide(&p)));

    // Simple spatial paint (narrow, <= REGS).
    let narrow = Changing::read_paint_leaf(
        vec![Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 }, Step { op: 2, a: 0, b: 0, c: 0, v: 0.0 }, Step { op: 15, a: 0, b: 1, c: 0, v: 0.0 }],
        empty_grids.clone(),
    )
    .unwrap();
    let nroots = [2, 2, 2, -1, -1, -1];
    assert_eq!(is_paint_wide(&narrow, &nroots), program(&narrow, 0, Some(&nroots), false).is_ok_and(|p| wide(&p)));

    // Wide paint (> 63 live values at once: sum of 80 sines in forward & reverse order).
    let mut code = vec![Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 }];
    let mut sines = Vec::with_capacity(80);
    for k in 0..80 {
        let c_idx = code.len() as u32;
        code.push(Step { op: 0, a: 0, b: 0, c: 0, v: k as f64 * 0.1 + 1.0 });
        let m_idx = code.len() as u32;
        code.push(Step { op: 17, a: 0, b: c_idx, c: 0, v: 0.0 });
        let s_idx = code.len() as u32;
        code.push(Step { op: 11, a: m_idx, b: 0, c: 0, v: 0.0 });
        sines.push(s_idx);
    }
    let mut fwd = sines[0];
    for &s in &sines[1..] {
        let idx = code.len() as u32;
        code.push(Step { op: 15, a: fwd, b: s, c: 0, v: 0.0 });
        fwd = idx;
    }
    let mut rev = *sines.last().unwrap();
    for &s in sines[..sines.len() - 1].iter().rev() {
        let idx = code.len() as u32;
        code.push(Step { op: 15, a: rev, b: s, c: 0, v: 0.0 });
        rev = idx;
    }
    let diff = code.len() as u32;
    code.push(Step { op: 16, a: fwd, b: rev, c: 0, v: 0.0 });
    let wide_paint = Changing::read_paint_leaf(code, empty_grids).unwrap();
    let wroots = [diff as i32, diff as i32, diff as i32, -1, -1, -1];
    let expected = program(&wide_paint, 0, Some(&wroots), false).is_ok_and(|p| wide(&p));
    assert!(expected, "test paint should require wide registers");
    assert_eq!(is_paint_wide(&wide_paint, &wroots), expected);
}
