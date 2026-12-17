use super::closure::{Closure, ComponentClosure, Mat};
use super::solve::{Lift, Moved, Slopes, tension_slopes, tensions_in, undetermined, undetermined_reason, weights};
use super::{Balance, Basis, Line, Scratch};
use ink_core::interval::{I, add_o, add_up, div_o, mag, mul_o, sub_o};
use std::collections::HashMap;

/// The balances and lines split into the independent connected components their sharing of lines ties them in:
/// two balances share a component when they read a line in common, and a line joins the component of the
/// balances that read it (one no balance reads is its own singleton). The coefficient matrix is block-diagonal
/// across these components, so SVD, the rational ties, the free sets and the solve's own rounding all
/// decompose block by block. A huge line in one component cannot grow another's rounding, and one component's
/// refusal (slack, dead or indeterminate) leaves the others' tensions and reactions as they would be alone.
pub(crate) struct Blocks {
    pub(crate) components: Vec<Component>,
    /// A line's component index. Lines no balance reads get their own singleton component (its basis is empty
    /// and `tensions` surfaces "nothing fixes" for them).
    line_of: Vec<usize>,
    pub(crate) n_lines: usize,
}

pub(crate) struct Component {
    /// Global balance indices in this component, in ascending order.
    pub(crate) balances: Vec<usize>,
    /// Global line indices in this component, in ascending order.
    pub(crate) lines: Vec<usize>,
    /// Local equations (physical balances followed by any declared load-sharing compatibility rows).
    eqs: Vec<Balance>,
    /// Declared load-sharing compatibility rows (`need = 0`, `noise = 0`) appended after `balances`.
    compat: Vec<Balance>,
    pub(crate) basis: Basis,
}

/// Lines no balance reads: each one is refused on its own ("nothing fixes" in `tensions`). Kept out of the
/// components' bases so the SVD never sees an all-zero column; `tensions` surfaces them as a refusal of
/// their component alone (a singleton of just that line).
///
/// A balance's `rate` (derivative of its coefficients over t) joins the balance and line too, so an
/// evaluation whose values alone would split a block that one step later couples through its rate is kept
/// in one component. `line_groups` (a coupling's lines) are unioned outright: a multi-line coupling (a 2-axis
/// pin, a shaft coupling) is refused and solved atomically.
fn partition(eqs: &[Balance], n: usize, line_groups: &[Vec<usize>]) -> (Vec<Vec<usize>>, Vec<Vec<usize>>, Vec<usize>) {
    let total = eqs.len() + n;
    let mut parent: Vec<usize> = (0..total).collect();
    fn find(parent: &mut [usize], mut k: usize) -> usize {
        while parent[k] != k {
            parent[k] = parent[parent[k]];
            k = parent[k];
        }
        k
    }
    let join = |parent: &mut Vec<usize>, a: usize, b: usize| {
        let (ra, rb) = (find(parent, a), find(parent, b));
        if ra != rb {
            parent[ra] = rb;
        }
    };
    for (e, eq) in eqs.iter().enumerate() {
        let has_rate = eq.rate.len() == eq.row.len();
        let mut first = None;
        for l in 0..eq.row.len().min(n) {
            if eq.row[l] != 0.0 || (has_rate && eq.rate[l] != 0.0) {
                match first {
                    None => first = Some(l),
                    Some(f) => join(&mut parent, eqs.len() + f, eqs.len() + l),
                }
            }
        }
        if let Some(f) = first {
            join(&mut parent, e, eqs.len() + f);
        }
    }
    for group in line_groups {
        let mut it = group.iter().filter(|&&l| l < n);
        if let Some(&first) = it.next() {
            for &l in it {
                join(&mut parent, eqs.len() + first, eqs.len() + l);
            }
        }
    }
    let mut root_to_block: HashMap<usize, usize> = HashMap::new();
    let mut block_balances: Vec<Vec<usize>> = Vec::new();
    let mut block_lines: Vec<Vec<usize>> = Vec::new();
    let mut line_of = vec![usize::MAX; n];
    let block_of = |map: &mut HashMap<usize, usize>, bals: &mut Vec<Vec<usize>>, lines: &mut Vec<Vec<usize>>, r: usize| -> usize {
        *map.entry(r).or_insert_with(|| {
            bals.push(Vec::new());
            lines.push(Vec::new());
            bals.len() - 1
        })
    };
    for e in 0..eqs.len() {
        let b = block_of(&mut root_to_block, &mut block_balances, &mut block_lines, find(&mut parent, e));
        block_balances[b].push(e);
    }
    for l in 0..n {
        let b = block_of(&mut root_to_block, &mut block_balances, &mut block_lines, find(&mut parent, eqs.len() + l));
        block_lines[b].push(l);
        line_of[l] = b;
    }
    (block_balances, block_lines, line_of)
}

