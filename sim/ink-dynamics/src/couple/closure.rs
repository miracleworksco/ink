use super::basis::{length, svd, unit};
use super::{DEAD, KEPT, LOOSE};
use crate::exact::{Exact, sum_of_products};
use ink_core::interval::{I, add_o, add_up, div_o, hull, mag, mul_o, sqrt_up, sub_o};
use num_bigint::BigInt;

/// A loop's closure at one evaluation: the balances' coefficients of the lines' forces (`rows`), each balance in its
/// own units, their reaches and rates over t, how many directions of force they fix (`kept`), and what they leave free
/// (`free`, each direction over the lines: a belt's pretension beside the loop). The closure keeps its rank while the
/// `kept`-th of its singular values stays off 0: where that one falls to nothing, the balances stop fixing a link's force
/// (a dead point). And it keeps each link's force while what it leaves free stays clear of the links.
#[derive(Clone, Default)]
pub struct Closure {
    t: f64,
    pub(super) components: Vec<ComponentClosure>,
}

#[derive(Clone, Default)]
pub(super) struct ComponentClosure {
    /// The balances in this component (global indices, sorted). Compared between two evaluations
    /// to require exact component-membership equality: two components with the same `(rows, cols)`
    /// shape but different balances or lines may still have moved independently, so a shape-only
    /// pairing can miss a rank-1 midpoint fold between unrelated blocks.
    pub(super) balances: Vec<usize>,
    /// The lines in this component (global indices, sorted).
    pub(super) lines: Vec<usize>,
    pub(super) rows: Mat,
    pub(super) rates: Mat,
    pub(super) reach: Vec<f64>,
    pub(super) kept: usize,
    pub(super) links: Vec<bool>,
    /// The balances a link acts on (`Balance::linked`).
    pub(super) linked: Vec<bool>,
    pub(super) free: Mat,
    /// Whether the balances fix every link's force here (`Basis::is_loose`).
    pub(super) fixed: bool,
}

pub(super) type Mat = Vec<Vec<f64>>;
type Bounds = Vec<Vec<I>>;

impl Closure {
    pub(super) fn new(t: f64, components: Vec<ComponentClosure>) -> Self {
        Self { t, components }
    }

    #[cfg(test)]
    pub(super) fn from_single(t: f64, comp: ComponentClosure) -> Self {
        Self { t, components: vec![comp] }
    }

    /// How many directions of the lines' forces the balances fix, summed across components.
    #[cfg(test)]
    pub(crate) fn kept_total(&self) -> usize {
        self.components.iter().map(|c| c.kept).sum()
    }

    /// Whether every link's force is fixed across every component here.
    #[cfg(test)]
    pub(crate) fn is_fixed(&self) -> bool {
        self.components.iter().all(|c| c.fixed)
    }

    /// The free directions from each component, extended with zeros over the lines of the other components, in
    /// component order. For single-component test closures this is just that component's local free directions.
    #[cfg(test)]
    pub(crate) fn free_vectors(&self) -> Vec<Vec<f64>> {
        let total: usize = self.components.iter().map(|c| c.rows.first().map_or(0, Vec::len)).sum();
        let mut offset = 0usize;
        let mut out = Vec::new();
        for comp in &self.components {
            let width = comp.rows.first().map_or(0, Vec::len);
            for v in &comp.free {
                let mut padded = vec![0.0; total];
                for (i, &x) in v.iter().enumerate() {
                    padded[offset + i] = x;
                }
                out.push(padded);
            }
            offset += width;
        }
        out
    }

    /// Whether the closure may have lost its rank, or a link its force, on the way from this one to `next`. Checked
    /// per component: each component's rank cutoff stays its own (KEPT of its own largest singular value), so a
    /// large block cannot grow the threshold a small block is held to and no two independent blocks shift each
    /// other's rank cutoffs.
    pub(crate) fn may_fold_before(&self, next: &Closure) -> bool {
        // Pair components by exact membership (balance and line global indices), not by position.
        // Two components with the same block shape but different members have moved independently
        // and comparing them position-by-position would miss a midpoint rank-1 fold between
        // unrelated blocks.
        if self.components.len() != next.components.len() || self.components.iter().zip(&next.components).any(|(a, b)| a.balances != b.balances || a.lines != b.lines) {
            return true;
        }
        self.components.iter().zip(&next.components).any(|(a, b)| a.may_fold_before(b, self.t, next.t))
    }
}

