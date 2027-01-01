//! Print time from what a part's geometry says: a slow shell, faster infill, and a cost per layer.
//!
//! The constants are fitted to `ink print slice` (everyday intent, 0.4 mm nozzle, 0.2 mm layers, no
//! supports) over 23 slices of 18 parts, each on its thinnest axis: thin shells, Voron Trident brackets, plates and
//! solid blocks. Against those slices the model is off by 8% on average (worst -14% / +25%) on a Prusa
//! MINI and 7% (worst -24% / +24%) on a Bambu X1 and a Prusa MK4S.

/// Seconds each layer costs beyond laying plastic: the layer change, seams, retractions and travel.
pub const LAYER_OVERHEAD_S: f64 = 3.5;

/// A printer's average flow (mm³/s) laying the shell (walls and skins) and the sparse infill,
/// acceleration included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrinterClass {
    pub name: &'static str,
    pub shell_flow_mm3_s: f64,
    pub infill_flow_mm3_s: f64,
}

impl PrinterClass {
    /// The slowest printer the slicer drives. The BOM quotes this one, so a plan is not caught short.
    pub const PRUSA_MINI: Self = Self { name: "Prusa MINI", shell_flow_mm3_s: 5.8, infill_flow_mm3_s: 8.0 };
    /// Printers with several times the MINI's acceleration and twice its flow.
    pub const FAST: Self = Self { name: "Bambu X1 or Prusa MK4S", shell_flow_mm3_s: 11.5, infill_flow_mm3_s: 17.0 };

    /// Minutes to print `shell_mm3` of walls and skins and `infill_mm3` of sparse infill in `layers`
    /// layers. No layer is quicker than its material needs to cool. Heating, homing, purging and
    /// supports are not counted. `None` when an amount is negative or not finite: no time follows from it.
    pub fn minutes(self, shell_mm3: f64, infill_mm3: f64, layers: f64, material: &str) -> Option<f64> {
        if ![shell_mm3, infill_mm3, layers].iter().all(|x| x.is_finite() && *x >= 0.0) {
            return None;
        }
        let printing_s = shell_mm3 / self.shell_flow_mm3_s + infill_mm3 / self.infill_flow_mm3_s + LAYER_OVERHEAD_S * layers;
        Some(printing_s.max(min_layer_s(material) * layers) / 60.0).filter(|m| m.is_finite())
    }
}

/// The shortest time (s) the slicer allows a layer of `material`, so it cools before the next.
pub fn min_layer_s(material: &str) -> f64 {
    let lower = material.to_ascii_lowercase();
    if ["abs", "asa", "hips"].iter().any(|m| lower.contains(m)) {
        10.0
    } else if lower.contains("petg") {
        8.0
    } else {
        6.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_that_are_not_real_have_no_print_time() {
        let time = |shell, infill, layers| PrinterClass::PRUSA_MINI.minutes(shell, infill, layers, "pla");
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            assert_eq!([time(bad, 0.0, 1.0), time(0.0, bad, 1.0), time(100.0, 0.0, bad)], [None; 3], "{bad}");
        }
        assert_eq!(time(f64::MAX, f64::MAX, f64::MAX), None, "an overflow is no time either");
        assert_eq!((time(0.0, 0.0, 0.0), time(0.0, 0.0, 1.0)), (Some(0.0), Some(0.1)));
    }
}
