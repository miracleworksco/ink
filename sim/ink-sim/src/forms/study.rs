//! The `(study ...)` form and the sim package.
use super::*;

/// Where a support or load acts: material where a field is negative, or
/// just under a named face (by provenance, optionally by normal).
#[derive(Clone, Debug)]
pub enum Region {
    Field(NodeId),
    Face { tag: String, normal: Option<V3>, depth: Option<f64> },
}

impl Region {
    pub(super) fn read(r: &mut Reader, e: &Sexp) -> R<Region> {
        let Some(parts) = e.list().filter(|l| l.first().and_then(|h| h.sym()) == Some("face")) else {
            return Ok(Region::Field(r.field(e)?));
        };
        let usage = "usage: (face name [(normal nx ny nz)] [(depth mm)]); names come from defs and (tag ...)";
        let Some(n) = parts.get(1) else { return Err(r.err_hint(e, "face needs a name", Some(usage.into()))) };
        let tag = match &n.k {
            SK::Sym(s) | SK::Str(s) => s.clone(),
            _ => return Err(r.err_hint(n, "face name must be a name", Some(usage.into()))),
        };
        let Some(tag) = r.tag(&tag) else {
            let hint = closest(&tag, r.graph().tag_names.iter().map(|s| s.as_str())).unwrap_or_else(|| usage.into());
            return Err(r.err_hint(n, format!("no piece built as (tag {tag} ...)"), Some(hint)));
        };
        let (mut normal, mut depth) = (None, None);
        for opt in &parts[2..] {
            match opt.list() {
                Some([h, a, b, c]) if h.sym() == Some("normal") => {
                    let v = [r.number(a)?, r.number(b)?, r.number(c)?];
                    normal = Some(ink_core::v3::direction(v).ok_or_else(|| r.err(opt, "normal must be non-zero (and finite)"))?);
                }
                Some([h, d]) if h.sym() == Some("depth") => depth = Some(r.number(d)?),
                _ => return Err(r.err_hint(opt, "bad face option", Some(usage.into()))),
            }
        }
        Ok(Region::Face { tag, normal, depth })
    }
}

#[derive(Clone, Copy, Debug)]
pub enum StudyPhysics {
    /// E and yield MPa; density kg/m^3 (the language's g/mm^3 times 1e6).
    Elastic { e: NodeId, nu: NodeId, density: Option<NodeId>, yield_strength: Option<NodeId> },
    /// k W/(m K); density kg/m^3 and capacity J/(kg K), for transient heat.
    Heat { k: NodeId, density: Option<NodeId>, capacity: Option<f64> },
}

/// Dirichlet condition: `dofs` of material points where `region < 0` held at `value`.
#[derive(Clone)]
pub struct StudyFix {
    pub boundary: crate::Boundary,
    pub name: String,
    pub region: Region,
    pub dofs: [bool; 3],
    /// Elastic: the region's prescribed displacement, mm. Heat: `value[0]` is
    /// the temperature (convection: the ambient's).
    pub value: [NodeId; 3],
    /// Elastic: at least one prescribed displacement component is not constant zero.
    pub moved: bool,
    /// Convection: film coefficient W/(m^2 K) to an ambient temperature `value`.
    pub film: Option<f64>,
    /// Elastic: hold only the normal displacement (frictionless).
    pub normal: bool,
    /// Elastic: rigid motions of the region left free.
    pub free: Vec<crate::Motion>,
    /// With free motions: hold the region rigidly but for them, not its mean motion.
    pub rigid: bool,
}

/// Total `vector` (force in N, or [power W, 0, 0]) spread over material in `region`.
#[derive(Clone)]
pub struct StudyLoad {
    pub name: String,
    pub region: Region,
    pub vector: [f64; 3],
    /// Components as expressions of t (transient).
    pub vector_t: Option<[NodeId; 3]>,
    /// Instead of a total: traction -p n (MPa) on the surface inside the region.
    pub pressure: Option<NodeId>,
    /// Instead of a force: N mm about the region's centroid.
    pub torque: Option<[f64; 3]>,
    /// Components read from the model, numbers only at the motion's worst moment (`worst_reads`).
    pub from_model: Option<[NodeId; 3]>,
}

#[derive(Clone)]
pub struct MissingMaterial {
    pub heat: bool,
    pub why: String,
}

#[derive(Clone)]
pub struct Study {
    pub name: String,
    pub shape: NodeId,
    pub physics: Result<StudyPhysics, MissingMaterial>,
    pub fixes: Vec<StudyFix>,
    pub loads: Vec<StudyLoad>,
    /// m/s^2, applied through the density field.
    pub gravity: Option<[f64; 3]>,
    pub res: Option<f64>,
    pub refinements: Vec<(NodeId, f64)>,
    /// Stresses within this distance (mm) of fix regions are reported apart.
    pub support_margin: Option<f64>,
    pub modes: Option<usize>,
    pub transient: Option<crate::Transient>,
    /// A fix moves its region, so no compliance (MOVED_COMPLIANCE).
    pub moved: bool,
    /// Each material property and its source: as written, or its `(material name)`.
    pub material_from: Vec<(String, String)>,
    pub(crate) material_warning: Option<String>,
}

