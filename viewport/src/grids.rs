#[derive(Clone, Debug)]
pub struct Grid {
    kernel: std::sync::Arc<ink_core::grid::GridData>,
    n: [u32; 3],
}

impl PartialEq for Grid {
    fn eq(&self, o: &Grid) -> bool {
        self.n == o.n
            && self.h().to_bits() == o.h().to_bits()
            && self.origin().map(f64::to_bits) == o.origin().map(f64::to_bits)
            && self.values().iter().map(|v| v.to_bits()).eq(o.values().iter().map(|v| v.to_bits()))
    }
}

pub const MOST_POINTS: u32 = (1 << 24) + 1;

impl Grid {
    pub fn new(origin: [f64; 3], h: f64, n: [u32; 3], values: Vec<f32>) -> Grid {
        Grid { kernel: std::sync::Arc::new(ink_core::grid::GridData::new(origin, h, n.map(|v| v as usize), values)), n }
    }

    pub fn origin(&self) -> [f64; 3] {
        self.kernel.origin()
    }

    pub fn h(&self) -> f64 {
        self.kernel.h()
    }

    pub fn values(&self) -> &[f32] {
        self.kernel.values()
    }

    pub fn component(&self, p: [f64; 3], mask: u32) -> f64 {
        self.kernel.component(p, mask as u8)
    }

    pub fn unsound(&self) -> Option<String> {
        let big = crate::compiled::IV_BIG as f64;
        if !(self.h().is_finite() && self.h() > 0.0) {
            return Some(format!("its spacing {} is not finite and positive", self.h()));
        }
        if !self.origin().iter().all(|o| o.is_finite() && o.abs() <= big) {
            return Some(format!("its origin {:?} is not finite within 1e18", self.origin()));
        }
        if let Some(n) = self.n.iter().find(|&&n| n > MOST_POINTS) {
            return Some(format!("an axis of {n} points (the shader indexes at most {MOST_POINTS} exactly)"));
        }
        if let Some(v) = self.values().iter().find(|v| !(v.is_finite() && (v.abs() as f64) <= big)) {
            return Some(format!("a sample {v} is not a finite single within 1e18"));
        }
        None
    }
}

pub const DESC: usize = 12;

pub fn words(grids: &[Grid], at: u32) -> Vec<u32> {
    let around = |x: f64| -> (f32, f32) {
        let v = x as f32;
        if (v as f64) == x {
            (v, v)
        } else if (v as f64) < x {
            (v, v.next_up())
        } else {
            (v.next_down(), v)
        }
    };
    let mut w = vec![0u32; DESC * grids.len()];
    for (k, g) in grids.iter().enumerate() {
        let start = at + w.len() as u32;
        let d = &mut w[DESC * k..DESC * (k + 1)];
        for a in 0..3 {
            let (lo, hi) = around(g.origin()[a]);
            d[a] = lo.to_bits();
            d[8 + a] = hi.to_bits();
            d[4 + a] = g.n[a];
        }
        let (hl, hh) = around(g.h());
        d[3] = if g.unsound().is_none() { hl.to_bits() } else { 0 };
        d[11] = hh.to_bits();
        d[7] = start;
        w.extend(g.values().iter().map(|v| v.to_bits()));
    }
    w
}

/// The length of `words(grids, _)`.
pub fn words_len(grids: &[Grid]) -> usize {
    grids.iter().map(|g| DESC + g.values().len()).sum()
}

pub fn wgsl(at: u32) -> String {
    format!("fn grids_at() -> u32 {{\n  return {at}u;\n}}\n{}", reading())
}

pub fn reading() -> String {
    format!("const GRID_DESC: u32 = {DESC}u;\n{WGSL}")
}
const WGSL: &str = include_str!("grids.wgsl");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_of_a_linear_field_is_that_field_and_its_slope() {
        let (o, h, n) = ([-1.0, 0.5, 2.0], 0.5, [4u32, 3, 5]);
        let f = |p: [f64; 3]| 1.0 + 2.0 * p[0] - 3.0 * p[1] + 0.5 * p[2];
        let mut values = vec![];
        for k in 0..n[2] {
            for j in 0..n[1] {
                for i in 0..n[0] {
                    values.push(f([o[0] + h * i as f64, o[1] + h * j as f64, o[2] + h * k as f64]) as f32);
                }
            }
        }
        let g = Grid::new(o, h, n, values);
        let p = [-0.3, 0.9, 3.1];
        assert!((g.component(p, 0) - f(p)).abs() < 1e-6);
        assert!((g.component(p, 1) - 2.0).abs() < 1e-6);
        assert!((g.component(p, 2) + 3.0).abs() < 1e-6);
        assert!((g.component(p, 4) - 0.5).abs() < 1e-6);
        assert!(g.component(p, 3).abs() < 1e-6);
        assert!((g.component([9.0, 0.9, 3.1], 0) - f([0.5, 0.9, 3.1])).abs() < 1e-6);
        let w = words(&[g.clone(), g.clone()], 100);
        assert_eq!(w.len(), 2 * DESC + 2 * 60);
        assert_eq!(words_len(&[g.clone(), g]), w.len());
        assert_eq!(f32::from_bits(w[0]), -1.0);
        assert_eq!(f32::from_bits(w[8]), -1.0);
        assert_eq!(f32::from_bits(w[3]), 0.5);
        assert_eq!(f32::from_bits(w[11]), 0.5);
        assert_eq!(w[7] as usize, 100 + 2 * DESC);
        assert_eq!(w[DESC + 7] as usize, 100 + 2 * DESC + 60);
    }
}