impl Blocks {
    #[cfg(test)]
    pub(crate) fn of(eqs: &[Balance], n_lines: usize) -> Blocks {
        Self::of_grouped(eqs, n_lines, &[])
    }

    /// Like `of` but with extra line groups to be unioned into one component (typically a coupling's
    /// own lines, so a multi-line coupling is solved and refused atomically: see `partition`).
    #[cfg(test)]
    pub(crate) fn of_grouped(eqs: &[Balance], n_lines: usize, line_groups: &[Vec<usize>]) -> Blocks {
        Self::of_grouped_shared(eqs, n_lines, line_groups, &[])
    }

    /// Like `of_grouped`, additionally applying declared `(share WEIGHT)` compatibility equations on
    /// indeterminate load-sharing directions when every line participating in those directions declares
    /// a positive weight.
    pub(crate) fn of_grouped_shared(eqs: &[Balance], n_lines: usize, line_groups: &[Vec<usize>], shares: &[Option<f64>]) -> Blocks {
        let n = n_lines;
        let (block_balances, block_lines, line_of) = partition(eqs, n, line_groups);
        let components = block_balances
            .into_iter()
            .zip(block_lines)
            .map(|(balances, lines)| {
                let mut eqs_c: Vec<Balance> = balances.iter().map(|&e| restrict_eq(&eqs[e], &lines)).collect();
                let basis0 = Basis::of(&eqs_c, lines.len());
                let shares_c: Vec<Option<f64>> = lines.iter().map(|&gl| shares.get(gl).copied().flatten()).collect();
                let groups_c: Vec<Vec<usize>> = line_groups
                    .iter()
                    .filter_map(|g| {
                        let local: Vec<usize> = g.iter().filter_map(|gl| lines.binary_search(gl).ok()).collect();
                        (!local.is_empty()).then_some(local)
                    })
                    .collect();
                let compat = share_compat(&eqs_c, &basis0, lines.len(), &groups_c, &shares_c);
                let basis = if compat.is_empty() {
                    basis0
                } else {
                    eqs_c.extend(compat.iter().cloned());
                    Basis::of(&eqs_c, lines.len())
                };
                Component { balances, lines, eqs: eqs_c, compat, basis }
            })
            .collect();
        Blocks { components, line_of, n_lines: n }
    }

    /// Each balance's rounding moves each line's tension by, over every component (zero across components). The
    /// passed `eqs` carry each balance's current `noise`: friction during a loaded solve raises a balance's noise,
    /// and the solve is read against those raised values rather than the stored ones.
    pub(crate) fn noise(&self, eqs: &[Balance]) -> Vec<f64> {
        let mut out = vec![0.0; self.n_lines];
        for comp in &self.components {
            let eqs_c: Vec<Balance> = comp.balances.iter().map(|&b| restrict_eq(&eqs[b], &comp.lines)).chain(comp.compat.iter().cloned()).collect();
            let per = comp.basis.noise(&eqs_c);
            for (il, &gl) in comp.lines.iter().enumerate() {
                out[gl] = per[il];
            }
        }
        out
    }