pub struct Sim;

impl Package for Sim {
    fn name(&self) -> &'static str {
        "sim"
    }

    fn forms(&self) -> &'static [&'static str] {
        &["study"]
    }

    fn code(&self) -> Option<u128> {
        Some(crate::code())
    }

    fn commands(&self) -> &'static [ink_lang::command::Command] {
        &crate::command::COMMANDS
    }

    fn check_command(&self, cmd: &str, a: &ink_lang::command::Args) -> R<()> {
        if cmd != "solve" {
            return Ok(());
        }
        let setup = a.flag("setup")?;
        if let Some(k) = ["points", "render", "size", "keys"].into_iter().find(|k| setup && a.get(k).is_some()) {
            return Err(InkError::msg(format!("--setup does not combine with --{k}: it reads the solved field, and --setup solves nothing")));
        }
        if a.get("plain").is_some() && a.get("points").or(a.get("render")).is_some() {
            return Err(InkError::msg("--plain does not combine with --points or --render"));
        }
        Ok(())
    }

    fn metrics(&self) -> &'static [(&'static str, &'static str)] {
        &[
            ("max-stress", "the peak von Mises stress (MPa) of an elastic study"),
            ("max-displacement", "the peak displacement (mm) of an elastic study"),
            ("compliance", "the compliance (N mm, the loads' work: lower is stiffer) of an elastic study"),
            (
                "min-safety-factor",
                "the least of the yield strength over the stress, point by point (each material's own yield where it is), of an elastic study whose material has (yield ...); a study that states its own stiffness must also state its strength",
            ),
            ("min-frequency", "the lowest natural frequency (Hz) of an elastic study with (modes n)"),
            (
                "min-buckling-factor",
                "the least factor on a static elastic study's loads that buckles it, by linear buckling analysis (an estimate: imperfections lower it, a thin shell's most)",
            ),
            ("max-temperature", "the peak temperature of a heat study (over time, if transient)"),
        ]
    }

    fn exclusions(&self) -> &'static [(&'static str, &'static str)] {
        &[
            ("support-margin", "the stress within the support margin of a fix that holds rigidly, where a clamp's or a pad's edge makes it singular (a symmetry plane has none)"),
            (
                "yield-between-reads",
                "a yield strength that falls between the points the stress is read at (a strip of weaker material narrower than the cells), counted at its least over each such cell",
            ),
            (
                "sharp-corners",
                "the stress within the support margin (at least two of the claim's cells) of a sharp inside corner (or a round under about 0.4 of a cell) on the part's surface that load passes, unbounded whatever the cells read: left out, the claim is on the stress beyond it, which converges as the cells shrink",
            ),
            (
                "rigid-motions",
                "the rigid motions a supported modal study's supports leave free, each a mode at 0 Hz: left out, the claim is on its elastic modes alone (a study with no fix is of a free part, and leaves them out without saying so)",
            ),
            (
                "buckling",
                "a buckle, which a linear static study does not model: where its loads may buckle it (a linear buckling factor whose band reaches 1; for a safety factor, reaches below it), or its linear buckling analysis gave no factor",
            ),
        ]
    }

    fn metric_order(&self, metric: &str) -> f64 {
        // Stress is the displacement's derivative: trilinear cells converge it at order 1.
        match metric {
            "max-stress" | "min-safety-factor" => 1.0,
            _ => 2.0,
        }
    }

    fn metric_grid_error(&self, metric: &str, grids: [&Measured; 3]) -> Option<(f64, &'static str)> {
        match metric {
            "max-stress" => patch_recovered(&grids).then(|| ink_lang::claims::grids_error(&grids, StressRecovery::Patch.order()).ok()).flatten(),
            "min-safety-factor" => {
                let (sf, u, eu, how) = self.utilization_error(&grids)?;
                let over = if eu < u { sf * eu / (u - eu) } else { f64::INFINITY };
                // The factor is no more than what a tenth of the part has, whatever its worst point's does.
                let most = self.carried(&grids, true).map_or(f64::INFINITY, |u| (1.0 / u - sf).max(0.0));
                Some((over.min(most), how))
            }
            _ => None,
        }
    }

    fn metric_grid_error_under(&self, metric: &str, grids: [&Measured; 3]) -> Option<f64> {
        if metric == "max-stress" {
            // The peak is no less than what a tenth of the part carries.
            let (e, _) = self.metric_grid_error(metric, grids).or_else(|| ink_lang::claims::grids_error(&grids, self.metric_order(metric)).ok())?;
            let least = grids[0].value.as_ref().ok().zip(self.carried(&grids, false)).map(|(x, w)| (x - w).max(0.0));
            return least.filter(|l| *l < e);
        }
        let (sf, u, eu, _) = (metric == "min-safety-factor").then(|| self.utilization_error(&grids))??;
        Some(if eu.is_finite() { sf * eu / (u + eu) } else { f64::INFINITY })
    }

    fn metric_quantity(&self, metric: &str) -> Option<Quantity> {
        match metric {
            "max-stress" => Some(Quantity::Pressure),
            "max-displacement" => Some(Quantity::Length),
            "compliance" => Some(Quantity::Torque),
            "min-frequency" => Some(Quantity::Frequency),
            "max-temperature" => Some(Quantity::Temperature),
            _ => None,
        }
    }

    fn read(&self, r: &mut Reader, form: &Sexp, _head: &str, args: &[Sexp]) -> R<std::sync::Arc<dyn Form>> {
        Ok(std::sync::Arc::new(read_study(r, form, args)?))
    }
}