impl ComponentClosure {
    /// Whether this component's closure may have lost its rank, or one of its links its force, on the way from this
    /// one to `next`.
    ///
    /// Between two evaluations the closure is read as the cubic their values and their rates over t fix (Hermite's), using
    /// the larger reach at the two ends for each balance's dead-point threshold. The curve lies in its control points'
    /// hull and is held throughout to what a moment asks before reading a link's force (`keeps_rank`): that no balance
    /// a link acts on reads its lines through under DEAD of its reach (a dead point), and that the balances, each over
    /// its own size, fix as many directions as at the ends, each through more than KEPT of what they fix best. A piece
    /// of the curve that cannot be shown to is halved and asked again, and one whose pieces run out may have folded.
    fn may_fold_before(&self, next: &ComponentClosure, t_self: f64, t_next: f64) -> bool {
        let linked = |c: &ComponentClosure| c.links.iter().any(|l| *l);
        if !linked(self) && !linked(next) {
            return false;
        }
        let shape = |c: &ComponentClosure| (c.rows.len(), c.rows.first().map_or(0, Vec::len));
        let alike = shape(self) == shape(next) && self.kept == next.kept && self.links == next.links && self.linked == next.linked;
        if !alike || self.kept == 0 || !(self.fixed && next.fixed) {
            return true;
        }
        let dt = &Exact::of(t_next) - &Exact::of(t_self);
        let mut ctrl: [Bounds; 4] = std::array::from_fn(|_| Vec::with_capacity(self.rows.len()));
        let mut dead = Vec::with_capacity(self.rows.len());
        let (zero, three, backward) = (Exact::zero(), Exact::of(3.0), -&dt);
        for e in 0..self.rows.len() {
            // Three times each Hermite control is dyadic, including when dt/3 would round to zero.
            let controls = [(self, &zero), (self, &dt), (next, &backward), (next, &zero)]
                .map(|(c, by)| c.rows[e].iter().zip(&c.rates[e]).map(|(&x, &dx)| &(&three * &Exact::of(x)) + &(by * &Exact::of(dx))).collect::<Vec<_>>());
            if !controls.iter().flatten().all(Exact::is_whole) {
                return true;
            }
            // One binary scale for the entire row, even if a tangent is outside the float range.
            let exponent = controls
                .iter()
                .flatten()
                .filter_map(|x| match x {
                    Exact::Whole(m, e) if m.bits() > 0 => Some(e + m.bits() as i64 - 1),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            let scale = Exact::Whole(BigInt::from(1), exponent);
            let denominator = &three * &scale;
            for (point, row) in ctrl.iter_mut().zip(controls) {
                point.push(row.iter().map(|x| quotient_bounds(x, &denominator)).collect());
            }
            let reach = self.reach[e].max(next.reach[e]);
            // A floating lower bound exceeds the exact threshold iff it exceeds its downward rounding.
            dead.push((self.linked[e] && reach > 0.0).then(|| quotient_bounds(&(&Exact::of(DEAD) * &Exact::of(reach)), &scale).lo));
        }
        let Some(turn) = self.clear(&ctrl) else { return true };
        let (from, to) = (units(&self.rows), units(&next.rows));
        !(apart(&from, &to) < held(&from, self.kept) + held(&to, self.kept)) || !keeps_rank(&ctrl, &dead, self.kept, turn, &mut 256)
    }

    /// How far from losing rank the curve of `ctrl`, each balance over its own size, must stay for what is free at this
    /// end, V, to stay clear of every link along it: nothing where no balance reads V on the way, and none where no
    /// distance shows it.
    fn clear(&self, ctrl: &[Bounds; 4]) -> Option<f64> {
        let dot = |p: &[f64], q: &[f64]| sum_of_products(&p.iter().copied().zip(q.iter().copied()).collect::<Vec<_>>());
        let mut read = 0.0f64;
        for e in 0..self.rows.len() {
            let rows = ctrl.each_ref().map(|c| &c[e]);
            let reads: Vec<f64> = self.free.iter().map(|v| rows.iter().map(|r| mag(dot_bounds(r, v))).fold(0.0, f64::max)).collect();
            if reads.iter().all(|r| *r == 0.0) {
                continue;
            }
            // The balance's size anywhere on the curve is at least its least part along one direction, the ends' mean.
            let mean: Vec<f64> = rows[0].iter().zip(rows[3]).map(|(a, b)| a.mid() + b.mid()).collect();
            let least = rows.iter().map(|r| dot_bounds(r, &mean).lo).fold(f64::INFINITY, f64::min) / length(&mean);
            if !(least > 0.0) {
                return None;
            }
            // Each reading over that size, then squared.
            read += reads.iter().map(|r| (r / least).powi(2)).sum::<f64>();
        }
        if read == 0.0 {
            return Some(0.0);
        }
        let n = self.free.len();
        let skew = (0..n).flat_map(|i| (0..n).map(move |j| (i, j))).map(|(i, j)| (dot(&self.free[i], &self.free[j]) - f64::from(u8::from(i == j))).powi(2)).sum::<f64>().sqrt();
        let share = (0..self.links.len()).filter(|&l| self.links[l]).map(|l| self.free.iter().map(|v| v[l] * v[l]).sum::<f64>().sqrt()).fold(0.0, f64::max);
        let room = (LOOSE * (1.0 - skew).sqrt() - share) / (1.0 + LOOSE);
        let floor = 2.0 * read.sqrt() / room;
        (room > 0.0 && floor.is_finite()).then_some(floor)
    }
}

/// Adjacent floats enclosing an exact quotient with positive denominator, coincident when it is representable.
fn quotient_bounds(x: &Exact, denominator: &Exact) -> I {
    let q = x.over(denominator);
    let product = &Exact::of(q) * denominator;
    I::new(if product.at_most(x) { q } else { q.next_down() }, if x.at_most(&product) { q } else { q.next_up() })
}

fn dot_bounds(row: &[I], v: &[f64]) -> I {
    // Choose each endpoint by the sign of its weight. Sum whole so cancelling terms stay cancelled.
    let upper = |sign: f64| {
        let sum: Exact = row
            .iter()
            .zip(v)
            .map(|(x, y)| {
                let weight = sign * y;
                &Exact::of(if weight < 0.0 { x.lo } else { x.hi }) * &Exact::of(weight)
            })
            .sum();
        let rounded = sum.float();
        if sum.at_most(&Exact::of(rounded)) { rounded } else { rounded.next_up() }
    };
    I::new(-upper(-1.0), upper(1.0))
}

fn squared_length(components: impl Iterator<Item = f64>) -> I {
    components.fold(I::point(0.0), |sum, x| add_o(sum, mul_o(I::point(x), I::point(x))))
}

/// Each balance of a matrix over its own size.
fn units(m: &Mat) -> Mat {
    m.iter().map(|row| unit(row)).collect()
}

/// A matrix's singular values, the largest first.
fn values(m: &Mat) -> Vec<f64> {
    let mut sigma = svd(m, m.first().map_or(0, Vec::len)).0;
    sigma.sort_by(|a, b| b.total_cmp(a));
    sigma
}

/// The `kept`-th largest of a matrix's singular values: how far it stands from having fewer.
pub(super) fn held(m: &Mat, kept: usize) -> f64 {
    values(m).get(kept.wrapping_sub(1)).copied().unwrap_or(0.0)
}

fn apart(p: &Mat, q: &Mat) -> f64 {
    p.iter().flatten().zip(q.iter().flatten()).map(|(x, y)| (x - y) * (x - y)).sum::<f64>().sqrt()
}

fn interval_dot(a: &[I], b: &[I]) -> I {
    a.iter().zip(b).fold(I::point(0.0), |sum, (&x, &y)| add_o(sum, mul_o(x, y)))
}

/// Diagonal bounds on the quadratic form of a Gram matrix G. Each off-diagonal term
/// 2 G_ij y_i y_j is bounded in magnitude by |G_ij| (y_i² + y_j²).
fn gram_bounds(columns: &[Vec<I>]) -> Vec<I> {
    let mut radius = vec![0.0; columns.len()];
    for (i, a) in columns.iter().enumerate() {
        for (j, b) in columns[..i].iter().enumerate() {
            let cross = mag(interval_dot(a, b));
            radius[i] = add_up(radius[i], cross);
            radius[j] = add_up(radius[j], cross);
        }
    }
    columns.iter().zip(radius).map(|(a, r)| add_o(interval_dot(a, a), I::new(-r, r))).collect()
}

/// Enclose the singular values from the kept-th to the largest of the exactly row-normalized reference A.
/// Jacobi only chooses coordinates V. In those coordinates the squared gain is ||AVy||² / ||Vy||².
fn reference_singular_bounds(reference: &Mat, kept: usize) -> Option<I> {
    let a: Bounds = reference
        .iter()
        .map(|row| {
            let scale = row.iter().map(|x| x.abs()).fold(0.0, f64::max);
            if scale == 0.0 {
                return vec![I::point(0.0); row.len()];
            }
            let scaled: Vec<_> = row.iter().map(|&x| div_o(I::point(x), I::point(scale))).collect();
            let squares = interval_dot(&scaled, &scaled);
            let norm = I::new(squares.lo.sqrt().next_down(), sqrt_up(squares.hi));
            scaled.iter().map(|&x| div_o(x, norm)).collect()
        })
        .collect();
    let mid: Mat = a.iter().map(|row| row.iter().map(I::mid).collect()).collect();
    let n = mid.first()?.len();
    let (_, v, _) = svd(&mid, n);
    let columns: Vec<Vec<I>> = (0..n).map(|k| v.iter().map(|row| I::point(row[k])).collect()).collect();
    let metric = gram_bounds(&columns).into_iter().reduce(hull)?;
    if !(metric.lo > 0.0 && metric.is_finite()) {
        return None;
    }
    let projected: Bounds = columns.iter().map(|v| a.iter().map(|row| interval_dot(row, v)).collect()).collect();
    let mut gains = gram_bounds(&projected);
    gains.sort_by(|a, b| b.lo.total_cmp(&a.lo));
    // On the span of the first kept columns of V in this order, the numerator is at least
    // the kept-th lower bound times ||y||². The largest upper bound holds on the whole space.
    let lower = gains.get(kept.checked_sub(1)?)?.lo.max(0.0);
    let upper = gains.iter().map(|g| g.hi).fold(0.0, f64::max);
    let ratio = div_o(I::new(lower, upper), metric);
    Some(I::new(ratio.lo.max(0.0).sqrt().next_down(), sqrt_up(ratio.hi)))
}

/// Whether a moment anywhere on the cubic of these row-scaled control points keeps the closure as
/// it is kept at its ends, in at most `left` more halvings (de Casteljau's): each linked balance reading its lines
/// through more than its scaled dead-point threshold, and the balances, each over its own size, fixing their `kept`-th direction
/// through more than KEPT of what they fix best (what a moment keeps a direction past, `Basis::of`) and more than `turn`.
fn keeps_rank(ctrl: &[Bounds; 4], dead: &[Option<f64>], kept: usize, turn: f64, left: &mut usize) -> bool {
    // From one end: whether the closure is kept there, and whether that shows it kept all along the piece.
    let from = |end: usize| -> (bool, bool) {
        let reference: Mat = ctrl[end].iter().map(|r| r.iter().map(I::mid).collect()).collect();
        let Some(sigma) = reference_singular_bounds(&reference, kept) else { return (false, false) };
        let (least, most) = (I::point(sigma.lo), I::point(sigma.hi.max(1.0)));
        let (mut here, mut along, mut moved) = (least.lo > mul_o(I::point(KEPT), most).hi.max(turn), true, 0.0f64);
        for (e, row) in reference.iter().enumerate() {
            if let Some(threshold) = dead[e] {
                let clears = |x: I| x.lo > threshold || x.hi < -threshold;
                here &= ctrl[end][e].iter().copied().any(clears);
                along &= (0..row.len()).any(|l| clears(ctrl.iter().map(|c| c[e][l]).reduce(hull).unwrap()));
            }
            // Each control box, including this end's, can differ from the reference used by the SVD.
            let spread = ctrl.iter().map(|c| sqrt_up(squared_length(c[e].iter().zip(row).map(|(&x, &y)| mag(sub_o(x, I::point(y))))).hi)).fold(0.0, f64::max);
            if spread > 0.0 {
                let norm = squared_length(row.iter().copied()).lo.sqrt().next_down();
                let share = I::point(if norm > 0.0 { div_o(I::point(spread), I::point(norm)).hi } else { f64::INFINITY });
                if share.hi >= 1.0 {
                    along = false;
                    continue;
                }
                moved = add_up(moved, div_o(mul_o(share, share), sub_o(I::point(1.0), share)).hi);
            }
        }
        let moved = I::point(sqrt_up(moved));
        (here, here && along && sub_o(least, moved).lo > mul_o(I::point(KEPT), add_o(most, moved)).hi.max(turn))
    };
    let ((here, along), (there, back)) = (from(0), from(3));
    if !(here && there) {
        return false;
    }
    if along || back {
        return true;
    }
    if *left == 0 {
        return false;
    }
    *left -= 1;
    let average = |x, y| if x == y { x } else { mul_o(I::point(0.5), add_o(x, y)) };
    let mid = |p: &Bounds, q: &Bounds| -> Bounds { p.iter().zip(q).map(|(r, s)| r.iter().zip(s).map(|(&x, &y)| average(x, y)).collect()).collect() };
    let (a, b, c) = (mid(&ctrl[0], &ctrl[1]), mid(&ctrl[1], &ctrl[2]), mid(&ctrl[2], &ctrl[3]));
    let (ab, bc) = (mid(&a, &b), mid(&b, &c));
    let middle = mid(&ab, &bc);
    keeps_rank(&[ctrl[0].clone(), a, ab, middle.clone()], dead, kept, turn, left) && keeps_rank(&[middle, bc, c, ctrl[3].clone()], dead, kept, turn, left)
}
