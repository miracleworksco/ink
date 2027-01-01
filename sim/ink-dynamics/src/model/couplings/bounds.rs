use super::{Linear, Site};
use crate::model::Input;
use ink_core::interval::add_up;

/// a * b, but 0 where either is 0: a zero factor annuls an infinite bound instead of giving NaN.
pub fn times(a: f64, b: f64) -> f64 {
    if a == 0.0 || b == 0.0 { 0.0 } else { a * b }
}

/// Nonnegative a * b rounded up; 0 where either is 0, NaN where either is NaN.
pub(crate) fn times_up(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a == 0.0 || b == 0.0 { 0.0 } else { ink_core::interval::mul_up(a, b) }
}

/// Opposite signs of t and rate, read from the signs: their product can underflow to 0.
pub fn enters(t: f64, rate: f64) -> bool {
    (t < 0.0 && rate > 0.0) || (t > 0.0 && rate < 0.0)
}

pub(in crate::model) fn leaves(t: f64, rate: f64) -> bool {
    (t > 0.0 && rate > 0.0) || (t < 0.0 && rate < 0.0)
}

/// 1/E - 1 at the A end, 1 - EB at the B end, rounded up.
pub(in crate::model) fn stage_worst(e: f64, at_a: bool) -> f64 {
    use ink_core::interval::{I, div_o, sub_o};
    let one = I::point(1.0);
    if at_a { sub_o(div_o(one, I::point(e)), one).hi } else { sub_o(one, I::point(e)).hi }
}

pub(crate) fn compound(worst: impl IntoIterator<Item = f64>) -> f64 {
    use ink_core::interval::{I, add_o, mul_o};
    worst.into_iter().fold(1.0, |p, w| mul_o(I::point(p), add_o(I::point(1.0), I::point(w))).hi)
}

pub(in crate::model) fn compound_sites(sites: &[Site], includes: impl Fn(&Site) -> bool) -> f64 {
    compound(sites.chunk_by(|a, b| a.stage == b.stage).filter_map(|stage| stage.iter().filter(|s| includes(s)).map(|s| s.worst).reduce(f64::max)))
}

/// Friction where power enters a site: F = (1 - e) T / (e - (1 - e) g), so T + g F passes e of what enters.
/// Linear once each site's power direction is fixed: solved again until the directions agree.
pub fn losses(sites: &[Site], held: &[f64]) -> Result<(Vec<f64>, Vec<f64>), String> {
    let n = sites.len();
    let own = |j: usize| sites[j].gain.iter().find(|g| g.0 == j).map_or(0.0, |g| g.1);
    let share = |j: usize| {
        // EB <= 0 puts zero transmitted torque between EB W and W/E for either
        // sign of W. Cancel exactly the nut's load, leaving any shaft load alone.
        if sites[j].holding {
            return 1.0;
        }
        let (e, g) = (sites[j].eff, own(j));
        let d = e - (1.0 - e) * g;
        // Self-locking with its lines set elsewhere: no gain settles it.
        if d <= 0.0 { 1.0 - e } else { (1.0 - e) / d }
    };
    let enters_at = |j: usize, t: f64| enters(t, sites[j].rate);
    let others = |j: usize, x: &[f64]| held[j] + sites[j].gain.iter().filter(|g| g.0 != j).map(|&(k, g)| g * x[k]).sum::<f64>();
    let mut x = vec![0.0; n];
    let mut tried: Vec<Vec<bool>> = Vec::new();
    // Where no directions agree, a part that passes under 1e-12 of the most power any passes is all but idle: its direction is
    // rounding's, and it loses nothing.
    let least = 1e-12 * held.iter().zip(sites).fold(0.0f64, |m, (h, s)| m.max((h * s.rate).abs()));
    let mut idle = 0.0;
    loop {
        let total: Vec<f64> = (0..n).map(|j| others(j, &x)).collect();
        let on: Vec<bool> = total.iter().enumerate().map(|(j, &t)| sites[j].holding || enters_at(j, t) && (t * sites[j].rate).abs() >= idle).collect();
        if tried.last() == Some(&on) {
            return Ok((x, total));
        }
        if tried.contains(&on) || tried.len() > 2 * n + 4 {
            if idle == 0.0 && least > 0.0 {
                (idle, x) = (least, vec![0.0; n]);
                tried.clear();
                continue;
            }
            return Err("the couplings' losses do not settle: which way power passes each coupling rests on the others' losses, and no way tried \
                        gives losses that pass it so"
                .into());
        }
        // x_j = share_j (held_j + sum g_jk x_k) where power enters j, else 0.
        let a: Vec<Vec<f64>> = (0..n)
            .map(|j| {
                let mut row = vec![0.0; n];
                row[j] = 1.0;
                if on[j] {
                    for &(k, g) in sites[j].gain.iter().filter(|g| g.0 != j) {
                        row[k] -= share(j) * g;
                    }
                }
                row
            })
            .collect();
        let b: Vec<f64> = (0..n).map(|j| if on[j] { share(j) * held[j] } else { 0.0 }).collect();
        match crate::simulate::linalg::Lu::of(a).map(|lu| lu.solve(&b)).filter(|x| x.iter().all(|v| v.is_finite())) {
            Some(next) => x = next,
            None => {
                return Err("the couplings' losses do not settle: couplings pass power round a loop, each one's loss charged on what the next passes back".into());
            }
        }
        tried.push(on);
    }
}

