use crate::occupancy::Classified;
use crate::surface::split_cells;
use crate::{Physics, Setup, SolveError};
use ink_kernel::memory::{available, system_available};

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Cells {
    pub full: f64,
    pub cut: f64,
    pub surface: f64,
}

impl Cells {
    pub(crate) fn of(cells: &[Classified], dims: [i64; 3]) -> Cells {
        let split = split_cells(cells, dims);
        let mut cut: Vec<[i64; 3]> = cells.iter().filter(|c| c.moments.is_some()).map(|c| c.idx).collect();
        let n = cut.len() as f64;
        cut.sort_unstable();
        cut.dedup();
        let level = |i: [i64; 3]| split.binary_search_by(|c| c.0.cmp(&i)).map_or(0, |k| split[k].1);
        let surface = cut.iter().map(|&i| 4f64.powi(i32::from(level(i)))).sum();
        Cells { full: cells.len() as f64 - n, cut: n, surface }
    }
}

/// Bytes per (full cell, cut cell, unit of surface) and for any solve at all, fitted to the peak
/// resident sets benchmarks/memory/run.py measured before streaming (67 studies on 16 threads).
fn per_cell(s: &Setup) -> ([f64; 3], f64) {
    match (s.physics, s.modes > 0, s.transient.is_some()) {
        (Physics::Elastic { .. }, true, _) => MODES,
        (Physics::Elastic { .. }, false, _) => ELASTIC,
        (Physics::Heat, _, true) => TRANSIENT,
        (Physics::Heat, _, false) => HEAT,
    }
}

const ELASTIC: ([f64; 3], f64) = ([6100.0, 0.0, 25000.0], 130e6);
const MODES: ([f64; 3], f64) = ([1700.0, 0.0, 15000.0], 300e6);
const HEAT: ([f64; 3], f64) = ([1800.0, 0.0, 11700.0], 120e6);
const TRANSIENT: ([f64; 3], f64) = ([2300.0, 2100.0, 3900.0], 45e6);
const PER_MODE: f64 = 500.0;

pub(crate) fn needed(s: &Setup, c: Cells) -> f64 {
    let ([f, k, a], any) = per_cell(s);
    // Keep the full cut-cell allowance. Extra surface from local splits now
    // costs the retained reads and their ordering scratch. The 1 mm gyroid
    // has 12.78M reads per 745k surface units, about 17 reads each.
    let extra = if c.surface > c.cut && crate::solve::streams_refined_surface(s) { c.surface - c.cut } else { 0.0 };
    any + f * c.full + k * c.cut + a * (c.surface - extra) + 4000.0 * extra + PER_MODE * s.modes as f64 * (c.full + c.cut)
}

/// The fitted estimate can be as low as 0.31 of peak RSS. Use the same headroom as
/// solves_at_once, but never rely on swap or on INK_MEMORY (an advisory override).
/// Sample once per grid so earlier grids retained by the document count against the
/// next one, and this grid's own partial allocations aren't charged twice.
pub(crate) struct Budget {
    limit: f64,
    index: f64,
    /// What each batch needed, in order. A later load can change the surface allowance.
    pub(crate) batches: std::sync::Mutex<Vec<(Cells, usize)>>,
}

impl Budget {
    const SHARE: f64 = 0.3;

    pub(crate) fn parallelism(need: f64) -> usize {
        let limit = Self::new(0).limit;
        available().map_or(1, |have| (limit.min(Self::SHARE * have) / need.max(1.0)) as usize).max(1)
    }

    pub(crate) fn new(total: i64) -> Self {
        // Use the standard verification envelope where the OS doesn't expose available RAM.
        let ram = system_available(false).unwrap_or(16.0 * 1024.0_f64.powi(3));
        Self::within(ram, total)
    }

    fn within(ram: f64, total: i64) -> Self {
        Self { limit: Self::SHARE * ram, index: total as f64 * size_of::<u32>() as f64, batches: Default::default() }
    }

    /// Estimate the occupied cells before a finer comparison grid starts. A
    /// previous volume avoids charging a thin shell for the air in its bounds.
    pub(crate) fn refinement(&self, s: &Setup, volume: f64) -> Result<(), SolveError> {
        // The previous grid is specific to this run, not part of the sampling history.
        self.check_batch(s, Cells { full: volume / s.h.powi(3), cut: 0.0, surface: 0.0 }, 0)
    }

