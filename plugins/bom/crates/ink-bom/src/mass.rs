//! Keep the integrator's estimate and interval together until the final conversion to grams.

use crate::types::MassEstimate;
use ink::interval::{I, add_o, div_o, mul_o};

/// Keep the usual hundredths of a gram, retaining a significant digit for lighter parts.
pub(crate) fn round_grams(g: f64) -> f64 {
    let scale = if g > 0.0 && g < 0.01 { 10.0_f64.powf(-g.log10().floor()) } else { 100.0 };
    let rounded = if scale.is_finite() { (g * scale).round() / scale } else { g };
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// Expand at both ends so every value in the integration range survives display rounding.
pub(crate) fn range_grams(range: I) -> [f64; 2] {
    let cents = mul_o(range, I::point(100.0));
    let lo = cents.lo.floor() / 100.0;
    let hi = cents.hi.ceil() / 100.0;
    [if lo == 0.0 { 0.0 } else { lo }, if hi == 0.0 { 0.0 } else { hi }]
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Measure {
    pub value: f64,
    range: I,
    target: Option<f64>,
    sampled: bool,
    unsettled: bool,
}

impl Measure {
    pub fn stated(value: f64) -> Self {
        Self { value, range: I::point(value), target: None, sampled: false, unsettled: false }
    }

    pub fn volume_cm3(m: &ink::query::Measured, accuracy: f64) -> Self {
        // A sampled pass stops on agreement between grids. Its spread isn't an error
        // bound. lo/hi still hold the interval search's result, including on cache hits.
        Self {
            value: m.sums[0] / 1000.0,
            range: div_o(I::new(m.lo[0].max(0.0), m.hi[0]), I::point(1000.0)),
            target: Some(accuracy),
            sampled: m.sampled.is_some(),
            unsettled: !m.settled,
        }
    }

    pub fn grams(m: &ink::query::Measured, accuracy: f64) -> Self {
        Self { value: m.sums[0], range: I::new(m.lo[0].max(0.0), m.hi[0]), target: Some(accuracy), sampled: m.sampled.is_some(), unsettled: !m.settled }
    }

    pub fn scaled(self, factor: f64) -> Self {
        Self { value: self.value * factor, range: mul_o(self.range, I::point(factor)), ..self }
    }

    pub fn plus(self, other: Self) -> Self {
        Self {
            value: self.value + other.value,
            range: add_o(self.range, other.range),
            target: self.target.or(other.target),
            sampled: self.sampled || other.sampled,
            unsettled: self.unsettled || other.unsettled,
        }
    }

    /// The line total can mix stated masses with volumes measured at the same target.
    /// A stock line's cuts have no common unit.
    pub fn estimate(self, units: Option<usize>) -> Option<MassEstimate> {
        let mut estimate = self.before_total_rounding(units)?;
        estimate.total_range_g = range_grams(self.range);
        Some(estimate)
    }

    pub fn before_total_rounding(self, units: Option<usize>) -> Option<MassEstimate> {
        Some(MassEstimate {
            unit_range_g: units.map(|n| range_grams(div_o(self.range, I::point(n as f64)))),
            total_range_g: [self.range.lo, self.range.hi],
            volume_accuracy_target: self.target?,
            sampled: self.sampled,
            unsettled: self.unsettled,
        })
    }
}

#[test]
fn sampled_agreement_is_not_a_bound_on_the_mass() {
    let m = ink::query::Measured {
        sums: vec![1000.0],
        lo: vec![750.0],
        hi: vec![1500.0],
        sampled: Some(0.001),
        settled: true,
        why: None,
        about: [0.0; 3],
        res: 1.0,
        boxes: 1,
        moved: vec![1.0],
    };
    let mass = Measure::volume_cm3(&m, 0.05).scaled(2.0).plus(Measure::stated(1.0));
    let estimate = mass.estimate(Some(2)).unwrap();
    assert!(estimate.sampled && !estimate.unsettled);
    assert_eq!(estimate.unit_range_g, Some([1.25, 2.0]));
    assert_eq!(estimate.total_range_g, [2.5, 4.0]);
    assert!(mass.estimate(None).unwrap().unit_range_g.is_none());
}

#[test]
fn round_grams_and_range_never_emit_negative_zero() {
    let z = round_grams(-0.0);
    assert_eq!(z, 0.0);
    assert!(z.is_sign_positive(), "expected +0.0, got {z:?}");
    let [lo, hi] = range_grams(I::point(-0.0));
    assert!(lo == 0.0 && lo.is_sign_positive(), "expected +0.0 lo, got {lo:?}");
    assert!(hi == 0.0 && hi.is_sign_positive(), "expected +0.0 hi, got {hi:?}");
}