/// How far the shares |p| / P move where the pulls move by d in all: at most 2 d / P (infinite where P is 0).
pub(crate) fn shares_move(d: f64, total: f64) -> f64 {
    match d {
        0.0 => 0.0,
        _ if total > 0.0 => ink_core::interval::div_o(ink_core::interval::I::point(2.0 * d), ink_core::interval::I::point(total)).hi,
        _ => f64::INFINITY,
    }
}

/// x' W' - x W = (x' - x) W' + x sum (s'_i - s_i) (w_i - W), W = sum s_i w_i: bounded by dx most + |x| shares_move off.
pub(crate) fn shared_move(dx: f64, most: f64, x: f64, pull: f64, total: f64, off: f64) -> f64 {
    add_up(times_up(dx, most), times_up(times_up(x.abs(), shares_move(pull, total)), off))
}

/// By site, how far each `held` moves the losses x_j = slope_j (held_j + sum g_jk x_k), per unit, their gains as signed:
/// losses that lower one another settle where `passes_bound`, which takes them all to add, does not. Rounded up past the
/// solve's own error and what the gains may stray by (`slip`); None where there is no such solve.
pub(crate) fn loss_moves(slope: &[f64], gain: &[Vec<(usize, f64)>], slip: &[Vec<(usize, f64)>]) -> Option<Vec<Vec<f64>>> {
    let n = slope.len();
    let a: Vec<Vec<f64>> = (0..n)
        .map(|j| {
            let mut row = vec![0.0; n];
            row[j] = 1.0;
            gain[j].iter().filter(|g| g.0 != j).for_each(|&(k, g)| row[k] -= times(slope[j], g));
            row
        })
        .collect();
    if !a.iter().flatten().all(|v| v.is_finite()) {
        return None;
    }
    let lu = crate::simulate::linalg::Lu::of(a.clone())?;
    let columns: Vec<Vec<f64>> = (0..n).map(|k| lu.solve(&(0..n).map(|j| if j == k { slope[j] } else { 0.0 }).collect::<Vec<_>>())).collect();
    // x = a^-1 b, and what the solve leaves of b, passed back through it, is a millionth of it at most.
    let most = |x: &[f64]| x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    let inverse =
        (0..n).map(|k| lu.solve(&(0..n).map(|j| f64::from(u8::from(j == k))).collect::<Vec<_>>())).fold(vec![0.0; n], |s, c| s.iter().zip(&c).map(|(s, c)| s + c.abs()).collect());
    let exact = columns.iter().enumerate().all(|(k, x)| {
        let left: Vec<f64> = a.iter().enumerate().map(|(j, row)| row.iter().zip(x).map(|(a, x)| a * x).sum::<f64>() - if j == k { slope[j] } else { 0.0 }).collect();
        x.iter().all(|v| v.is_finite()) && most(&left) * most(&inverse) <= 1e-9 * most(x)
    });
    // What strays from b passes back through it: x = x0 + a^-1 slope (slip x), by its largest row.
    let stray = (0..n).map(|j| (0..n).map(|k| columns[k][j].abs() * slip[k].iter().map(|s| s.1.abs()).sum::<f64>()).sum::<f64>()).fold(0.0, f64::max);
    let by = 1e-6 + stray / (1.0 - stray);
    (exact && stray < 0.5).then(|| (0..n).map(|j| (0..n).map(|k| (columns[k][j].abs() + by * most(&columns[k])) * (1.0 + 1e-9)).collect()).collect())
}

