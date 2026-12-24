use crate::occupancy::Classified;
use crate::surface::split_cells;
use crate::{Physics, Setup, SolveError};

#[derive(Clone, Copy, Debug)]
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

fn available() -> Option<f64> {
    if let Ok(v) = std::env::var("INK_MEMORY") {
        match bytes(&v) {
            Some(b) => return Some(b),
            None => eprintln!("ink: INK_MEMORY '{v}' is not a size (bytes, or a number with K, M or G: 8G, 512MB); it is not used"),
        }
    }
    system_available(true)
}

fn system_available(with_swap: bool) -> Option<f64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = |key: &str| meminfo.lines().find_map(|l| l.strip_prefix(key)).and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<f64>().ok()).map(|k| k * 1024.0);
    let swap = if with_swap { kb("SwapFree:").unwrap_or(0.0) } else { 0.0 };
    let mut least = kb("MemAvailable:")? + swap;
    // cgroup v2: "0::/path"; each group from it up to the root may cap it.
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    if let Some(path) = cgroup.lines().find_map(|l| l.strip_prefix("0::")) {
        let mut dir = std::path::PathBuf::from("/sys/fs/cgroup").join(path.trim_start_matches('/'));
        loop {
            let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok().map(|s| s.trim().to_string());
            let num = |f: &str| read(f).and_then(|v| v.parse::<f64>().ok());
            if let Some(max) = num("memory.max") {
                let anon = read("memory.stat").and_then(|st| st.lines().find_map(|l| l.strip_prefix("anon ")).and_then(|v| v.trim().parse::<f64>().ok()));
                let held = anon.or_else(|| num("memory.current")).unwrap_or(0.0);
                // "max" does not parse: swap is not capped here.
                let swap_left = num("memory.swap.max").map_or(swap, |m| (m - num("memory.swap.current").unwrap_or(0.0)).clamp(0.0, swap));
                least = least.min((max - held).max(0.0) + swap_left);
            }
            if !dir.pop() || !dir.starts_with("/sys/fs/cgroup") {
                break;
            }
        }
    }
    Some(least)
}

/// The fitted estimate can be as low as 0.31 of peak RSS. Use the same headroom as
/// solves_at_once, but never rely on swap or on INK_MEMORY (an advisory override).
/// Sample once per grid so earlier grids retained by the document count against the
/// next one, and this grid's own partial allocations aren't charged twice.
pub(crate) struct Budget {
    limit: f64,
    index: f64,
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
        Self { limit: Self::SHARE * ram, index: total as f64 * size_of::<u32>() as f64 }
    }

    /// Estimate the occupied cells before a finer comparison grid starts. A
    /// previous volume avoids charging a thin shell for the air in its bounds.
    pub(crate) fn refinement(&self, s: &Setup, volume: f64) -> Result<(), SolveError> {
        self.check(s, Cells { full: volume / s.h.powi(3), cut: 0.0, surface: 0.0 })
    }

    pub(crate) fn check(&self, s: &Setup, cells: Cells) -> Result<(), SolveError> {
        self.meshing(s, cells, 0)
    }

    /// A field whose interval cannot exclude air may need many boundary
    /// walks even if few cells have material. Bound the working set too.
    pub(crate) fn meshing(&self, s: &Setup, cells: Cells, scratch: usize) -> Result<(), SolveError> {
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

fn bytes(v: &str) -> Option<f64> {
    let t = v.trim().to_ascii_uppercase();
    let t = t.strip_suffix("IB").or_else(|| t.strip_suffix('B')).unwrap_or(&t).trim_end();
    let (num, scale) = match t.chars().last()? {
        'K' => (&t[..t.len() - 1], 1024.0),
        'M' => (&t[..t.len() - 1], 1024.0 * 1024.0),
        'G' => (&t[..t.len() - 1], 1024.0 * 1024.0 * 1024.0),
        'T' => (&t[..t.len() - 1], 1024.0f64.powi(4)),
        _ => (t, 1.0),
    };
    num.trim().parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).map(|x| x * scale)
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
    fn sizes_read_as_written() {
        let g = 1024.0 * 1024.0 * 1024.0;
        for (v, b) in [("123", 123.0), ("4G", 4.0 * g), ("8GB", 8.0 * g), ("8 GiB", 8.0 * g), ("1.5M", 1.5 * 1024.0 * 1024.0), ("512mb", 512.0 * 1024.0 * 1024.0)] {
            assert_eq!(bytes(v), Some(b), "{v}");
        }
        for v in ["x", "8GX", "", "-1G"] {
            assert_eq!(bytes(v), None, "{v}");
        }
        assert_eq!(size(378.4 * 1024.0 * 1024.0), "378 MB");
        assert_eq!(size(1.034 * 1024.0 * 1024.0 * 1024.0), "1.0 GB");
        assert_eq!(size(16.24 * 1024.0 * 1024.0 * 1024.0), "16 GB");
    }
}