    /// The rounding of forming a sum of the lines' least-norm tensions times `coef`: dispatched to the
    /// component holding `coef`'s lines. A `coef` spanning more than one component (impossible for the sites
    /// a coupling builds — each belongs to one train) would be summed component by component.
    pub(crate) fn sum_rounding(&self, need: &[f64], coef: &[(usize, f64)]) -> f64 {
        let mut by_comp: Vec<Vec<(usize, f64)>> = vec![Vec::new(); self.components.len()];
        for &(l, c) in coef.iter().filter(|x| x.1 != 0.0) {
            let comp = &self.components[self.line_of[l]];
            if comp.eqs.is_empty() {
                continue;
            }
            let Ok(il) = comp.lines.binary_search(&l) else { continue };
            by_comp[self.line_of[l]].push((il, c));
        }
        let mut sum = 0.0;
        for (b, local) in by_comp.iter().enumerate() {
            if local.is_empty() {
                continue;
            }
            let comp = &self.components[b];
            let need_c: Vec<f64> = comp.balances.iter().map(|&e| need[e]).chain(std::iter::repeat_n(0.0, comp.compat.len())).collect();
            sum = add_up(sum, comp.basis.sum_rounding(&need_c, local));
        }
        sum
    }

    /// Whether a change of the balances' needs is one the lines can carry: every component touched by the
    /// change must carry its slice. A component the change does not touch (its balances are all 0 in
    /// `dneed`) is not asked: a refused component elsewhere cannot poison a perturbation it does not reach.
    pub(crate) fn carries(&self, dneed: &[f64], moved: &Moved) -> bool {
        let mut dn_s = Scratch::<f64, 16>::new(0.0);
        let mut dx_s = Scratch::<f64, 16>::new(0.0);
        let mut off_s = Scratch::<f64, 16>::new(0.0);
        for comp in &self.components {
            if comp.balances.is_empty() || !comp.balances.iter().any(|&e| dneed[e] != 0.0) {
                continue;
            }
            let dn_c = dn_s.zeroed(comp.balances.len() + comp.compat.len(), 0.0);
            for (i, &e) in comp.balances.iter().enumerate() {
                dn_c[i] = dneed[e];
            }
            let dx_c = dx_s.slice(comp.lines.len(), 0.0);
            let off_c = off_s.slice(comp.lines.len(), 0.0);
            for (i, &l) in comp.lines.iter().enumerate() {
                dx_c[i] = moved.dx[l];
                off_c[i] = moved.off[l];
            }
            if !comp.basis.carries_slices(dn_c, dx_c, off_c) {
                return false;
            }
        }
        true
    }

    /// The loop's closure, one `ComponentClosure` per component: each has its component-local rows, free directions
    /// and kept count, so a step check can hold each component to KEPT of its own largest singular value and no two
    /// independent blocks shift each other's rank cutoffs.
    pub(crate) fn closure(&self, eqs: &[Balance], lines: &[Line], t: f64) -> Closure {
        let mut components: Vec<ComponentClosure> = self
            .components
            .iter()
            .map(|comp| {
                let rows: Mat = comp.balances.iter().map(|&b| comp.lines.iter().map(|&l| eqs[b].row[l]).collect()).collect();
                let rates: Mat = comp
                    .balances
                    .iter()
                    .map(|&b| if eqs[b].rate.len() == eqs[b].row.len() { comp.lines.iter().map(|&l| eqs[b].rate[l]).collect() } else { vec![0.0; comp.lines.len()] })
                    .collect();
                let reach: Vec<f64> = comp.balances.iter().map(|&b| eqs[b].reach).collect();
                let linked: Vec<bool> = comp.balances.iter().map(|&b| eqs[b].linked).collect();
                let links: Vec<bool> = comp.lines.iter().map(|&l| lines[l].link).collect();
                let free: Mat = comp.basis.null.clone();
                // A singleton component with no balances is left free outright: nothing fixes any of its link lines'
                // forces. Otherwise consult the component's own basis per line.
                let fixed = if comp.eqs.is_empty() { !links.iter().any(|&b| b) } else { (0..comp.lines.len()).all(|il| !(links[il] && comp.basis.is_loose(il))) };
                ComponentClosure { balances: comp.balances.clone(), lines: comp.lines.clone(), rows, rates, reach, kept: comp.basis.kept(), links, linked, free, fixed }
            })
            .collect();
        // Canonical order by (balances, lines) so two closures with the same component membership
        // zip up aligned by component identity, not by basis-build order.
        components.sort_by(|a, b| a.balances.cmp(&b.balances).then_with(|| a.lines.cmp(&b.lines)));
        Closure::new(t, components)
    }

    /// A line's component index.
    pub(crate) fn component_of_line(&self, l: usize) -> usize {
        self.line_of[l]
    }

