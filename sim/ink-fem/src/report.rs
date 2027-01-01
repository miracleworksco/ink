mod measures;
mod messages;

#[cfg(test)]
mod tests;

use ink_core::V3;

pub use measures::{
    Buckle, Footprint, SurfaceMeasure, cells_of, claim_res, interface_shared_what, interface_stepped_what, material_left_warning, material_left_what, parting_cell, settling_res,
    sig_down, spread_of, thin_left_warning, thin_left_what, told_gap,
};
pub(crate) use measures::{Coverage, Gather, PRESSURE_COVERAGE_LIMIT, glued_warning_with, rounded_width};
pub(crate) use messages::Warning;
pub use messages::{Actor, HeldIssue, Incomplete, NamedMessage, Subject};

/// JSON has no infinity or NaN: non-finite values are kept as their words.
mod unbounded {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Kept {
        Number(f64),
        Word(String),
    }

    impl Kept {
        fn of(v: f64) -> Kept {
            if v.is_finite() { Kept::Number(v) } else { Kept::Word(v.to_string()) }
        }

        fn value<E: serde::de::Error>(self) -> Result<f64, E> {
            match self {
                Kept::Number(v) => Ok(v),
                Kept::Word(w) => w.parse().map_err(E::custom),
            }
        }
    }

