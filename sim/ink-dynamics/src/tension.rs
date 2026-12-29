use crate::providers::{Shared, unmeasured, unseparated};
use ink_core::interval::{I, mag};
use ink_lang::{Doc, Form, ParamProvider, Refused, Steps};
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Tensing {
    pub(super) shared: Arc<Shared>,
    pub(super) a: String,
    pub(super) b: String,
    pub(super) owns: Vec<usize>,
}

impl Form for Tensing {
    fn name(&self) -> &str {
        "tension"
    }

    fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
        Some(Arc::new(self.clone()))
    }
}

impl ParamProvider for Tensing {
    fn name(&self) -> &str {
        "a coupling's lines' tensions along the motion (the balance of the passive joints it reaches; (tension A B))"
    }

    fn owns(&self) -> &[usize] {
        &self.owns
    }

    fn uses_t(&self) -> bool {
        true
    }

    fn on_demand(&self) -> bool {
        true
    }

    fn warm_starts(&self) -> bool {
        false
    }

    fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, Refused> {
        let model = &self.shared.model()?.0;
        if let Some(sim) = self.shared.springs()
            && sim?.model().sprung(&self.a, &self.b)
        {
            return Err(Refused::from(format!(
                "{}~{} is a coupling of springs in the file's simulation: its lines' tensions are their springs' (ink effort, simulated.springs.spans), \
                 not the rigid model's balance",
                self.a, self.b
            )));
        }
        let m = model.at(t);
        let runs = model.couplings_between(&self.a, &self.b);
        if runs.is_empty() {
            return Err(Refused::from(format!("no coupling relates {} and {}", self.a, self.b)));
        }
        if let Some(why) = m.unsolved.as_deref().or(m.invalid_motion.as_deref()) {
            return Err(Refused::from(why));
        }
        for &k in &runs {
            if let Some(why) = model.missing_line_pretension(k) {
                return Err(why);
            }
            if let Some(why) = model.tension_refusal_strict(&m, k).or_else(|| model.tension_loss_unknown(&model.read(t), k)) {
                return Err(Refused::from(why));
            }
        }
        let lines = runs.iter().flat_map(|&k| model.couplings()[k].1.clone());
        for (k, l) in self.owns.iter().zip(lines) {
            params[*k] = m.tensions[l];
        }
        Ok(unmeasured(model.unsettled.iter().chain(&model.unsettled_carried), model.line_wires(&runs)))
    }

    fn reads(&self) -> Option<Vec<usize>> {
        let (model, _) = self.shared.model().ok()?;
        Some(model.reads.iter().chain(&model.reads_carried).filter_map(|n| self.shared.names.iter().position(|m| m == n)).collect())
    }

    fn steps(&self, _params: &[f64], span: (f64, f64)) -> Option<Result<Steps, Refused>> {
        Some(self.shared.model().map(|(m, _)| m.steps(span)))
    }

    fn band(&self, _params: &[f64], t: f64, span: Option<(f64, f64)>) -> Option<(Vec<f64>, Vec<f64>)> {
        let (model, _) = self.shared.model().ok()?;
        let bands: Vec<_> = model.couplings_between(&self.a, &self.b).into_iter().map(|k| (k, model.tension_band(k, t, span))).collect();
        if bands.iter().all(|b| b.1.is_none()) {
            return None;
        }
        // A run with no width beside one with some reads its own tension there.
        let m = model.at(t);
        let exact = |k: usize| -> (Vec<f64>, Vec<f64>) {
            let lines = model.couplings()[k].1.clone();
            (vec![0.0; lines.len()], lines.map(|l| m.tensions.get(l).copied().unwrap_or(f64::NAN)).collect())
        };
        let (widths, centres): (Vec<_>, Vec<_>) = bands.into_iter().map(|(k, b)| b.unwrap_or_else(|| exact(k))).unzip();
        Some((widths.concat(), centres.concat()))
    }

    fn error(&self, params: &[f64], t: f64) -> Option<Vec<f64>> {
        Some(self.error_intervals(params, t)?.into_iter().map(mag).collect())
    }

    fn error_intervals(&self, _params: &[f64], t: f64) -> Option<Vec<I>> {
        let (model, _) = self.shared.model().ok()?;
        let runs = model.couplings_between(&self.a, &self.b);
        let couplings = model.couplings();
        model.bearing_errors(t, |m| {
            let mut values = Vec::new();
            let mut widths = Vec::new();
            for &k in &runs {
                if model.tension_refusal_strict(m, k).is_some() {
                    return None;
                }
                values.extend_from_slice(m.tensions.get(couplings[k].1.clone())?);
                widths.extend(model.line_bands(m, k));
            }
            Some((values, widths))
        })
    }

    fn note(&self) -> Option<String> {
        let (model, _) = self.shared.model.get()?.as_ref().ok()?;
        unseparated(model)
    }
}
