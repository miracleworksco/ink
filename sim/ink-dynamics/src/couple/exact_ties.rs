#[cfg(test)]
use super::Moved;
use super::{Balance, Basis, Scratch};
use crate::exact::{Exact, sum_of_products, two_under};
use crate::model::FLOAT;
use ink_core::interval::{I, add_o, add_up, mag, mul_o, sub_o};
use num_bigint::{BigInt, BigUint, Sign};
use std::collections::HashMap;
use std::sync::Arc;

type Whole = Vec<(Vec<BigInt>, i64)>;
type Groups = Vec<Option<(usize, bool, Exact)>>;

/// A way the balances are tied (`Basis::ties`): its part of each balance it holds, and what it still reads of each line
/// it reads (none, where it is exact).
pub(super) type Tie = (Vec<(usize, Exact)>, Vec<(usize, Exact)>);

#[derive(Default)]
pub(super) struct TiedMemo {
    whole: Option<(Arc<Whole>, Arc<Groups>)>,
    ties: HashMap<(Vec<usize>, bool), Arc<Vec<Tie>>>,
}

impl Basis {
    /// Exact rank of `eqs` over Q via fraction-free Bareiss elimination (`Exact::together`).
    /// Returns `None` if any balance coefficient is non-finite.
    pub(super) fn exact_rank(eqs: &[Balance], n: usize) -> Option<usize> {
        if eqs.iter().any(|e| e.row.iter().any(|x| !x.is_finite())) {
            return None;
        }
        let mut leads: Vec<(usize, Vec<BigInt>)> = Vec::new();
        for eq in eqs {
            let mut row = Exact::together(&eq.row).0;
            let mut before = BigInt::from(1u8);
            for (j, lead) in &leads {
                let (p, q) = (&lead[*j], row[*j].clone());
                for (x, y) in row.iter_mut().zip(lead) {
                    *x = (p * &*x - &q * y) / &before;
                }
                before = p.clone();
            }
            if let Some(j) = (0..n).filter(|&l| row[l] != BigInt::ZERO).max_by(|&x, &y| row[x].magnitude().cmp(row[y].magnitude())) {
                leads.push((j, row));
            }
        }
        Some(leads.len())
    }

    #[cfg(test)]
    pub(crate) fn carries(&self, dneed: &[f64], moved: &Moved) -> bool {
        self.carries_slices(dneed, &moved.dx, &moved.off)
    }

    pub(crate) fn carries_slices(&self, dneed: &[f64], moved_dx: &[f64], moved_off: &[f64]) -> bool {
        let m = dneed.len();
        let mut need_s = Scratch::<f64, 16>::new(0.0);
        let need = need_s.slice(m, 0.0);
        for (e, &y) in dneed.iter().enumerate() {
            let v = if y == 0.0 { 0.0 } else { self.over(e, y) };
            if !v.is_finite() {
                return false;
            }
            need[e] = v;
        }
        if !moved_dx.iter().chain(self.rows.iter().flatten()).all(|x| x.is_finite()) {
            return false;
        }
        let mut formed_s = Scratch::<f64, 16>::new(0.0);
        let formed = formed_s.slice(m, 0.0);
        self.formed_into(need, formed);
        let over = |x: f64, two: f64| x / two;
        let mut all: Vec<(f64, f64)> = Vec::new();
        let met = (0..self.a.len()).all(|e| {
            let mut top = need[e].abs().max(formed[e]);
            for (&a, &x) in self.a[e].iter().zip(moved_dx.iter()) {
                if a != 0.0 {
                    top = top.max((a * x).abs());
                }
            }
            if top == 0.0 {
                return true;
            }
            let two = two_under(top);
            let mut size = 0.0;
            let mut iv = I::point(0.0);
            for (&a, &x) in self.a[e].iter().zip(moved_dx.iter()) {
                if a != 0.0 {
                    let ox = over(x, two);
                    size += (a * ox).abs();
                    iv = add_o(iv, mul_o(I::point(a), I::point(ox)));
                }
            }
            let oneed = over(need[e], two);
            iv = sub_o(iv, I::point(oneed));
            let within = add_up(FLOAT * size, over(formed[e], two));
            if !within.is_finite() {
                return false;
            }
            if iv.lo.is_finite() && iv.hi.is_finite() {
                if mag(iv) <= within {
                    return true;
                }
                if iv.lo > within || iv.hi < -within {
                    return false;
                }
            }
            all.clear();
            for (&a, &x) in self.a[e].iter().zip(moved_dx.iter()) {
                if a != 0.0 {
                    all.push((a, over(x, two)));
                }
            }
            all.push((-1.0, oneed));
            let left = sum_of_products(&all).abs();
            left.is_finite() && left <= within
        });
        if !met {
            return false;
        }
        if self.no_ties {
            return true;
        }
        let most = |l: usize| {
            let m = add_up(moved_dx[l].abs(), moved_off[l]);
            if m.is_nan() { f64::INFINITY } else { m }
        };
        let (whole, groups) = self.whole();
        proportional_agree(&groups, dneed)
            && self.ties(need, &whole, &mut |(tie, reads)| {
                let terms: Vec<Exact> = tie.iter().map(|(e, y)| y * &Exact::of(dneed[*e])).collect();
                let (asked, size) = (terms.iter().cloned().sum::<Exact>().abs(), terms.iter().map(Exact::abs).sum::<Exact>());
                // What the tie still reads of the lines (none, where it is exact), times the most each moves.
                let read: Exact = reads.iter().map(|(l, r)| &r.abs() * &Exact::of(most(*l))).sum();
                read.is_whole() && asked.at_most(&(&(&Exact::of(FLOAT) * &size) + &read))
            })
    }

