//! One STEP solid as an Ink body: read its faces, find a construction for them, write it down.

use std::time::Duration;

use serde_json::{Value, json};
use solidcore_ops::measure::PointClass;

use super::layers::Asked;
use super::{emit, faces, solve};
use crate::math::round3;
use crate::step_io::LoadedStep;

/// How long the search for a construction may take. What it has by then is what it returns.
const SEARCH: Duration = Duration::from_secs(12);

pub(super) struct Recognized {
    /// The body, whole or as far as it was understood; `Err` when there is nothing to write.
    pub ink: Result<String, String>,
    /// The same with every bevel a drafted outline: for where std's own is not exact.
    pub drafted: Option<String>,
    /// Each face the body does not have.
    pub missed: Vec<Value>,
    /// Each layer it gets wrong though it has every face.
    pub layers: Vec<Value>,
    /// Points in every layer of the solid, which the written text must have right too.
    pub asked: Vec<Asked>,
    /// Whether every layer was compared.
    compared: bool,
    pub n_faces: usize,
}

impl Recognized {
    /// Each missed face, or wrong layer, as a line to read beside the text.
    pub fn wrong_lines(&self) -> Vec<String> {
        let at = |v: &Value| v.as_array().map_or_else(String::new, |a| a.iter().map(Value::to_string).collect::<Vec<_>>().join(" "));
        let layer = |l: &Value| format!("{} at ({}), {} mm thick", l["is"].as_str().unwrap_or("?"), at(&l["at_mm"]), l["thick_mm"]);
        let faces = self.missed.iter().map(|m| {
            let (kind, lo, hi) = (m["surface"].as_str().unwrap_or("?"), at(&m["bounds_min_mm"]), at(&m["bounds_max_mm"]));
            format!("face {} ({kind}, {} mm2) between ({lo}) and ({hi})", m["face"], m["area_mm2"])
        });
        faces.chain(self.layers.iter().map(layer)).collect()
    }

    /// Why this is not an import, if it is not.
    pub fn refusal(&self) -> Option<String> {
        match &self.ink {
            Err(why) => Some(why.clone()),
            Ok(_) if self.missed.is_empty() => match self.layers.as_slice() {
                [] if self.compared => None,
                [] => Some("every face is in the construction found, but time ran out before every layer between them was compared with the solid".into()),
                l => Some(format!(
                    "every face is in the construction found, but it differs from the solid between them in {} place(s), the first {}",
                    l.len(),
                    self.wrong_lines()[0]
                )),
            },
            Ok(_) => {
                let mut kinds: std::collections::BTreeMap<&str, usize> = Default::default();
                self.missed.iter().filter_map(|m| m["surface"].as_str()).for_each(|k| *kinds.entry(k).or_default() += 1);
                let kinds: Vec<String> = kinds.iter().map(|(k, n)| format!("{n} {k}")).collect();
                Some(format!("{} of {} faces are not in the construction found ({})", self.missed.len(), self.n_faces, kinds.join(", ")))
            }
        }
    }
}

pub(super) fn recognize(step: &LoadedStep, idx: usize, name: &str, attrs: &[String]) -> Recognized {
    let fail = |why: &str, n_faces| Recognized { ink: Err(why.into()), drafted: None, missed: Vec::new(), layers: Vec::new(), asked: Vec::new(), compared: false, n_faces };
    if step.solid_faceted_warnings.get(idx).is_some_and(Option::is_some) {
        return fail("solid looks like a faceted/polygonalized cylinder rather than an analytic B-rep", 0);
    }
    let Some(solid) = faces::read(step, idx) else { return fail("the solid's faces could not be read back", 0) };
    let exact = |p| match step.bodies[idx].classify_points(&[p]).first() {
        Some(Some(PointClass::Inside)) => Some(true),
        Some(Some(PointClass::Outside)) => Some(false),
        _ => None,
    };
    let found = solve::solve(&solid, &exact, SEARCH);
    let missed = found
        .missed
        .iter()
        .map(|&i| {
            let f = &solid.faces[i];
            let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for p in f.tris.iter().flatten() {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            json!({ "face": i, "surface": f.surf.name(), "area_mm2": round3(f.area), "bounds_min_mm": lo.map(round3), "bounds_max_mm": hi.map(round3) })
        })
        .collect();
    let layers = found
        .spots
        .iter()
        .map(|s| {
            let is = if s.solid { "a slit the solid does not have" } else { "material the solid does not have" };
            json!({ "is": is, "at_mm": s.at.map(|v| (v * 1e4).round() / 1e4), "thick_mm": (s.thick * 1e5).round() / 1e5 })
        })
        .collect();
    let text = |std_bevel| emit::body(&found.model, name, &attr_lines(attrs), std_bevel);
    Recognized { ink: text(true), drafted: text(false).ok(), missed, layers, asked: found.asked, compared: found.compared, n_faces: solid.faces.len() }
}

fn attr_lines(attrs: &[String]) -> String {
    let mut out = String::new();
    for (k, v) in attrs.iter().filter_map(|a| a.split_once('=')) {
        let (k, v) = (k.trim(), v.trim());
        let bare = v.parse::<f64>().is_ok() || v == "true" || v == "false" || v.starts_with('"');
        out.push_str(&if bare { format!("  (attr {k} {v})\n") } else { format!("  (attr {k} \"{v}\")\n") });
    }
    out
}