    // Moves and slopes must describe the same free sets in the same order. An
    // uninstalled component has neither, even when its geometry fixes the ratio.
    fn installed<'a>(&'a self, lines: &'a [Line]) -> impl Iterator<Item = &'a Component> {
        self.components.iter().filter(|c| !c.eqs.is_empty() && c.lines.iter().all(|&l| lines[l].t0.is_some()))
    }

    pub(crate) fn components(&self) -> usize {
        self.components.len()
    }
}

/// Per-component result of `tensions_blocks`: for each component the solver touched, its global line indices and
/// (on failure) why it was refused. On success the lines' tensions/modes/scale in that component sit at those
/// positions in the global output; on failure they are marked as refused (noise at infinity, tensions at 0).
pub(crate) struct ComponentOutcome {
    pub(crate) lines: Vec<usize>,
    pub(crate) refused: Option<String>,
    /// Refused only for how its lines in parallel share a tension every one-way line can take (`pull_together`).
    pub(crate) shared: bool,
}

/// The tensions of every component solved one by one and reassembled over the global line space: an
/// independent component's values are its own, as if solved alone, and a refused component's lines are
/// marked refused (tension 0, scale infinite) without touching the others.
pub(crate) struct BlockTensions {
    pub(crate) x: Vec<f64>,
    pub(crate) modes: Vec<Option<usize>>,
    pub(crate) scale: Vec<f64>,
    pub(crate) outcomes: Vec<ComponentOutcome>,
}

pub(crate) fn tensions_blocks(blocks: &Blocks, eqs: &[Balance], lines: &[Line], line: &dyn Fn(usize) -> String) -> BlockTensions {
    let mut x = vec![0.0; blocks.n_lines];
    let mut modes = vec![None; blocks.n_lines];
    let mut scale = vec![0.0; blocks.n_lines];
    let mut outcomes: Vec<ComponentOutcome> = Vec::with_capacity(blocks.components.len());
    let mut mode_offset = 0usize;
    for comp in &blocks.components {
        let read_c: Vec<Line> = comp.lines.iter().map(|&l| lines[l]).collect();
        let eqs_c: Vec<Balance> = comp.balances.iter().map(|&b| restrict_eq(&eqs[b], &comp.lines)).chain(comp.compat.iter().cloned()).collect();
        let name_c = |il: usize| line(comp.lines[il]);
        let mut shared = false;
        match tensions_in(&comp.basis, &eqs_c, &read_c, &name_c, &mut shared) {
            Ok((t_c, modes_c, scale_c)) => {
                let kept_modes = modes_c.iter().filter_map(|m| *m).max().map_or(0, |k| k + 1);
                for (il, &gl) in comp.lines.iter().enumerate() {
                    x[gl] = t_c[il];
                    modes[gl] = modes_c[il].map(|k| k + mode_offset);
                    scale[gl] = scale_c[il];
                }
                mode_offset += kept_modes;
                outcomes.push(ComponentOutcome { lines: comp.lines.clone(), refused: None, shared: false });
            }
            Err(why) => {
                for &gl in &comp.lines {
                    scale[gl] = f64::INFINITY;
                }
                outcomes.push(ComponentOutcome { lines: comp.lines.clone(), refused: Some(why), shared });
            }
        }
    }
    BlockTensions { x, modes, scale, outcomes }
}

fn restrict_eq(eq: &Balance, lines: &[usize]) -> Balance {
    let rate = if eq.rate.len() == eq.row.len() { lines.iter().map(|&l| eq.rate[l]).collect() } else { Vec::new() };
    Balance { joint: eq.joint.clone(), row: lines.iter().map(|&l| eq.row[l]).collect(), need: eq.need, noise: eq.noise, reach: eq.reach, rate, linked: eq.linked }
}

/// Twice-iterated modified Gram-Schmidt projection of `v` orthogonal to `basis`.
fn project_out(basis: &[Vec<f64>], v: &mut [f64]) {
    for _ in 0..2 {
        for b in basis {
            let d: f64 = b.iter().zip(v.iter()).map(|(x, y)| x * y).sum();
            for (vi, bi) in v.iter_mut().zip(b) {
                *vi -= d * bi;
            }
        }
    }
}