/// Whether a quadratic patch recovered every grid's peak, which then converges at O(h^2), not the
/// raw trilinear derivative's O(h): by the typed recovery.
fn patch_recovered(grids: &[&Measured; 3]) -> bool {
    grids.iter().all(|g| g.read_error.as_ref().and_then(StressRecovery::of) == Some(StressRecovery::Patch))
}

impl Sim {
    /// The finest grid's safety factor, its utilization, and the grids' error of the utilization.
    ///
    /// Safety factor `sf = 1 / u` is the reciprocal of peak utilization `u = max(sigma / yield)`,
    /// which is linear in the solved displacement field. Running Richardson extrapolation directly
    /// on `1 / u(h)` injects a nonlinear `(c/u*)^2 h^(2p)` term that inflates the apparent order `p`
    /// whenever `u(h)` approaches `u*` from below. So the GCI runs on `u`, and `[u - e_u, u + e_u]`
    /// goes back to `sf` an end at a time: the factor may lie further over its value than under it.
    fn utilization_error(&self, grids: &[&Measured; 3]) -> Option<(f64, f64, f64, &'static str)> {
        let order = if patch_recovered(grids) { StressRecovery::Patch.order() } else { self.metric_order("min-safety-factor") };
        let mut inv = Vec::with_capacity(3);
        for g in grids {
            let sf = g.value.as_ref().ok().copied()?;
            if !(sf > 0.0 && sf.is_finite()) {
                return None;
            }
            let mut m = (*g).clone();
            m.value = Ok(1.0 / sf);
            m.resolves = if g.resolves > 0.0 && g.resolves.is_finite() { g.resolves / (sf * sf) } else { 0.0 };
            if let Some(b) = &mut m.band {
                if !(b.low > 0.0 && b.low.is_finite() && b.high > 0.0 && b.high.is_finite()) {
                    return None;
                }
                (b.low, b.high) = (1.0 / b.high, 1.0 / b.low);
            }
            inv.push(m);
        }
        let refs: Vec<&Measured> = inv.iter().collect();
        let (eu, how) = ink_lang::claims::grids_error(&refs, order).ok()?;
        let sf = grids[0].value.as_ref().ok().copied()?;
        Some((sf, 1.0 / sf, eu, how))
    }

    /// Lower bound on peak stress (or stress divided by yield). Use the larger valid bound
    /// from the loaded volume and the region clear of all three grids' support margins.
    fn carried(&self, grids: &[&Measured; 3], factor: bool) -> Option<f64> {
        let least = |of: &dyn Fn(&Measured) -> Option<crate::lang::ClearPeak>| -> Option<f64> {
            let mut read = Vec::with_capacity(3);
            for g in grids {
                // (a peak read over a band of loads has an end for each, this one read at one load alone)
                let w = of(g).filter(|w| w.value > 0.0 && g.band.is_none())?;
                read.push(Measured { value: Ok(if factor { 1.0 / w.value } else { w.value }), resolves: 0.0, unbounded: w.unbounded, extent: None, ..(*g).clone() });
            }
            let (e, _) = ink_lang::claims::grids_error(&read.iter().collect::<Vec<_>>(), self.metric_order("max-stress")).ok()?;
            let least = *read[0].value.as_ref().ok()? - e;
            (least > 0.0).then_some(least)
        };
        let clear = least(&|g: &Measured| match grids[2].res? / g.res? {
            1.0 => g.clear[0].clone(),
            2.0 => g.clear[1].clone(),
            4.0 => g.clear[2].clone(),
            _ => None,
        });
        let widely = least(&|g: &Measured| g.widely.map(|value| crate::lang::ClearPeak { value, unbounded: None }));
        widely.into_iter().chain(clear).reduce(f64::max)
    }
}