    pub(super) fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
        Kept::of(*v).serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        Kept::deserialize(d)?.value()
    }

    pub(super) mod each {
        use super::Kept;
        use serde::{Deserialize, Deserializer, Serializer};

        pub(crate) fn serialize<S: Serializer>(vs: &[Option<f64>], s: S) -> Result<S::Ok, S::Error> {
            s.collect_seq(vs.iter().map(|v| v.map(Kept::of)))
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Option<f64>>, D::Error> {
            Vec::<Option<Kept>>::deserialize(d)?.into_iter().map(|v| v.map(Kept::value).transpose()).collect()
        }
    }

    pub(super) mod triple {
        use super::Kept;
        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        pub(crate) fn serialize<S: Serializer>(vs: &[f64; 3], s: S) -> Result<S::Ok, S::Error> {
            vs.map(Kept::of).serialize(s)
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[f64; 3], D::Error> {
            let [a, b, c] = <[Kept; 3]>::deserialize(d)?;
            Ok([a.value()?, b.value()?, c.value()?])
        }
    }

    #[test]
    fn an_unbounded_number_is_read_back_unbounded() {
        #[derive(Serialize, Deserialize)]
        struct R(#[serde(with = "super::unbounded")] f64, #[serde(with = "super::unbounded::each")] Vec<Option<f64>>);
        let vs = vec![None, Some(0.25), Some(f64::INFINITY), Some(f64::NEG_INFINITY), Some(f64::NAN)];
        for v in [0.5, f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            let back: R = serde_json::from_slice(&serde_json::to_vec(&R(v, vs.clone())).unwrap()).unwrap();
            assert_eq!(format!("{:?} {:?}", back.0, back.1), format!("{v:?} {vs:?}"));
        }
    }
}

#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Report {
    pub cells_full: usize,
    pub cells_cut: usize,
    #[serde(default)]
    pub cells_refined: usize,
    #[serde(default)]
    pub refine_depth: u8,
    pub nodes: usize,
    pub dofs: usize,
    pub clamped_volume: f64,
    #[serde(default)]
    pub held_edge: f64,
    pub dropped_cells: usize,
    pub dropped_volume: f64,
    #[serde(default)]
    pub dropped_at: Option<V3>,
    #[serde(default)]
    pub incomplete: Vec<Incomplete>,
    #[serde(default, with = "unbounded::each")]
    pub pressure_error: Vec<Option<f64>>,
    pub sliver_volume: f64,
    pub volume: f64,
    pub unresolved_volume: f64,
    pub iterations: usize,
    pub levels: usize,
    pub residual: f64,
    pub converged: bool,
    #[serde(default)]
    pub failure: Option<String>,
    pub setup_ms: f64,
    pub solve_ms: f64,
    pub applied: Vec<(String, [f64; 3])>,
    pub reactions: Vec<(String, [f64; 3])>,
    #[serde(default)]
    pub applied_moments: Vec<[f64; 3]>,
    #[serde(default)]
    pub reaction_moments: Vec<[f64; 3]>,
    pub energy: f64,
    pub modes: Vec<(f64, [f64; 6])>,
    #[serde(default)]
    pub rigid_modes: usize,
    pub mass_kg: f64,
    #[serde(default)]
    pub cached: bool,
    pub history: Vec<(f64, f64)>,
    /// The moments inside a transient's duration its sources or held temperatures may jump: a step ends at each.
    #[serde(default)]
    pub history_breaks: Vec<f64>,
    pub peak_time: Option<f64>,
    #[serde(default)]
    pub peak: Option<(f64, f64, V3)>,
    #[serde(default)]
    pub time_levels: Vec<(usize, f64, f64)>,
    #[serde(default)]
    pub free_motions: Vec<(String, Vec<(String, f64)>)>,
    #[serde(default)]
    pub(crate) free_motion_fixes: Vec<usize>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub(crate) warnings_raw: Vec<Warning>,
    #[serde(default)]
    pub buckle: Option<Buckle>,
    #[serde(default)]
    pub modeled_buckle: Option<Buckle>,
    #[serde(default)]
    pub buckle_reversed: Option<Buckle>,
    #[serde(default)]
    pub parity_sectors: usize,
    #[serde(default)]
    pub possible_cuts: Vec<(usize, usize, f64)>,
    #[serde(default)]
    pub unstated_holds: Vec<usize>,
    #[serde(default)]
    /// The cells that glue a gap shut, and the narrowest of it: its middle and its width, as read (told: `told_gap`).
    pub glued: Option<(usize, V3, f64)>,
    /// The two parts the gap in `glued` lies between, where the model names them (`name_gap`).
    #[serde(skip)]
    pub glued_between: Option<[String; 2]>,
    #[serde(default)]
    pub thin_left: Option<(usize, V3)>,
    /// How wide the narrowest gap in `thin_left` is, mm, where all of it is air.
    #[serde(default)]
    pub thin_gap: Option<f64>,
    #[serde(default)]
    pub material_left: Option<(usize, V3)>,
    #[serde(default)]
    pub interface_shared: Option<(usize, V3, f64)>,
    #[serde(default)]
    pub interface_stepped: Option<(usize, V3)>,
    #[serde(default)]
    pub surface_measures: Vec<SurfaceMeasure>,
    #[serde(default)]
    pub load_spread: Vec<(String, V3)>,
    #[serde(default)]
    pub load_footprints: Vec<Option<Footprint>>,
    #[serde(default)]
    pub fix_footprints: Vec<Option<Footprint>>,
    #[serde(default)]
    pub centroid: V3,
    #[serde(default)]
    pub memory_estimate: f64,
    /// Per-axis peak per-DOF sum of `|contrib|` from support/prescribed-move RHS terms (including `|K| * |lift|`).
    #[serde(default, with = "unbounded::triple")]
    pub rhs_held_abs_max: [f64; 3],
    /// Per-axis peak per-DOF sum of `|contrib|` across all unlifted RHS terms (supports and loads).
    #[serde(default, with = "unbounded::triple")]
    pub rhs_abs_max: [f64; 3],
    /// Per-axis peak per-DOF magnitude `|f[i]|` of the unlifted assembled RHS vector.
    #[serde(default, with = "unbounded::triple")]
    pub rhs_net_max: [f64; 3],
    /// Per-axis peak per-DOF sum of `|contrib|` across lifted RHS terms (`f - K * lift`, non-zero when a fix moves).
    #[serde(default, with = "unbounded::triple")]
    pub rhs_lifted_abs_max: [f64; 3],
    /// Per-axis peak per-DOF magnitude `|b[i]|` of the lifted RHS vector `b = f - K * lift`.
    #[serde(default, with = "unbounded::triple")]
    pub rhs_lifted_net_max: [f64; 3],
    /// Worst per-(source, axis) peak sum of `|source_contrib|` over that source's support DOFs.
    #[serde(default, with = "unbounded")]
    pub rhs_source_abs: f64,
    /// Net assembled RHS peak `max |f[i]|` on the same `(source, axis)` support as `rhs_source_abs`.
    #[serde(default, with = "unbounded")]
    pub rhs_source_net: f64,
    /// Worst per-DOF sum of `|source_contrib|` across unlifted DOFs touched by >= 2 distinct
    /// sources whose exact sum and assembled binary64 value are not both zero.
    #[serde(default, with = "unbounded")]
    pub rhs_dof_abs: f64,
    /// Minimum of `|exact_net|` and `|f[i]|` at the DOF corresponding to `rhs_dof_abs`.
    #[serde(default, with = "unbounded")]
    pub rhs_dof_net: f64,
    /// Worst per-DOF sum of `|source_contrib| + |(K * lift)[i]|` across free DOFs touched by
    /// both unlifted sources and lifted support coupling whose exact sum and lifted RHS are not both zero.
    #[serde(default, with = "unbounded")]
    pub rhs_lifted_dof_abs: f64,
    /// Minimum of `|exact_b|` and `|b[i]|` at the DOF corresponding to `rhs_lifted_dof_abs`.
    #[serde(default, with = "unbounded")]
    pub rhs_lifted_dof_net: f64,
}

impl Report {
    pub fn name(&mut self, loads: &[&str], fixes: &[&str]) {
        let body = self.applied.len().saturating_sub(loads.len());
        self.applied[body..].iter_mut().zip(loads).for_each(|(e, &n)| e.0 = n.to_string());
        self.reactions.iter_mut().zip(fixes).for_each(|(e, &n)| e.0 = n.to_string());
        self.load_spread.iter_mut().zip(loads).for_each(|(e, &n)| e.0 = n.to_string());
        for (entry, &fi) in self.free_motions.iter_mut().zip(&self.free_motion_fixes) {
            if let Some(&n) = fixes.get(fi) {
                entry.0 = n.to_string();
            }
        }
        for m in &mut self.surface_measures {
            m.rename(loads, fixes);
        }
        for b in [&mut self.buckle, &mut self.modeled_buckle, &mut self.buckle_reversed].into_iter().flatten() {
            b.rename(loads, fixes);
        }
        self.render_warnings(loads, fixes);
    }

    pub fn name_from(&mut self, setup: &crate::Setup) {
        let loads: Vec<&str> = setup.loads.iter().map(|l| l.name.as_str()).collect();
        let fixes: Vec<&str> = setup.fixes.iter().map(|f| f.name.as_str()).collect();
        self.name(&loads, &fixes);
    }

    pub fn valid_ordinals(&self, loads: usize, fixes: usize, has_body: bool) -> bool {
        let applied = usize::from(has_body) + loads;
        self.applied.len() == applied
            && self.load_spread.len() == loads
            && (self.reactions.is_empty() || self.reactions.len() == fixes)
            && self.free_motion_fixes.len() == self.free_motions.len()
            && self.free_motion_fixes.iter().all(|&fi| fi < fixes)
            && self.warnings_raw.len() == self.warnings.len()
            && self.surface_measures.iter().all(|m| m.subject.is_some_and(|s| s.in_bounds(loads, fixes)))
            && self.incomplete.iter().all(|e| e.in_bounds(loads, fixes, applied))
            && self.warnings_raw.iter().all(|w| w.in_bounds(loads, fixes, self.surface_measures.len()))
            && [&self.buckle, &self.modeled_buckle, &self.buckle_reversed].into_iter().flatten().all(|b| b.valid_ordinals(loads, fixes))
            && self.possible_cuts.iter().all(|&(fi, axis, _)| fi < fixes && axis < 3)
            && self.unstated_holds.iter().all(|&fi| fi < fixes)
    }

    /// Converged and not failed: its reactions are answers.
    pub fn settled(&self) -> bool {
        self.converged && self.failure.is_none()
    }

    pub fn valid_for(&self, setup: &crate::Setup) -> bool {
        self.valid_ordinals(setup.loads.len(), setup.fixes.len(), setup.body.is_some())
    }

    pub fn drop_buckling_warnings(&mut self) {
        self.warnings.retain(|w| !w.starts_with("buckles") && !w.starts_with("buckling not resolved"));
        self.warnings_raw.retain(|w| match w {
            Warning::BucklingUnresolved => false,
            Warning::Plain(s) => !s.starts_with("buckles") && !s.starts_with("buckling not resolved"),
            _ => true,
        });
    }

    /// Names the two parts the glued gap lies between, once its warnings are rendered.
    pub fn name_gap(&mut self, parts: Option<[String; 2]>) {
        if let Some([a, b]) = &parts {
            for w in &mut self.warnings {
                if let Some(rest) = w.strip_prefix("a gap is glued shut") {
                    *w = format!("the gap between '{a}' and '{b}' is glued shut{rest}");
                }
            }
        }
        self.glued_between = parts;
    }

    pub(crate) fn render_warnings(&mut self, loads: &[&str], fixes: &[&str]) {
        self.warnings = self.warnings_raw.iter().map(|w| w.render(loads, fixes, &self.surface_measures, self.buckle.as_ref())).collect();
    }
}