/// Build zero-RHS compatibility equations `sum_l (s_l / w_l) * x_l = 0` for indeterminate load-sharing
/// directions `s` in `ker(A) \ominus P` (where `P` is the internal same-sign pretension subspace of each
/// multi-line coupling). Only activates when every line participating in `s` explicitly declares a
/// positive `(share WEIGHT)`: never guesses a share for couplings that declare none.
fn share_compat(eqs_c: &[Balance], basis0: &Basis, nl: usize, groups_c: &[Vec<usize>], shares_c: &[Option<f64>]) -> Vec<Balance> {
    if basis0.free == 0 || eqs_c.is_empty() || !shares_c.iter().any(Option::is_some) {
        return Vec::new();
    }
    let same_sign_mode = |ls: &[(usize, f64)]| !ls.is_empty() && ls.iter().all(|&(_, c)| c.signum() == ls[0].1.signum());
    if basis0.modes.len() == basis0.free && basis0.modes.iter().all(|ls| same_sign_mode(ls)) {
        return Vec::new();
    }
    let orthonorm_add = |basis: &mut Vec<Vec<f64>>, mut v: Vec<f64>| {
        project_out(basis, &mut v);
        let nrm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
        if nrm > 1e-9 {
            for x in &mut v {
                *x /= nrm;
            }
            basis.push(v);
        }
    };
    let mut pretend: Vec<Vec<f64>> = Vec::new();
    for g in groups_c {
        if g.len() < 2 {
            continue;
        }
        let sub_eqs: Vec<Balance> = eqs_c.iter().map(|eq| restrict_eq(eq, g)).filter(|eq| eq.row.iter().any(|&x| x != 0.0)).collect();
        if sub_eqs.is_empty() {
            continue;
        }
        let sub_basis = Basis::of(&sub_eqs, g.len());
        for v_g in &sub_basis.null {
            let mut nz = v_g.iter().copied().filter(|x| x.abs() > 1e-9);
            if let Some(first) = nz.next()
                && nz.all(|x| x.signum() == first.signum())
            {
                let mut full = vec![0.0; nl];
                for (&il, &x) in g.iter().zip(v_g) {
                    full[il] = x;
                }
                orthonorm_add(&mut pretend, full);
            }
        }
    }
    for ls in &basis0.modes {
        if same_sign_mode(ls) && ls.iter().all(|&(l, _)| shares_c[l].is_none()) {
            let mut full = vec![0.0; nl];
            for &(l, c) in ls {
                full[l] = c;
            }
            orthonorm_add(&mut pretend, full);
        }
    }
    let mut share_dirs: Vec<Vec<f64>> = Vec::new();
    for v in &basis0.null {
        let mut proj = v.clone();
        project_out(&pretend, &mut proj);
        orthonorm_add(&mut share_dirs, proj);
    }
    if share_dirs.is_empty() || !share_dirs.iter().all(|s| s.iter().enumerate().all(|(l, &c)| c.abs() <= 1e-9 || shares_c[l].is_some_and(|w| w > 0.0 && w.is_finite()))) {
        return Vec::new();
    }
    share_dirs
        .into_iter()
        .map(|s| {
            let mut row = vec![0.0; nl];
            for (l, &c) in s.iter().enumerate() {
                if c.abs() > 1e-9 {
                    row[l] = c / shares_c[l].unwrap();
                }
            }
            let nrm = row.iter().map(|x| x * x).sum::<f64>().sqrt();
            if nrm > 0.0 {
                for x in &mut row {
                    *x /= nrm;
                }
            }
            Balance { joint: "load-share".to_string(), row, need: 0.0, noise: 0.0, reach: 1.0, rate: Vec::new(), linked: false }
        })
        .collect()
}

struct ModePrep {
    held_or_zero_w: bool,
    w: Vec<f64>,
    den_lo: f64,
    lines_global: Vec<(usize, f64)>,
}

pub(super) struct CompMovePrep {
    modes: Vec<ModePrep>,
    has_spill: bool,
    rho: Vec<f64>,
    most_rho: f64,
    zero_safe: bool,
}