impl Form for Study {
    fn remainder(&self, out: &dyn Outcome) -> Option<std::sync::Arc<dyn Form>> {
        if !self.static_elastic() || self.loads.iter().any(|l| l.from_model.is_some()) {
            return None;
        }
        let report = &out.as_any()?.downcast_ref::<SolvedStudy>()?.sol.report;
        let mut skip = vec![false; self.loads.len()];
        for issue in &report.incomplete {
            let crate::Incomplete::NoFreeLoad { load } = issue else { return None };
            skip[*load] = true;
        }
        if !skip.contains(&true) || (!skip.contains(&false) && self.gravity.is_none() && !self.moved) {
            return None;
        }
        // A cut cell can retain a numerical residue of a force on the clamp.
        // Solve again without that force, including on the comparison grids.
        let mut rest = self.clone();
        let mut skip = skip.into_iter();
        rest.loads.retain(|_| !skip.next().unwrap());
        Some(std::sync::Arc::new(rest))
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn clock(&self) -> Option<(f64, f64)> {
        self.transient.map(|tr| (0.0, tr.duration))
    }

    fn results(&self) -> Vec<ResultSpec> {
        if self.is_heat() {
            vec![ResultSpec::scalar("temperature", "°C"), ResultSpec::scalar("heat-flux", "W/mm²")]
        } else {
            vec![
                ResultSpec::scalar("von-mises", "MPa"),
                ResultSpec { vector: Some(["displacement-x", "displacement-y", "displacement-z"]), ..ResultSpec::scalar("displacement", "mm") },
                ResultSpec::scalar("displacement-x", "mm"),
                ResultSpec::scalar("displacement-y", "mm"),
                ResultSpec::scalar("displacement-z", "mm"),
            ]
        }
    }

    fn metrics(&self) -> Vec<&'static str> {
        if self.is_heat() {
            vec!["max-temperature"]
        } else if self.modes.is_some() {
            vec!["min-frequency"]
        } else {
            let mut m = vec!["max-stress", "max-displacement", "compliance"];
            if !matches!(self.physics, Ok(StudyPhysics::Elastic { yield_strength: None, .. })) {
                m.push("min-safety-factor");
            }
            m.push("min-buckling-factor");
            m
        }
    }

    fn metric_setup(&self, metric: &str, result: Option<&dyn Outcome>) -> Option<String> {
        let report = result.and_then(|out| out.as_any()?.downcast_ref::<SolvedStudy>()).map(|s| &s.sol.report);
        match metric {
            "min-buckling-factor" => Some(crate::receipt::buckling_setup(self, report)),
            "max-displacement" | "max-stress" | "min-safety-factor" | "compliance" => crate::receipt::applied_loads(self, report?),
            _ => None,
        }
    }

    fn run(&self, doc: &mut Doc, ctx: &Ctx, opts: &RunOpts) -> R<Box<dyn Outcome>> {
        let name = doc.kept_name(self)?.to_string();
        Ok(Box::new(SolvedStudy::run(doc, ctx, &name, opts)?))
    }

    fn linear_in_worst(&self, metric: &str) -> Option<bool> {
        // Static elastic peaks are seminorms of fields linear in the loads.
        match metric {
            "max-displacement" | "max-stress" if self.static_elastic() => Some(false),
            "min-safety-factor" if self.static_elastic() => Some(true),
            _ => None,
        }
    }

    fn besides_worst(&self) -> bool {
        self.gravity.is_some() || self.moved || self.loads.iter().any(|l| l.from_model.is_none())
    }

    fn run_each(&self, doc: &mut Doc, at: &[(Ctx, RunOpts)]) -> R<Vec<Box<dyn Outcome>>> {
        Ok(self.run_with_rates(doc, at, &[])?.0)
    }

    fn run_with_rates(&self, doc: &mut Doc, at: &[(Ctx, RunOpts)], rates: &[&[f64]]) -> R<(Runs, Runs)> {
        let rates = if self.static_elastic() && rates.iter().all(|r| rate_resolvable(r)) { rates } else { &[] };
        let mut cases = Vec::new();
        let name = doc.kept_name(self)?.to_string();
        for case in crate::study_cases(doc, at, rates, &name)? {
            cases.push(SolvedStudy::from_case(doc, &name, case)?);
        }
        // A zero moment is meaningful in a loaded motion or a band with a nonzero rate.
        if cases.iter().any(|s| s.unloaded.is_none()) {
            cases.iter_mut().for_each(|s| s.unloaded = None);
        }
        let mut runs: Runs = cases.into_iter().map(|s| Box::new(s) as Box<dyn Outcome>).collect();
        let rates = runs.split_off(at.len());
        Ok((runs, rates))
    }

    fn of_sums(&self, outcomes: &[&dyn Outcome], weights: &[Vec<f64>], metric: &str) -> Option<Vec<Measured>> {
        let solved: Vec<&SolvedStudy> = outcomes.iter().map(|o| o.as_any()?.downcast_ref()).collect::<Option<_>>()?;
        let read = |s: &SolvedStudy| {
            let mut measured = s.metric(metric)?;
            measured.setup = self.metric_setup(metric, Some(s));
            Some(measured)
        };
        let mut sum = solved.first()?.copy();
        sum.sol.report.drop_buckling_warnings();
        (sum.sol.report.modeled_buckle, sum.alternate_low) = (None, None);
        weights
            .iter()
            .map(|row| {
                if let Some(i) = own_run(row) {
                    return read(solved[i]);
                }
                let terms: Vec<(f64, &crate::Solution)> = row.iter().copied().zip(solved.iter().map(|s| &s.sol)).collect();
                if !sum.sol.set_sum(&terms) {
                    return None;
                }
                sum.sol.report.buckle = Some(match crate::buckle_of_sum(&terms) {
                    Ok(low) => crate::Buckle::bound(low),
                    Err(why) => crate::Buckle::failed(format!("not bounded at this moment of the motion: {why}")),
                });
                read(&sum)
            })
            .collect()
    }