/// The least fixed point of x = slope (held + |g| x), passed up from 0; infinite where not bounded.
pub(crate) fn passes_bound(slope: &[f64], held: &[f64], gain: &[Vec<(usize, f64)>]) -> Vec<f64> {
    let n = slope.len();
    let others = |j: usize| gain[j].iter().filter(move |g| g.0 != j);
    let pass_up = |y: &[f64]| -> Vec<f64> {
        (0..n)
            .map(|j| {
                if slope[j] == 0.0 {
                    return 0.0;
                }
                let s = others(j).fold(held[j].abs(), |s, &(k, g)| add_up(s, times_up(g.abs(), y[k])));
                times_up(slope[j], s)
            })
            .collect()
    };
    let mut x = vec![0.0; n];
    for _ in 0..n + 2 {
        let next = pass_up(&x);
        if next == x {
            return x;
        }
        x = next;
    }
    // No pass settles: solve x = b + M x and pad by e u (u = 1 + M u) past the solve's rounding. M >= 0, so a y
    // that one rounded-up pass keeps below itself bounds every pass from 0.
    let a: Vec<Vec<f64>> = (0..n)
        .map(|j| {
            let mut row = vec![0.0; n];
            row[j] = 1.0;
            others(j).for_each(|&(k, g)| row[k] -= times(slope[j], g.abs()));
            row
        })
        .collect();
    let b: Vec<f64> = (0..n).map(|j| times(slope[j], held[j].abs())).collect();
    if !a.iter().flatten().chain(&b).all(|v| v.is_finite()) {
        return vec![f64::INFINITY; n];
    }
    let Some(lu) = crate::simulate::linalg::Lu::of(a) else { return vec![f64::INFINITY; n] };
    let (x, u) = (lu.solve(&b), lu.solve(&vec![1.0; n]));
    if !x.iter().chain(&u).all(|v| v.is_finite()) {
        return vec![f64::INFINITY; n];
    }
    // The solve can leave an entry just below 0 (-5e-16); clamped, the check below still decides.
    let (x, u): (Vec<f64>, Vec<f64>) = (x.iter().map(|v| v.max(0.0)).collect(), u.iter().map(|v| v.max(0.0)).collect());
    let e = 1e-9 * x.iter().fold(f64::MIN_POSITIVE, |m, v| m.max(*v));
    let y: Vec<f64> = x.iter().zip(&u).map(|(x, u)| x * (1.0 + 1e-9) + e * u).collect();
    match pass_up(&y).iter().zip(&y).all(|(p, y)| p <= y) {
        true => y,
        false => vec![f64::INFINITY; n],
    }
}

/// Per coupling, whether its refusal is only how lines in parallel share a tension (`couple::ComponentOutcome::shared`):
/// every refused component it answers for is so, or, for a whole-mechanism refusal, every refused component at all.
pub(super) fn shared_couplings(refused: &[Option<String>], shared: &[bool], owned_by: &[Vec<usize>], whole: bool) -> Vec<bool> {
    let only = |bs: &mut dyn Iterator<Item = usize>| {
        let mut any = false;
        bs.filter(|&b| refused[b].is_some()).all(|b| {
            any = true;
            shared[b]
        }) && any
    };
    let everywhere = !whole || only(&mut (0..refused.len()));
    owned_by.iter().map(|bs| everywhere && only(&mut bs.iter().copied())).collect()
}

/// A move with the refused lines taken out: their least-norm moves and rounding at 0, and every free set's lift on them
/// emptied in place (no lift, no lines), so set `k` stays set `k` beside its lift-switch flag. A refused block's move
/// may be infinite, and it reaches no line of another block.
pub(in crate::model) fn without_refused(mut m: crate::couple::Moved, refused: impl Fn(usize) -> bool) -> crate::couple::Moved {
    for l in (0..m.dx.len()).filter(|&l| refused(l)) {
        (m.dx[l], m.off[l]) = (0.0, 0.0);
    }
    for set in m.lifts.iter_mut().filter(|(_, ls)| ls.iter().any(|&(l, _)| refused(l))) {
        *set = (0.0, Vec::new());
    }
    m
}