impl CompMovePrep {
    pub(super) fn of_basis(basis: &Basis, read_c: &[Line], map_line: impl Fn(usize) -> usize) -> Self {
        let max_or_inf = |a: f64, b: f64| if a.is_nan() || b.is_nan() { f64::INFINITY } else { a.max(b) };
        let has_spill = basis.has_spill();
        let modes: Vec<ModePrep> = basis
            .modes
            .iter()
            .enumerate()
            .map(|(k, ls)| {
                let sign = ls[0].1.signum();
                let held = ls.iter().any(|&(l, _)| read_c[l].held);
                let w = weights(ls, read_c);
                let held_or_zero_w = held || w.iter().all(|&wi| wi == 0.0);
                let den_lo = if held_or_zero_w { 0.0 } else { ls.iter().zip(&w).fold(I::point(0.0), |q, (&(_, c), &wi)| add_o(q, mul_o(I::point(wi), I::point(c * sign)))).lo };
                let spill_k = if has_spill { basis.spill[k].as_slice() } else { &[] };
                let lines_global = ls.iter().chain(spill_k).map(|&(il, c)| (map_line(il), c * sign)).collect();
                ModePrep { held_or_zero_w, w, den_lo, lines_global }
            })
            .collect();
        let (rho, most_rho) = if has_spill {
            let reached = |l: usize| basis.spill.iter().flatten().filter(|x| x.0 == l).fold(0.0, |z, x| add_up(z, x.1.abs()));
            let rho: Vec<f64> = basis.modes.iter().map(|ls| ls.iter().fold(0.0f64, |m, &(l, c)| max_or_inf(m, div_o(I::point(reached(l)), I::point(c.abs())).hi))).collect();
            let most_rho = rho.iter().fold(0.0f64, |m, &r| max_or_inf(m, r));
            (rho, most_rho)
        } else {
            (Vec::new(), 0.0)
        };
        CompMovePrep { modes, has_spill, rho, most_rho, zero_safe: false }
    }
}

/// Precomputed per-component tension-move metadata for one moment (`Blocks` + `lines`), avoiding
/// repeated mode-weight, spill-factor and untouched-component work across thousands of mass changes.
pub(crate) struct MovePlan {
    comps: Vec<CompMovePrep>,
    pub(crate) all_zero_safe: bool,
}

impl MovePlan {
    pub(crate) fn of(blocks: &Blocks, lines: &[Line]) -> MovePlan {
        let comps: Vec<CompMovePrep> = blocks
            .components
            .iter()
            .map(|comp| {
                if comp.eqs.is_empty() {
                    return CompMovePrep { modes: Vec::new(), has_spill: false, rho: Vec::new(), most_rho: 0.0, zero_safe: true };
                }
                let read_c: Vec<Line> = comp.lines.iter().map(|&l| lines[l]).collect();
                let mut prep = CompMovePrep::of_basis(&comp.basis, &read_c, |il| comp.lines[il]);
                let zeros = vec![0.0; comp.eqs.len()];
                let mut z_dx = vec![0.0; comp.lines.len()];
                let mut z_off = vec![0.0; comp.lines.len()];
                let mut z_lifts = Vec::new();
                tension_move_prepped_into(&comp.basis, &prep, &zeros, &mut z_dx, &mut z_off, &mut z_lifts);
                prep.zero_safe = z_dx.iter().all(|&x| x == 0.0) && z_off.iter().all(|&x| x == 0.0) && z_lifts.iter().all(|&(l, _)| l == 0.0);
                prep
            })
            .collect();
        let all_zero_safe = comps.iter().all(|c| c.zero_safe);
        MovePlan { comps, all_zero_safe }
    }