    fn check_load_band(&self, moment: &[(f64, &dyn Outcome)], rates: &[(f64, &dyn Outcome)], metric: &str, measured: &mut Measured) {
        use ink_core::interval::{I, add_dir, div_o};
        if measured.value.is_err() {
            return;
        }
        fn downcast<'a>(entries: &[(f64, &'a dyn Outcome)]) -> Vec<(f64, &'a SolvedStudy)> {
            entries.iter().map(|&(w, out)| (w, out.as_any().and_then(|o| o.downcast_ref::<SolvedStudy>()).expect("a study load case"))).collect()
        }
        let moment_solved = downcast(moment);
        let rates_solved = downcast(rates);
        if let Err(why) = self.check_assembly_conditioning(&moment_solved, &rates_solved) {
            measured.value = Err(why);
            measured.band = None;
            return;
        }
        if rates.is_empty() {
            return;
        }
        self.check_band_sharp_corners(&moment_solved, &rates_solved, metric, measured);
        // The largest eigenvalue (inverse buckling factor) is subadditive.
        // A rate can act with either sign, independently of every other rate.
        let inverse = |w: f64, s: &SolvedStudy| -> Result<f64, String> {
            let r = &s.sol.report;
            if !r.possible_cuts.is_empty() {
                return Err("a symmetry cut can hide a buckling mode over the load band".into());
            }
            let buckle = if w > 0.0 { &r.buckle } else { &r.buckle_reversed };
            let b = buckle.as_ref().ok_or("no buckling analysis in this load direction")?;
            let (low, _) = b.answer().ok_or_else(|| b.failure.clone().unwrap_or_else(|| "no buckling factor resolved".into()))?;
            Ok(if low == f64::INFINITY {
                0.0
            } else if low > 0.0 {
                div_o(I::point(w.abs()), I::point(low)).hi
            } else {
                f64::INFINITY
            })
        };
        let lower = || -> Result<f64, String> {
            let mut sum = 0.0;
            for &(w, run) in &moment_solved {
                sum = add_dir(sum, inverse(w, run)?, true);
            }
            for &(w, run) in &rates_solved {
                sum = add_dir(sum, inverse(w, run)?.max(inverse(-w, run)?), true);
            }
            Ok(if sum == 0.0 {
                f64::INFINITY
            } else if sum.is_infinite() {
                0.0
            } else {
                div_o(I::point(1.0), I::point(sum)).lo
            })
        };
        let safety = metric == "min-safety-factor";
        let threshold = if safety { measured.band.as_ref().map_or(1.0, |b| b.high.max(1.0)) } else { 1.0 };
        let (low, what) = match lower() {
            Ok(low) if low > 1.0 && low >= threshold => return,
            Ok(low) => (low, format!("a buckle within the model's load band: the linear buckling factor is bounded below only by {}", ink_lang::claims::sig(low))),
            Err(why) => (0.0, format!("a buckle within the model's load band could not be ruled out: {why}")),
        };
        let value = if safety { low } else { f64::INFINITY };
        if let Some(prior) = measured.excluded.iter().find(|e| e.key == "buckling")
            && (!safety || prior.value <= value)
        {
            return;
        }
        measured.excluded.retain(|e| e.key != "buckling");
        measured.excluded.push(ink_lang::Excluded {
            possible: true,
            key: "buckling",
            value,
            at: None,
            what,
            decide: "lower the loads, stiffen the part, or refine the grid".into(),
            singular: false,
        });
    }

    fn steady_besides(&self, doc: &mut Doc, at: &[Ctx], opts: &RunOpts) -> Result<(), String> {
        let modelled: Vec<bool> = self.loads.iter().map(|l| l.from_model.is_some()).collect();
        let mut first: Option<(u128, f64)> = None;
        let name = doc.kept_name(self).map_err(|e| e.message)?.to_string();
        for ctx in at {
            let (mut setup, _, _) = crate::study_setup(doc, ctx, &name, opts.res, opts.tol).map_err(|e| e.message)?;
            for (load, _) in setup.loads.iter_mut().zip(&modelled).filter(|(_, m)| **m) {
                (load.total, load.torque) = ([0.0; 3], load.torque.map(|_| [0.0; 3]));
            }
            let Some((key, _)) = setup.key(ctx) else { return Err(format!("study '{}' is not one the solver can tell from another by what it reads", self.name)) };
            match first {
                None => first = Some((key, ctx.t)),
                Some((k, _)) if k == key => {}
                Some((_, t)) => {
                    return Err(format!(
                        "study '{}' is another study at t = {} than at t = {t}: something in it besides the loads it reads of the model follows t or the motion (a pressure, a \
                         material, a support's move, a region or its shape)",
                        self.name, ctx.t
                    ));
                }
            }
        }
        Ok(())
    }

    fn needs_fixed_besides(&self) -> bool {
        true
    }

    fn worst_reads(&self) -> Vec<(String, Vec<NodeId>)> {
        self.loads.iter().filter_map(|l| Some((format!("load '{}' ({})", l.name, if l.torque.is_some() { "N*mm" } else { "N" }), l.from_model?.to_vec()))).collect()
    }

    fn unavailable_in(&self, doc: &Doc, ctx: &Ctx, metric: &str) -> Option<String> {
        self.unavailable(metric).or_else(|| self.check_load_clock(doc, ctx).err().map(|e| e.message))
    }

    fn unavailable(&self, metric: &str) -> Option<String> {
        if let Err(m) = &self.physics {
            return Some(m.why.clone());
        }
        match metric {
            "compliance" if self.moved => Some(MOVED_COMPLIANCE.to_string()),
            _ => None,
        }
    }
}