    pub(crate) fn check(&self, s: &Setup, cells: Cells) -> Result<(), SolveError> {
        self.meshing(s, cells, 0)
    }

    /// A field whose interval cannot exclude air may need many boundary
    /// walks even if few cells have material. Bound the working set too.
    pub(crate) fn meshing(&self, s: &Setup, cells: Cells, scratch: usize) -> Result<(), SolveError> {
        self.check_batch(s, cells, scratch)?;
        self.batches.lock().unwrap().push((cells, scratch));
        Ok(())
    }

    pub(crate) fn check_batch(&self, s: &Setup, cells: Cells, scratch: usize) -> Result<(), SolveError> {
        self.check_bytes(s, needed(s, cells).max(scratch as f64), (cells.full + cells.cut) * s.physics.ndof() as f64)
    }

    /// Actual explicit element matrices (including supports and laminates) and the
    /// four PCG scratch vectors can exceed the fit on a fragmented mesh.
    pub(crate) fn assembly(&self, s: &Setup, nodes: usize, matrices: usize) -> Result<(), SolveError> {
        let d = s.physics.ndof() as f64;
        let dofs = nodes as f64 * d;
        let entries = matrices as f64 * (8.0 * d).powi(2) + 4.0 * dofs;
        self.check_bytes(s, entries * size_of::<f64>() as f64, dofs)
    }

    fn check_bytes(&self, s: &Setup, bytes: f64, dofs: f64) -> Result<(), SolveError> {
        let need = bytes + self.index;
        if need > self.limit {
            return Err(SolveError::Budget(format!(
                "refinement memory budget exceeded at {} mm (about {dofs:.0} DOFs, {} estimated, {} budget). Use a larger cell size or a smaller study",
                s.h,
                size(need),
                size(self.limit)
            )));
        }
        Ok(())
    }
}

fn size(b: f64) -> String {
    if b < 1024.0 {
        return format!("{b:.0} bytes");
    }
    let (v, unit) = match b {
        b if b >= 1024.0 * 1024.0 * 1024.0 => (b / (1024.0 * 1024.0 * 1024.0), "GB"),
        b if b >= 1024.0 * 1024.0 => (b / (1024.0 * 1024.0), "MB"),
        b => (b / 1024.0, "kB"),
    };
    let places = 1usize.saturating_sub(v.log10().floor() as usize);
    format!("{v:.places$} {unit}")
}

pub(crate) fn warn(s: &Setup, h: f64, c: Cells, said: bool) -> bool {
    if said {
        return true;
    }
    let need = needed(s, c);
    let Some(have) = available().filter(|&have| need > have) else { return false };
    let mm = format!("{h:.6}");
    eprintln!(
        "ink: a solve on cells of {} mm ({:.0} cells) needs about {} of memory, {} available; it may run out of memory (the estimate is rough: 0.3 to 1.5 times what solves take)",
        mm.trim_end_matches('0').trim_end_matches('.'),
        c.full + c.cut,
        size(need),
        size(have)
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_sheet_refinement_and_explicit_matrices_are_budgeted_before_allocation() {
        let (mut s, _) = crate::cache_validation_tests::Bar::BORED.setup();
        let volume = 60.0 * 30.0 * 1.6;
        let budget = Budget::within(10.0 * 1024.0_f64.powi(3), 0);
        s.h = 0.2;
        budget.refinement(&s, volume).unwrap();
        s.h = 0.1;
        let refusal = budget.refinement(&s, volume).unwrap_err();
        assert!(matches!(refusal, SolveError::Budget(_)));
        assert!(refusal.to_string().contains("0.1 mm"), "{refusal}");
        // 24 × 24 doubles per independent elastic matrix, even on a mesh
        // whose full cells would normally share a single matrix.
        assert!(matches!(budget.assembly(&s, 1_000_000, 1_000_000), Err(SolveError::Budget(_))));
    }

    #[test]
    fn sizes_are_told_in_two_figures() {
        assert_eq!(size(378.4 * 1024.0 * 1024.0), "378 MB");
        assert_eq!(size(1.034 * 1024.0 * 1024.0 * 1024.0), "1.0 GB");
        assert_eq!(size(16.24 * 1024.0 * 1024.0 * 1024.0), "16 GB");
    }
}