    pub(crate) fn tension_move(&self, blocks: &Blocks, dneed: &[f64]) -> Moved {
        let mut dx = vec![0.0; blocks.n_lines];
        let mut off = vec![0.0; blocks.n_lines];
        let mut lifts: Vec<(f64, Vec<(usize, f64)>)> = Vec::new();
        let mut dn_s = Scratch::<f64, 16>::new(0.0);
        let mut mdx_s = Scratch::<f64, 16>::new(0.0);
        let mut moff_s = Scratch::<f64, 16>::new(0.0);
        for (comp, prep) in blocks.components.iter().zip(&self.comps) {
            if comp.eqs.is_empty() || (prep.zero_safe && !comp.balances.iter().any(|&b| dneed[b] != 0.0)) {
                continue;
            }
            let dn_c = dn_s.zeroed(comp.balances.len() + comp.compat.len(), 0.0);
            for (i, &b) in comp.balances.iter().enumerate() {
                dn_c[i] = dneed[b];
            }
            let m_dx = mdx_s.slice(comp.lines.len(), 0.0);
            let m_off = moff_s.slice(comp.lines.len(), 0.0);
            tension_move_prepped_into(&comp.basis, prep, dn_c, m_dx, m_off, &mut lifts);
            for (il, &gl) in comp.lines.iter().enumerate() {
                dx[gl] = m_dx[il];
                off[gl] = m_off[il];
            }
        }
        Moved { dx, off, lifts }
    }
}

pub(super) fn tension_move_prepped_into(basis: &Basis, prep: &CompMovePrep, dneed: &[f64], dx: &mut [f64], off: &mut [f64], lifts_out: &mut Vec<(f64, Vec<(usize, f64)>)>) {
    basis.least_move_into(dneed, dx, off);
    for &(e, l, scale, slope) in &basis.independent {
        let response = mul_o(div_o(I::point(dneed[e]), scale), slope);
        off[l] = mag(sub_o(response, I::point(dx[l])));
    }
    let most = |l: usize| {
        let m = add_up(dx[l].abs(), off[l]);
        if m.is_nan() { f64::INFINITY } else { m }
    };
    let max_or_inf = |a: f64, b: f64| if a.is_nan() || b.is_nan() { f64::INFINITY } else { a.max(b) };
    let start_idx = lifts_out.len();
    let mut largest = 0.0f64;
    for (ls, mp) in basis.modes.iter().zip(&prep.modes) {
        let line_move = ls.iter().map(|&(l, c)| div_o(I::point(most(l)), I::point(c.abs())).hi).fold(0.0f64, max_or_inf);
        let lift = if mp.held_or_zero_w {
            line_move
        } else {
            let num = ls.iter().zip(&mp.w).fold(I::point(0.0), |p, (&(l, _), &wi)| {
                let d = I::new(sub_o(I::point(dx[l]), I::point(off[l])).lo, add_o(I::point(dx[l]), I::point(off[l])).hi);
                add_o(p, mul_o(I::point(wi), d))
            });
            let stretch = if mp.den_lo > 0.0 { div_o(I::point(mag(num)), I::point(mp.den_lo)).hi } else { f64::INFINITY };
            max_or_inf(line_move, stretch)
        };
        if prep.has_spill {
            largest = max_or_inf(largest, lift);
            lifts_out.push((lift, if lift != 0.0 || !prep.zero_safe { mp.lines_global.clone() } else { Vec::new() }));
        } else if lift != 0.0 || !prep.zero_safe {
            lifts_out.push((lift, mp.lines_global.clone()));
        }
    }
    if prep.has_spill {
        let all = if prep.most_rho < 0.5 { div_o(I::point(largest), sub_o(I::point(1.0), I::point(prep.most_rho))).hi } else { f64::INFINITY };
        for ((lift, ls), (&r, mp)) in lifts_out[start_idx..].iter_mut().zip(prep.rho.iter().zip(&prep.modes)) {
            if r > 0.0 {
                *lift = add_up(*lift, crate::model::times_up(r, all));
                if *lift != 0.0 && ls.is_empty() {
                    *ls = mp.lines_global.clone();
                }
            }
        }
        if prep.zero_safe {
            let mut keep = start_idx;
            for i in start_idx..lifts_out.len() {
                if lifts_out[i].0 != 0.0 {
                    if keep != i {
                        lifts_out.swap(keep, i);
                    }
                    keep += 1;
                }
            }
            lifts_out.truncate(keep);
        }
    }
}