impl Study {
    /// The kind of study is known even when its material is missing.
    pub fn is_heat(&self) -> bool {
        matches!(self.physics, Ok(StudyPhysics::Heat { .. }) | Err(MissingMaterial { heat: true, .. }))
    }

    /// Check the assembled forces, not their resultant. A bending couple has
    /// zero resultant, but equal and opposite loads at the same nodes cancel.
    pub(super) fn unloaded(&self, sol: &crate::Solution) -> Option<String> {
        if self.modes.is_some() || !sol.report.incomplete.is_empty() || sol.report.failure.is_some() {
            return None;
        }
        let why = match self.physics.as_ref().ok()? {
            StudyPhysics::Elastic { .. } => {
                if sol.rhs().iter().any(|&x| x != 0.) || self.moved && sol.u.iter().any(|&x| x != 0.) {
                    return None;
                }
                "no load"
            }
            StudyPhysics::Heat { .. } => {
                if sol.thermal_drive {
                    return None;
                }
                "no heat source or temperature difference"
            }
        };
        Some(format!("study {} has {why}", self.name))
    }

    fn static_elastic(&self) -> bool {
        matches!(self.physics, Ok(StudyPhysics::Elastic { .. })) && self.modes.is_none() && self.transient.is_none()
    }

    /// Detect any sharp inside corner whose relative strain or yield utilization can exceed
    /// `LOAD_FLOOR` anywhere inside the load band, using exact triangle-inequality bounds in `ink-fem`.
    fn check_band_sharp_corners(&self, moment: &[(f64, &SolvedStudy)], rates: &[(f64, &SolvedStudy)], metric: &str, measured: &mut Measured) {
        if !matches!(metric, "max-stress" | "min-safety-factor") || measured.value.is_err() || measured.excluded.iter().any(|e| e.key == "sharp-corners") {
            return;
        }
        let rate_sols: Vec<(f64, &crate::Solution)> = rates.iter().copied().filter(|&(w, _)| w != 0.0).map(|(w, s)| (w, &s.sol)).collect();
        if rate_sols.is_empty() {
            return;
        }
        let Some(&(_, first)) = moment.first().or_else(|| rates.first()) else {
            return;
        };
        let found = if let &[(w, s0)] = moment
            && w == 1.0
        {
            s0.sol.loaded_corner_over(&rate_sols)
        } else {
            let moment_terms: Vec<(f64, &crate::Solution)> = moment.iter().copied().filter(|&(w, _)| w != 0.0).map(|(w, s)| (w, &s.sol)).collect();
            let mut nom = first.copy();
            if !nom.sol.set_sum(&moment_terms) {
                measured.value = Err("cannot bound sharp-corner loading across mismatched meshes".into());
                measured.band = None;
                return;
            }
            nom.sol.loaded_corner_over(&rate_sols)
        };
        let found = match found {
            Ok(at) => at,
            Err(why) => {
                measured.value = Err(why);
                measured.band = None;
                return;
            }
        };
        if let Some(at) = found {
            let mm = (first.sol.crease_margin().unwrap_or(0.0) * 1e4).round() / 1e4;
            let what = format!(
                "the stress within {mm} mm of a sharp inside corner, or a round under about 0.4 of its cells (a crease to them), that load passes within the model's load band, one at [{:.3}, {:.3}, {:.3}]: wherever load passes it the elastic stress there is unbounded, whatever the cells read",
                at[0], at[1], at[2]
            );
            let decide = format!(
                "round the corner and size the cells to the round: a claim compares three grids, the coarsest four times its cells, and each reads a round of at least \
                 {RESOLVED_RADIUS_CELLS} of its own cells, so a round of radius R wants (res r) at R / {} or finer (R 8 mm: 1.3 mm cells; at these {} mm cells, a round of \
                 {} mm). A filleted part solves about as fast as a sharp one",
                4.0 * RESOLVED_RADIUS_CELLS,
                first.sol.h,
                4.0 * RESOLVED_RADIUS_CELLS * first.sol.h
            );
            if measured.unbounded.is_none() {
                measured.unbounded = Some(what.clone());
            }
            measured.excluded.push(ink_lang::Excluded {
                possible: false,
                key: "sharp-corners",
                value: if metric == "max-stress" { f64::INFINITY } else { 0.0 },
                at: Some(at),
                what,
                decide,
                singular: true,
            });
        }
    }

