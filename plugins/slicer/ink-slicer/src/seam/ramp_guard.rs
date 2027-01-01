//! [`ScarfRampGuard`]: lets a planar verifier accept scarf ramps without loosening its
//! monotonic-Z and layer-count checks anywhere else.

/// Tracks `; SCARF_UP` .. `; SCARF_BODY` ramps for a verifier that otherwise requires every
/// depositing move to sit at a monotonically rising layer Z.
///
/// A scarf ramp dips the nozzle below the layer it is printing and climbs back. Inside a ramp
/// opened at nozzle height `top`, every motion must stay strictly above the previous layer's
/// print Z (so the nozzle never presses into the layer below) and at or below `top`, and the
/// depositing moves must never descend. The verifier books ramp moves at `top`, so outside the
/// ramps its monotonic-Z and layer-count checks stay exactly as strict as for plain G-code. A
/// ramp must close at `top` before the next ramp, layer or end of program; anything else is
/// counted in [`ScarfRampGuard::violations`].
#[derive(Clone, Debug, Default)]
pub(crate) struct ScarfRampGuard {
    /// Print Z of the current layer and of the layer before it, as booked from deposits.
    cur_layer_z: Option<f64>,
    prev_layer_z: f64,
    /// Open ramp: (top, floor, last depositing Z).
    ramp: Option<(f64, f64, f64)>,
    pub(crate) ramps: usize,
    pub(crate) violations: usize,
}

impl ScarfRampGuard {
    /// Feed a comment (without the leading `;`) with the nozzle's current Z.
    pub(crate) fn comment(&mut self, c: &str, cur_z: f64) {
        let c = c.trim();
        if c.starts_with("SCARF_UP") {
            if self.ramp.is_some() {
                self.violations += 1;
            }
            let floor = match self.cur_layer_z {
                Some(lz) if cur_z > lz + 1e-4 => lz,
                Some(_) => self.prev_layer_z,
                None => 0.0,
            };
            self.ramp = Some((cur_z, floor, f64::NEG_INFINITY));
            self.ramps += 1;
        } else if c.starts_with("SCARF_BODY") {
            match self.ramp.take() {
                Some((top, _, _)) if (cur_z - top).abs() <= 1e-4 => {}
                _ => self.violations += 1,
            }
        } else if c.starts_with("LAYER:") || c.starts_with("SCARF_") {
            // SCARF_DOWN / SCARF_END run at full layer height: no ramp may still be open.
            if self.ramp.take().is_some() {
                self.violations += 1;
            }
        }
    }

    /// Check any motion ending at `nz`; for a depositing move returns the Z to book it at
    /// (the ramp's top inside a ramp, `nz` otherwise).
    pub(crate) fn motion(&mut self, nz: f64, depositing: bool) -> f64 {
        let z = match &mut self.ramp {
            Some((top, floor, last)) => {
                if nz > *top + 1e-6 || nz <= *floor + 1e-6 || (depositing && nz < *last - 1e-9) {
                    self.violations += 1;
                }
                if depositing {
                    *last = nz;
                }
                *top
            }
            None => nz,
        };
        if depositing {
            match self.cur_layer_z {
                Some(lz) if z > lz + 1e-4 => {
                    self.prev_layer_z = lz;
                    self.cur_layer_z = Some(z);
                }
                None => self.cur_layer_z = Some(z),
                _ => {}
            }
        }
        z
    }

    /// Whether a ramp is open (its moves may dip below the layer).
    pub(crate) fn in_ramp(&self) -> bool {
        self.ramp.is_some()
    }

    /// Close the program: a ramp still open is a violation.
    pub(crate) fn finish(&mut self) {
        if self.ramp.take().is_some() {
            self.violations += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ScarfRampGuard;

    /// Layer 1 at Z 0.4 printed, layer 2 at Z 0.6 opens a ramp at the given start height.
    fn guard_on_layer_two() -> ScarfRampGuard {
        let mut g = ScarfRampGuard::default();
        assert_eq!(g.motion(0.2, true), 0.2);
        assert_eq!(g.motion(0.4, true), 0.4);
        g.comment("LAYER:2 Z:0.6000", 0.6);
        g.comment(" SCARF_UP L:10.0000", 0.6);
        g
    }

    #[test]
    fn ramps_book_at_layer_z_and_stay_strictly_above_the_layer_below() {
        let mut g = guard_on_layer_two();
        assert_eq!(g.motion(0.43, false), 0.6);
        for z in [0.45, 0.5, 0.55, 0.6] {
            assert_eq!(g.motion(z, true), 0.6, "ramp moves book at the layer's Z");
        }
        g.comment("SCARF_BODY", 0.6);
        assert_eq!(g.motion(0.6, true), 0.6);
        g.comment("SCARF_DOWN", 0.6);
        g.comment("SCARF_END", 0.6);
        g.finish();
        assert_eq!((g.ramps, g.violations), (1, 0));

        // Down to the layer below, above the layer's top, or descending: one violation each.
        for (moves, why) in [
            (&[(0.4, false)][..], "reaches the layer below"),
            (&[(0.62, true)][..], "rises above the layer"),
            (&[(0.5, true), (0.45, true)][..], "descends"),
        ] {
            let mut g = guard_on_layer_two();
            for &(z, dep) in moves {
                g.motion(z, dep);
            }
            g.comment("SCARF_BODY", 0.6);
            assert_eq!(g.violations, 1, "{why}");
        }

        // Ramps must close at layer height, before the next ramp, layer or end of program.
        let mut g = guard_on_layer_two();
        g.motion(0.5, true);
        g.comment("SCARF_BODY", 0.5);
        assert_eq!(g.violations, 1, "closed below the layer");
        for next in ["SCARF_UP", "SCARF_DOWN", "LAYER:3 Z:0.8000"] {
            let mut g = guard_on_layer_two();
            g.comment(next, 0.6);
            assert!(g.violations >= 1, "open ramp then {next}");
        }
        let mut g = guard_on_layer_two();
        g.finish();
        assert_eq!(g.violations, 1, "never closed");
        let mut g = ScarfRampGuard::default();
        g.comment("SCARF_BODY", 0.2);
        assert_eq!(g.violations, 1, "body without a ramp");
    }
}