/// `tension_move` over every component, reassembled over the global line space. A component the change
/// does not touch (its balances are all 0 in `dneed`) contributes zero to the global move; a component
/// the change cannot be carried through contributes INFINITY to `off` on its own lines.
pub(crate) fn tension_move_blocks(blocks: &Blocks, lines: &[Line], dneed: &[f64]) -> Moved {
    let mut dx = vec![0.0; blocks.n_lines];
    let mut off = vec![0.0; blocks.n_lines];
    let mut lifts: Vec<(f64, Vec<(usize, f64)>)> = Vec::new();
    let mut dn_s = Scratch::<f64, 16>::new(0.0);
    let mut mdx_s = Scratch::<f64, 16>::new(0.0);
    let mut moff_s = Scratch::<f64, 16>::new(0.0);
    for comp in blocks.installed(lines) {
        let dn_c = dn_s.zeroed(comp.balances.len() + comp.compat.len(), 0.0);
        for (i, &b) in comp.balances.iter().enumerate() {
            dn_c[i] = dneed[b];
        }
        let read_c: Vec<Line> = comp.lines.iter().map(|&l| lines[l]).collect();
        let prep = CompMovePrep::of_basis(&comp.basis, &read_c, |il| comp.lines[il]);
        let m_dx = mdx_s.slice(comp.lines.len(), 0.0);
        let m_off = moff_s.slice(comp.lines.len(), 0.0);
        tension_move_prepped_into(&comp.basis, &prep, dn_c, m_dx, m_off, &mut lifts);
        for (il, &gl) in comp.lines.iter().enumerate() {
            dx[gl] = m_dx[il];
            off[gl] = m_off[il];
        }
    }
    Moved { dx, off, lifts }
}

/// `tension_slopes` over every component, reassembled over the global line space. Each unit touches the
/// balances of at most one component (identity columns do), so its global slopes have nonzero entries
/// only in that component's lines.
pub(crate) fn tension_slopes_blocks(blocks: &Blocks, lines: &[Line], units: &[Vec<f64>]) -> Slopes {
    let nl = blocks.n_lines;
    let mut least: Vec<Vec<f64>> = units.iter().map(|_| vec![0.0; nl]).collect();
    let mut lifts: Vec<Lift> = Vec::new();
    for comp in blocks.installed(lines) {
        let read_c: Vec<Line> = comp.lines.iter().map(|&l| lines[l]).collect();
        let units_c: Vec<Vec<f64>> = units.iter().map(|u| comp.balances.iter().map(|&b| u[b]).chain(std::iter::repeat_n(0.0, comp.compat.len())).collect()).collect();
        let s_c = tension_slopes(&comp.basis, &comp.eqs, &read_c, &units_c);
        for (u, dst) in s_c.least.iter().zip(&mut least) {
            for (il, &gl) in comp.lines.iter().enumerate() {
                dst[gl] = u[il];
            }
        }
        for lift in s_c.lifts {
            let lines_g: Vec<(usize, f64)> = lift.lines.into_iter().map(|(il, c)| (comp.lines[il], c)).collect();
            lifts.push(Lift { lines: lines_g, candidates: lift.candidates, active: lift.active });
        }
    }
    Slopes { least, lifts }
}

/// Lines no balance fixes, in any component. Each component is asked on its own; results are concatenated. A
/// component with no balances (an isolated link line all balances read as zero, or a line no balance reads) has
/// every one of its link lines flagged as left free: nothing fixes its force.
pub(crate) fn undetermined_blocks(blocks: &Blocks, lines: &[Line], line: &dyn Fn(usize) -> String) -> Option<(Vec<usize>, String)> {
    let mut free_all: Vec<usize> = Vec::new();
    let mut reasons: Vec<String> = Vec::new();
    for comp in &blocks.components {
        if comp.eqs.is_empty() {
            let isolated_links: Vec<usize> = comp.lines.iter().copied().filter(|&l| lines[l].link).collect();
            if !isolated_links.is_empty() {
                reasons.push(undetermined_reason(&isolated_links, line));
                free_all.extend(isolated_links);
            }
            continue;
        }
        let read_c: Vec<Line> = comp.lines.iter().map(|&l| lines[l]).collect();
        let name_c = |il: usize| line(comp.lines[il]);
        if let Some((free, why)) = undetermined(&comp.basis, &read_c, &name_c) {
            free_all.extend(free.into_iter().map(|il| comp.lines[il]));
            reasons.push(why);
        }
    }
    (!free_all.is_empty()).then(|| (free_all, reasons.join("; ")))
}