/// What a move of the tensions moves a site's held moment `coef` by, with what its terms' rounding may add to it
/// (`Moved::off`), at its lines' sizes, outward-rounded throughout. A term the site does not read (a coefficient of 0,
/// a lift on lines it has none on) adds nothing, however large what it would scale: 0 times an infinite move is not a NaN here.
pub(in crate::model) fn along_move(coef: &[(usize, f64)], moved: &crate::couple::Moved) -> f64 {
    use ink_core::interval::{I, add_dir, add_o, mag, mul_dir, mul_o};
    let mut direct = I::point(0.0);
    let mut off = 0.0f64;
    for &(l, c) in coef {
        if c == 0.0 {
            continue;
        }
        let dxl = moved.dx[l];
        if dxl != 0.0 || !c.is_finite() {
            direct = add_o(direct, mul_o(I::point(c), I::point(dxl)));
        }
        let offl = moved.off[l];
        if offl != 0.0 || !c.is_finite() {
            off = add_dir(off, mul_dir(c.abs(), offl, true), true);
        }
    }
    let mut lifts = 0.0f64;
    for (lift, ls) in &moved.lifts {
        let mut a = I::point(0.0);
        for &(l, c) in ls {
            if c == 0.0 {
                continue;
            }
            let mut al = I::point(0.0);
            let mut hit = false;
            for &(cl, cc) in coef {
                if cl == l {
                    al = add_o(al, I::point(cc));
                    hit = true;
                }
            }
            if hit && !(al.lo == 0.0 && al.hi == 0.0) {
                a = add_o(a, mul_o(I::point(c), al));
            }
        }
        if !(a.lo == 0.0 && a.hi == 0.0) {
            lifts = add_dir(lifts, mag(mul_o(a, I::point(*lift))), true);
        }
    }
    add_dir(add_dir(mag(direct), off, true), lifts, true)
}

/// A site's slip over the free sets whose lift may switch: set `k`'s spread is taken by flag `k` alone, so the two
/// must be the same sets in the same order (a set refused stays in place, emptied).
pub(super) fn kinked_slip(each: &[Vec<(usize, f64)>], kinks: &[bool]) -> Vec<(usize, f64)> {
    assert_eq!(each.len(), kinks.len(), "each free set's spread pairs with its own lift-switch flag");
    let mut out: Vec<(usize, f64)> = Vec::new();
    for (s, _) in each.iter().zip(kinks).filter(|x| *x.1) {
        s.iter().for_each(|&x| add_into(&mut out, x));
    }
    out
}

pub(super) fn add_into(out: &mut Vec<(usize, f64)>, (k, e): (usize, f64)) {
    match out.iter_mut().find(|o| o.0 == k) {
        Some(o) => o.1 = add_up(o.1, e),
        None => out.push((k, e)),
    }
}

/// Grows the kinks until the moves they give reach no new one (monotone: at most sets + 1 passes).
pub(super) fn settle_kinks(sets: usize, band: impl Fn(&[bool]) -> Vec<f64>, kinks_at: impl Fn(&[f64]) -> Vec<bool>) -> Vec<f64> {
    let mut kinks = vec![false; sets];
    let mut dx = band(&kinks);
    loop {
        let more: Vec<bool> = kinks.iter().zip(kinks_at(&dx)).map(|(a, b)| *a || b).collect();
        if more == kinks {
            return dx;
        }
        kinks = more;
        dx = band(&kinks);
    }
}