    /// The balances as whole numbers over a power of two each (`Exact::together`; every row finite), and their
    /// proportional groups (`proportional`).
    fn whole(&self) -> (Arc<Whole>, Arc<Groups>) {
        let mut memo = self.tied_memo.lock().unwrap();
        memo.whole
            .get_or_insert_with(|| {
                let whole: Whole = self.rows.iter().map(|row| Exact::together(row)).collect();
                let groups = proportional(&whole);
                (Arc::new(whole), Arc::new(groups))
            })
            .clone()
    }

    /// The ways the balances are tied, as a change of their needs `need` (each over its balance's size) is held to them:
    /// each a sum of the balances as written, each times its part of the tie, that reads no line (what it still reads
    /// of a line is its `reads`). Each is handed to `held` as it is found, and whether all were held is the answer: the
    /// first that is not ends it. The balances are taken in turn, the one asked for least first.
    pub(super) fn ties(&self, need: &[f64], whole: &[(Vec<BigInt>, i64)], held: &mut dyn FnMut(&Tie) -> bool) -> bool {
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        order.sort_by(|&x, &y| need[x].abs().total_cmp(&need[y].abs()));
        let mut rough = false;
        let within = self.tied(&order, whole, true, &mut |tie| {
            rough |= !tie.1.is_empty();
            held(tie)
        });
        within && (!rough || self.tied(&order, whole, false, held))
    }

    /// The balances `whole` (each as whole numbers over a power of two, and that power) tied in `order`, a coefficient
    /// within rounding of none read as none where `rounding`, and only one that is none where not.
    fn tied(&self, order: &[usize], whole: &[(Vec<BigInt>, i64)], rounding: bool, held: &mut dyn FnMut(&Tie) -> bool) -> bool {
        let key = (order.to_vec(), rounding);
        let found = self.tied_memo.lock().unwrap().ties.get(&key).cloned();
        let ties = found.unwrap_or_else(|| {
            let ties = Arc::new(self.ties_in(order, whole, rounding));
            self.tied_memo.lock().unwrap().ties.insert(key, ties.clone());
            ties
        });
        ties.iter().all(held)
    }