    pub(crate) fn check_load_clock(&self, doc: &Doc, ctx: &Ctx) -> R<()> {
        if let Some(tr) = self.transient {
            for &f in self.loads.iter().filter_map(|l| l.vector_t.as_ref()).flatten() {
                crate::lang::motion::check_local_clock(doc, ctx, f, (0.0, tr.duration))?;
            }
        }
        Ok(())
    }
}

fn rate_resolvable(rate: &[f64]) -> bool {
    let active = rate.as_chunks::<3>().0.iter().filter(|v| v.iter().any(|&x| x != 0.0)).count();
    if active < 2 {
        return true;
    }
    let mut least = f64::INFINITY;
    let mut most = 0.0_f64;
    for &x in rate.iter().filter(|&&x| x != 0.0) {
        least = least.min(x.abs());
        most = most.max(x.abs());
    }
    if most * 2.0f64.powi(-40) >= least {
        return false;
    }
    (0..3).all(|axis| {
        let mut components = rate.iter().skip(axis).step_by(3);
        !(components.clone().any(|&x| x < 0.0) && components.any(|&x| x > 0.0))
    })
}

fn own_run(row: &[f64]) -> Option<usize> {
    (0..row.len()).find(|&i| row.iter().enumerate().all(|(k, &w)| w == f64::from(k == i)))
}

#[cfg(test)]
mod own_run_tests {
    #[test]
    fn only_a_unit_vector_selects_a_run() {
        let w = 2f64.powi(-41);
        assert_eq!(super::own_run(&[1.0 - w, w]), None);
        assert_eq!(super::own_run(&[1.0, 1e-17]), None);
        assert_eq!(super::own_run(&[-2e-16, 1.0]), None);
        assert_eq!(super::own_run(&[0.0, 1.0]), Some(1));
    }

    #[test]
    fn safety_factor_grid_error_runs_on_linear_utilization_without_reciprocal_order_inflation() {
        use super::{Measured, Package, Sim};
        // Exact O(h) converging peak stress 14, 18, 20 MPa with yield 51 MPa has true order p = 1.000
        // in linear utilization u = sigma / yield, whereas raw 1/u = [2.55, 2.833, 3.643] inflates
        // apparent order to p_sf = 1.52 > 1.0 and would falsely trigger "faster than elements can".
        let grid = |res: f64, sigma: f64| Measured {
            value: Ok(51.0 / sigma),
            setup: None,
            at: None,
            res: Some(res),
            finest: None,
            warnings: vec![],
            excluded: vec![],
            unseen: None,
            unseen_finer: true,
            resolves: 1e-6,
            unbounded: None,
            extent: None,
            widely: None,
            clear: [None, None, None],
            round: None,
            read_error: None,
            proven: false,
            held: None,
            band: None,
        };
        let (g0, g1, g2) = (grid(0.5, 20.0), grid(1.0, 18.0), grid(2.0, 14.0));
        let (err, how) = Sim.metric_grid_error("min-safety-factor", [&g0, &g1, &g2]).expect("utilization GCI");
        assert_eq!(how, "three grids converging", "reciprocal must not trigger faster-than-elements: {how} ({err})");
        // Exact utilization GCI: e_u = 1.25 * (20 - 18)/51 / (2^1 - 1) = 2.5 / 51;
        // conservative upper-side propagation: e_sf = sf0 * e_u / (u0 - e_u) = 2.55 * 2.5 / 17.5.
        let want = 2.55 * 2.5 / 17.5;
        assert!((err - want).abs() < 0.02 * want, "got {err}, want ~{want}");
        // The other end of [u - e_u, u + e_u] is nearer: 51 / 22.5 is 0.283 under 2.55, where 51 / 17.5 is 0.364 over it.
        let under = Sim.metric_grid_error_under("min-safety-factor", [&g0, &g1, &g2]).unwrap();
        assert!((under - (2.55 - 51.0 / 22.5)).abs() < 0.02 * under, "{under}");
        // Peaks 1.2, 1.0 and 1.1 MPa swing: the peak may be 1.8, so the factor of 42.5 may be 28.3 and is over 4, however far over 42.5 it may lie.
        let swing = [grid(0.5, 1.2), grid(1.0, 1.0), grid(2.0, 1.1)];
        let under = Sim.metric_grid_error_under("min-safety-factor", swing.each_ref()).unwrap();
        assert!((42.5 - under - 51.0 / 1.8).abs() < 1e-6, "{under}");
    }