/// A set's lift is at most its length-weighted pretension over its length-weighted coefficients, plus its
/// largest over its least coefficient; the least-norm part's alike.
pub(super) fn linear(
    reads: &[super::losses::SiteRead],
    written: Vec<Option<Input>>,
    unit_moves: &[crate::couple::Moved],
    lines: &[crate::couple::Line],
) -> Vec<(Vec<Vec<f64>>, Option<std::sync::Arc<Linear>>)> {
    use ink_core::interval::{I, div_o};
    let div_up = |x: f64, y: f64| div_o(I::point(x), I::point(y)).hi;
    let sets: &[(f64, Vec<(usize, f64)>)] = unit_moves.first().map_or(&[], |m| &m.lifts);
    reads
        .iter()
        .zip(written)
        .map(|((coef, _, _, solo), input)| {
            let lin = |lift0, lift1, cancels| {
                input.filter(|_| *solo).map(|input| {
                    let per_need = unit_moves.iter().map(|m| coef.iter().map(|&(l, c)| c * m.dx[l]).sum()).collect();
                    std::sync::Arc::new(Linear { input, per_need, lift0, lift1, cancels })
                })
            };
            // A sum of line moments rounds at their size, pretension included: 1e-12 of the largest a tension can be.
            let size = 1e-12 * coef.iter().map(|x| x.1.abs()).sum::<f64>();
            let ends = |f: &dyn Fn(usize) -> f64| -> f64 {
                sets.iter()
                    .filter(|(_, ls)| !ls.is_empty())
                    .map(|(_, ls)| {
                        let (least, most) = ls.iter().fold((f64::INFINITY, 0.0f64), |(p, q), x| (p.min(x.1), q.max(x.1)));
                        let den = ls.iter().map(|&(l, c)| lines[l].length * c).sum::<f64>();
                        most * (ls.iter().map(|&(l, _)| lines[l].length * f(l)).sum::<f64>() / den + ls.iter().map(|&(l, _)| f(l)).fold(0.0, f64::max) / least)
                    })
                    .fold(0.0, f64::max)
            };
            let tmax0 = lines.iter().filter_map(|l| l.t0.map(f64::abs)).fold(0.0, f64::max) + ends(&|l| lines[l].installed().abs());
            // Each need's slope is its lines' least-norm moves, summed: known to their own rounding (`Moved::off`) too.
            let slope_off = |m: &crate::couple::Moved| coef.iter().map(|&(l, c)| c.abs() * m.off[l]).sum::<f64>();
            let most = |m: &crate::couple::Moved| (0..m.dx.len()).map(|l| m.most(l)).fold(0.0, f64::max);
            let (mut lift0, mut lift1): (f64, Vec<f64>) = (size * tmax0, unit_moves.iter().map(|m| size * (most(m) + ends(&|l| m.most(l))) + slope_off(m)).collect());
            if !(lift0.is_finite() && lift1.iter().all(|x| x.is_finite())) {
                (lift0, lift1) = (f64::INFINITY, vec![f64::INFINITY; unit_moves.len()]);
            }
            let mut cancels = true;
            let mut spread = vec![vec![0.0; unit_moves.len()]; sets.len()];
            for (set, (_, ls)) in sets.iter().enumerate() {
                let terms: Vec<f64> = ls.iter().map(|&(l, c)| c * coef.iter().filter(|x| x.0 == l).map(|x| x.1).sum::<f64>()).collect();
                let size_along = terms.iter().map(|x| x.abs()).sum::<f64>();
                if size_along == 0.0 {
                    continue;
                }
                let along = terms.iter().sum::<f64>().abs();
                let along_up = add_up(along, times_up(f64::EPSILON * (terms.len() + coef.len()) as f64, size_along));
                let least = ls.iter().map(|x| x.1).fold(f64::INFINITY, f64::min);
                let den = ls.iter().map(|&(l, c)| lines[l].length * c).sum::<f64>();
                if !(least > 0.0 && den > 0.0) {
                    let spread = vec![vec![f64::INFINITY; unit_moves.len()]; sets.len()];
                    return (spread, lin(f64::INFINITY, lift1, false));
                }
                cancels &= along <= 1e-9 * ls.iter().map(|&(l, c)| c * coef.iter().filter(|x| x.0 == l).map(|x| x.1.abs()).sum::<f64>()).sum::<f64>();
                // Padded by 1e-9 for the plain sums above.
                let up = |x: f64| x * (1.0 + 1e-9);
                let most = |f: &dyn Fn(usize) -> f64| ls.iter().map(|&(l, _)| f(l)).fold(0.0, f64::max);
                let most_lift = |f: &dyn Fn(usize) -> f64| add_up(div_up(up(ls.iter().map(|&(l, _)| lines[l].length * f(l)).sum::<f64>()), den), div_up(most(f), least));
                lift0 = add_up(lift0, times_up(up(along_up), most_lift(&|l| lines[l].installed().abs())));
                for (b, m) in unit_moves.iter().enumerate() {
                    let by = times_up(up(along_up), most_lift(&|l| m.most(l)));
                    (lift1[b], spread[set][b]) = (add_up(lift1[b], by), by);
                }
            }
            (spread, lin(lift0, lift1, cancels))
        })
        .collect()
}