    /// Every tie of the balances `whole` taken in `order` (see `tied`), in the order found.
    fn ties_in(&self, order: &[usize], whole: &[(Vec<BigInt>, i64)], rounding: bool) -> Vec<Tie> {
        let n = self.sigma.len();
        let mut leads: Vec<(usize, usize, Vec<BigInt>)> = Vec::new();
        let mut out = Vec::new();
        for &e in order {
            // Only the leads and this balance can enter its tie. Earlier leads have implicit zeros in the later slots.
            let mut row = whole[e].0.clone();
            row.resize(n + leads.len(), BigInt::ZERO);
            row.push(BigInt::from(1u8));
            let mut before = BigInt::from(1u8);
            for (j, _, lead) in &leads {
                let (p, q) = (&lead[*j], row[*j].clone());
                for (i, x) in row.iter_mut().enumerate() {
                    let mut next = p * &*x;
                    if let Some(y) = lead.get(i) {
                        next -= &q * y;
                    }
                    *x = next / &before;
                }
                before = p.clone();
            }
            let parts = || leads.iter().map(|(_, k, _)| *k).chain(std::iter::once(e)).zip(&row[n..]);
            let terms = |l: usize| parts().map(|(k, y)| (y * &whole[k].0[l]).magnitude().clone()).sum::<BigUint>();
            let none = |l: usize| if rounding { row[l].magnitude() << 46u32 <= terms(l) } else { row[l] == BigInt::ZERO };
            match (0..n).filter(|&l| !none(l)).max_by(|&x, &y| row[x].magnitude().cmp(row[y].magnitude())) {
                Some(j) => leads.push((j, e, row)),
                None => {
                    let tie = parts().filter(|(_, y)| **y != BigInt::ZERO).map(|(k, y)| (k, Exact::Whole(y.clone(), -whole[k].1))).collect();
                    let reads = row[..n].iter().enumerate().filter(|(_, x)| **x != BigInt::ZERO).map(|(l, x)| (l, Exact::Whole(x.clone(), 0))).collect();
                    out.push((tie, reads));
                }
            }
        }
        out
    }
}

/// Proportional balances read one common value (`proportional_agree`), of the balances as whole numbers.
#[cfg(test)]
pub(super) fn proportional_needs_agree(whole: &[(Vec<BigInt>, i64)], needs: &[f64]) -> bool {
    proportional_agree(&proportional(whole), needs)
}

/// Each balance's proportional group (its coefficients over their greatest common divisor, signed as its first), whether
/// its first coefficient is negative, and that divisor over its power of two: what `proportional_agree` reads of the
/// balances, which turns on them alone (none for a balance of no coefficients).
fn proportional(whole: &[(Vec<BigInt>, i64)]) -> Vec<Option<(usize, bool, Exact)>> {
    let mut groups = HashMap::<Vec<BigInt>, usize>::new();
    whole
        .iter()
        .map(|(row, exponent)| {
            let first = row.iter().find(|x| **x != BigInt::ZERO)?;
            let gcd = row.iter().fold(BigUint::ZERO, |mut gcd, x| {
                let mut rem = x.magnitude().clone();
                while rem != BigUint::ZERO {
                    let next = &gcd % &rem;
                    (gcd, rem) = (rem, next);
                }
                gcd
            });
            let scale = BigInt::from_biguint(first.sign(), gcd);
            let direction = row.iter().map(|x| x / &scale).collect();
            let fresh = groups.len();
            let group = *groups.entry(direction).or_insert(fresh);
            Some((group, first.sign() == Sign::Minus, Exact::Whole(scale, *exponent).abs()))
        })
        .collect()
}

/// Whether the needs of each proportional group (`proportional`) agree: each allows [need - FLOAT |need|, need + FLOAT
/// |need|] over its divisor, and every pair agrees exactly when these intervals share a point. Their intersection is kept
/// even for rows already spanned by other leads.
fn proportional_agree(groups: &[Option<(usize, bool, Exact)>], needs: &[f64]) -> bool {
    type Ratio = (Exact, Exact); // numerator and positive denominator
    let le = |(a, b): &Ratio, (c, d): &Ratio| (a * d).at_most(&(c * b));
    let mut ranges: Vec<Option<(Ratio, Ratio)>> = vec![None; groups.len()];
    let tol = Exact::of(FLOAT);
    for (row, &need) in groups.iter().zip(needs) {
        let Some((group, negated, denominator)) = row else { continue };
        let need = Exact::of(if *negated { -need } else { need });
        let radius = &tol * &need.abs();
        let (low, high) = ((&need - &radius, denominator.clone()), (&need + &radius, denominator.clone()));
        match &mut ranges[*group] {
            None => ranges[*group] = Some((low, high)),
            Some((lower, upper)) => {
                if !le(&low, upper) || !le(lower, &high) {
                    return false;
                }
                if le(lower, &low) {
                    *lower = low;
                }
                if le(&high, upper) {
                    *upper = high;
                }
            }
        }
    }
    true
}