    /// A cantilever's three reads outside its own margins (2, 4 and 8 mm) move apart; outside 8 mm on every grid they
    /// agree, and refute a bound its peak is over. They say nothing of how far over them the peak lies.
    #[test]
    fn a_peak_read_alike_clear_of_the_supports_bounds_the_peak_from_below_alone() {
        use super::{Measured, Package, Sim};
        let clear = |value: f64, unbounded: Option<&str>| Some(crate::lang::ClearPeak { value, unbounded: unbounded.map(Into::into) });
        let grids = |edge: Option<&str>| {
            let grid =
                |res: f64, value: f64, clear| Measured { value: Ok(value), res: Some(res), clear, unbounded: Some("the hold's edge".into()), ..Measured::none(String::new()) };
            [grid(1.0, 56.32, [None, None, clear(54.91, edge)]), grid(2.0, 56.02, [None, clear(54.11, edge), None]), grid(4.0, 54.01, [clear(54.01, edge), None, None])]
        };
        let under = |g: [Measured; 3]| Sim.metric_grid_error_under("max-stress", g.each_ref());
        assert!((56.32 - under(grids(None)).unwrap() - (54.91 - 3.0 * (54.91 - 54.11))).abs() < 1e-9);
        assert_eq!(Sim.metric_grid_error("max-stress", grids(None).each_ref()), None, "it bounds the peak from below alone");
        assert_eq!(under(grids(Some("a point load"))), None, "a peak with no bound there refutes nothing");
    }

    /// A peak at a bonded edge grows as the cells shrink and bounds nothing; half the bar over its yield does.
    #[test]
    fn a_part_overloaded_widely_is_refuted_whatever_its_peak_does() {
        use super::{Measured, Package, Sim};
        let grid =
            |res: f64, sf: f64, widely: f64| Measured { value: Ok(sf), res: Some(res), widely: Some(widely), unbounded: Some("an edge".into()), ..Measured::none(String::new()) };
        let of = |w: [f64; 3]| -> f64 { Sim.metric_grid_error("min-safety-factor", [&grid(1.0, 0.963, w[0]), &grid(2.0, 1.056, w[1]), &grid(4.0, 1.177, w[2])]).unwrap().0 };
        let over = of([1.25, 1.2501, 1.2499]);
        assert!((0.963 + over - 1.25).abs() < 1e-3, "at most 1.25: {over}");
        assert_eq!(of([f64::INFINITY; 3]), f64::INFINITY, "nothing carried widely bounds nothing");
        let banded = [1.0, 2.0, 4.0].map(|r| {
            let loads = crate::lang::Band { low: 0.9, high: 1.0, parts: vec![], basis: String::new(), narrows: vec![] };
            Measured { band: Some(loads), ..grid(r, [0.963, 1.056, 1.177][r as usize / 2], 1.25) }
        });
        assert_eq!(Sim.metric_grid_error("min-safety-factor", banded.each_ref()).unwrap().0, f64::INFINITY, "read at one load, it bounds no band of them");
        let peak = [1.0, 2.0, 4.0].map(|r| Measured { value: Ok([60.0, 40.0, 30.0][r as usize / 2]), widely: Some(20.0), ..grid(r, 1.0, 1.0) });
        let under = Sim.metric_grid_error_under("max-stress", peak.each_ref()).unwrap();
        assert!((under - 40.0).abs() < 1e-3, "no less than the 20 MPa a tenth of it carries: {under}");
    }

    #[test]
    fn stress_convergence_order_follows_the_typed_recovery_not_its_wording() {
        use super::{Measured, Package, Sim, StressRecovery, stress_read};
        let grid = |res: f64, sigma: f64, read_error| Measured {
            value: Ok(sigma),
            setup: None,
            at: None,
            res: Some(res),
            finest: None,
            warnings: vec![],
            excluded: vec![],
            unseen: None,
            unseen_finer: true,
            resolves: 1e-6,
            unbounded: None,
            extent: None,
            widely: None,
            clear: [None, None, None],
            round: None,
            read_error,
            proven: false,
            held: None,
            band: None,
        };
        // Peaks 20, 19, 15 MPa on cells halving: differences 1 then 4, exactly order 2.
        let grids = |e: Option<crate::lang::ReadError>| [grid(0.5, 20.0, e), grid(1.0, 19.0, e), grid(2.0, 15.0, e)];
        let read = |r| stress_read("max-stress", 10.0, 1.0, r);
        let [a, b, c] = grids(read(StressRecovery::Patch));
        assert!(Sim.metric_grid_error("max-stress", [&a, &b, &c]).is_some(), "a patch-recovered peak converges at order 2");
        let [a, b, c] = grids(read(StressRecovery::Cell));
        assert_eq!(Sim.metric_grid_error("max-stress", [&a, &b, &c]), None, "a cell-gradient peak has no order-2 grid error");
        // Another explanation that happens to say "patch-recovered" is no patch recovery: only the
        // typed recovery's own explanation is, whatever words it uses.
        let mut reworded = read(StressRecovery::Cell).unwrap();
        reworded.how = "a peak stress, not patch-recovered, read on its cells";
        let [a, b, c] = grids(Some(reworded));
        assert_eq!(Sim.metric_grid_error("max-stress", [&a, &b, &c]), None, "wording never decides the order");
        assert_eq!(StressRecovery::of(&reworded), None);
        for r in StressRecovery::ALL {
            assert_eq!(StressRecovery::of(&read(r).unwrap()), Some(r), "each recovery's explanation names it alone");
        }
        assert_eq!(StressRecovery::Patch.order(), 2.0);
        assert_eq!(StressRecovery::Cell.order(), Sim.metric_order("max-stress"));
    }
}
