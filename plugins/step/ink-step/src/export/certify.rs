//! Per-instance assembly and single-target STEP self-certification helpers.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};

use crate::brep_ops::Mat4;
use crate::ink_cli::InkCtx;
use crate::ink_eval::ExportScene;
use crate::kept::{self, Checked};
use crate::math::{round4, round6};
use crate::step_io::{AssemblyTreeNode, LoadedStep, ParsedStep, StepReadError, analytic_fraction};
use crate::verify::{PrefetchedInk, VerifyOptions, verify_many_loaded_step_ink_with_prefetch, verify_step_ink};

/// Folded sheet metal (`sheet-folded`) is certified within this of Ink's folded field (mm),
/// however loose `--tol` is: a bent part is cut and formed from the file.
pub(super) const FOLDED_TOL_MM: f64 = 0.01;

/// A fitted (`--freeform`) part is certified within this of Ink's field (mm), however loose
/// `--tol` is.
pub(super) const FREEFORM_TOL_MM: f64 = crate::verify::FREEFORM_TOL_MM;

/// The provenance marker of a part with a fitted B-spline body (`export --freeform`).
pub(super) const FREEFORM_MARK: &str = "freeform";

/// The tolerance a part is certified to: `tol_mm`, capped for folded sheet metal and for
/// fitted parts.
fn part_tol(tol_mm: f64, folded: bool, fitted: bool) -> f64 {
    let mut tol = tol_mm;
    if folded {
        tol = tol.min(FOLDED_TOL_MM);
    }
    if fitted {
        tol = tol.min(FREEFORM_TOL_MM);
    }
    tol
}

fn is_folded(provenance: &[String]) -> bool {
    provenance.iter().any(|p| p == "sheet-folded")
}

pub(super) fn is_fitted(provenance: &[String]) -> bool {
    provenance.iter().any(|p| p == FREEFORM_MARK)
}

/// The verifier options a part is certified with: strict analytic unless it is fitted, in
/// which case fitted evidence (spatial root brackets) is required instead.
fn part_opts(base: VerifyOptions, tol_mm: f64, folded: bool, fitted: bool) -> VerifyOptions {
    VerifyOptions { tol_mm: part_tol(tol_mm, folded, fitted), require_analytic: base.require_analytic || !fitted, freeform: fitted, ..base }
}

/// What certifying an exported scene reads of it (plain data, so a check can run on its own
/// thread): whether it is an assembly, whether any of it is folded sheet metal, and each
/// instance's target path, the solids its product is written as, whether an `opening-2d` made
/// it, and whether it is folded sheet metal.
pub(super) struct SceneInstances {
    pub(super) is_assembly: bool,
    pub(super) folded: bool,
    pub(super) fitted: bool,
    pub(super) instances: Vec<(String, usize, bool, bool, bool)>,
}

impl SceneInstances {
    pub(super) fn of_with_counts(scene: &ExportScene, product_solid_counts: &[usize]) -> Self {
        Self {
            is_assembly: scene.is_assembly,
            folded: is_folded(&scene.provenance),
            fitted: is_fitted(&scene.provenance) || scene.products.iter().any(|p| is_fitted(&p.provenance)),
            instances: scene
                .instance_targets
                .iter()
                .map(|(t, pidx, _)| {
                    let prod = &scene.products[*pidx];
                    let n_solids = product_solid_counts.get(*pidx).copied().unwrap_or_else(|| prod.bodies.len().max(1));
                    (t.clone(), n_solids, prod.provenance.iter().any(|p| p == "opening-2d"), is_folded(&prod.provenance), is_fitted(&prod.provenance))
                })
                .collect(),
        }
    }

    /// The chord deflection an assembly's staged STEP is read back at to certify it to
    /// `tol_mm`: fine enough for its tightest part.
    pub(super) fn readback_chord(&self, tol_mm: f64) -> f64 {
        crate::verify::readback_chord(part_tol(tol_mm, self.folded, self.fitted))
    }
}

fn collect_leaf_names(nodes: &[AssemblyTreeNode], out: &mut Vec<String>) {
    for n in nodes {
        if n.children.is_empty() {
            out.push(n.name.clone());
        } else {
            collect_leaf_names(&n.children, out);
        }
    }
}

/// One look at the file: the model it is held against, and how closely.
pub(super) struct Look<'a> {
    pub(super) ink: &'a InkCtx,
    pub(super) model: &'a Path,
    pub(super) opts: &'a VerifyOptions,
    pub(super) tol_mm: f64,
    pub(super) vol_tol_pct: f64,
    /// Only the parts an `opening-2d` made.
    pub(super) only_openings: bool,
}

/// What the file's text says, before any of its solids is built.
pub(super) struct Facts {
    path: String,
    sha256: String,
    tree: Vec<AssemblyTreeNode>,
    /// Each placed solid: what it is and where it stands (`ParsedStep::said`).
    said: Vec<(Option<u128>, Mat4)>,
}

impl Facts {
    pub(super) fn of(parsed: &ParsedStep) -> Self {
        Self { path: parsed.path.clone(), sha256: parsed.sha256.clone(), tree: parsed.assembly_tree.clone(), said: parsed.said() }
    }

    pub(super) fn solids(&self) -> usize {
        self.said.len()
    }
}

/// What the store has of each part a look is at.
pub(super) struct Known {
    /// What each part's check would be kept under, `None` where that cannot be told.
    keys: Vec<Option<u128>>,
    kept: Vec<Option<Checked>>,
}

impl SceneInstances {
    /// The solids of the file each instance is written as.
    fn ranges(&self) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
        self.instances.iter().scan(0, |at, i| {
            let start = *at;
            *at += i.1;
            Some(start..*at)
        })
    }

    /// How instance `i` is checked in `look`.
    fn options(&self, look: &Look<'_>, i: usize) -> VerifyOptions {
        let (path, _, _, folded, fitted) = &self.instances[i];
        // Even the sampled-opening check must respect a folded or fitted part's tolerance.
        part_opts(VerifyOptions { target: Some(path.clone()), vol_tol_pct: look.vol_tol_pct, ..look.opts.clone() }, look.tol_mm, *folded, *fitted)
    }

    fn looked_at(&self, look: &Look<'_>, i: usize) -> bool {
        !look.only_openings || self.instances[i].2
    }

    /// What is kept of the parts of the file `look` is at. `prints` is what Ink says each is (`ink_fingerprints`).
    pub(super) fn known(&self, look: &Look<'_>, facts: Option<&Facts>, prints: Option<&HashMap<String, u128>>, chord: f64, reuse: bool) -> Known {
        let key = |(i, range): (usize, std::ops::Range<usize>)| {
            let print = prints?.get(&self.instances[i].0)?;
            let solids = facts?.said.get(range).filter(|s| self.looked_at(look, i) && !s.is_empty())?;
            let (program, mut to) = kept::inputs("placed part checked", *print)?;
            let VerifyOptions {
                solid,
                target: _,
                params: _,
                tol_mm,
                vol_tol_pct,
                samples,
                per_face_min,
                mesh_res_mm,
                mass_res_mm,
                require_analytic,
                allow_untessellated,
                seed,
                freeform,
            } = self.options(look, i);
            for v in [Some(tol_mm), Some(vol_tol_pct), Some(chord), mesh_res_mm, mass_res_mm] {
                to.word(u64::from(v.is_some())).f64(v.unwrap_or(0.0));
            }
            for n in [samples as u64, per_face_min as u64, seed, u64::from(require_analytic), u64::from(allow_untessellated), u64::from(freeform)] {
                to.word(n);
            }
            to.word(u64::from(solid.is_some())).word(solids.len() as u64);
            for (what, at) in solids {
                to.key((*what)?);
                at.iter().flatten().for_each(|v| _ = to.f64(*v));
            }
            Some(kept::key((program, to)))
        };
        let keys: Vec<Option<u128>> = self.ranges().enumerate().map(key).collect();
        let kept = keys.iter().zip(&self.instances).map(|(key, i)| kept::checked((*key).filter(|_| reuse)?).filter(|c| c.areas.len() == i.1 && passed(&c.report, i.4))).collect();
        Known { keys, kept }
    }

    /// The solids of the file that one of `looks` must still read.
    pub(super) fn wanted(&self, looks: &[(&Look<'_>, &Known)], solids: usize) -> Vec<bool> {
        let mut wanted = vec![false; solids];
        for (i, range) in self.ranges().enumerate() {
            if looks.iter().any(|(look, known)| self.looked_at(look, i) && known.kept[i].is_none()) {
                wanted.iter_mut().skip(range.start).take(range.len()).for_each(|w| *w = true);
            }
        }
        wanted
    }
}

/// What of a report is said of this file, model and part by name, or of this run: not kept.
const NAMED: [&str; 6] = ["ink", "step", "step_sha256", "target", "seconds", "replica_of"];

/// Certifies the parts of the file `facts` is of that `look` is at, those not `known` by their solids (`loaded`, of the
/// `wanted` ones alone). Returns (passed, verification, per-instance results), and the checks to keep.
pub(super) fn verify_scene(
    scene: &SceneInstances,
    look: &Look<'_>,
    facts: Result<&Facts, &String>,
    loaded: Option<&Result<LoadedStep, StepReadError>>,
    wanted: &[bool],
    known: &Known,
    prefetched: Option<PrefetchedInk>,
) -> (bool, Value, Vec<Value>, Vec<(u128, Checked)>) {
    let mut results: Vec<Option<Value>> = vec![None; scene.instances.len()];
    let mut to_keep = Vec::new();
    let failed = |i: usize, error: String| Some(json!({"target": scene.instances[i].0, "ok": false, "error": error}));
    let mut unread = facts.err().cloned();
    // Of each solid, its area and how much of it is analytic.
    let mut areas: Vec<Option<[f64; 2]>> = vec![None; wanted.len()];
    let (mut valid, mut closed) = (facts.is_ok(), facts.is_ok());
    let at: Vec<usize> = wanted.iter().scan(0, |n, w| Some(std::mem::replace(n, *n + usize::from(*w)))).collect();
    match loaded {
        Some(Ok(l)) => {
            (valid, closed) = (valid && l.valid, closed && l.all_closed);
            for (solid, _) in wanted.iter().enumerate().filter(|(_, w)| **w) {
                areas[solid] = l.solid_areas.get(at[solid]).zip(l.solid_analytic_areas.get(at[solid])).map(|(all, analytic)| [*all, *analytic]);
            }
        }
        Some(Err(e)) => {
            (valid, closed) = (false, false);
            unread = Some(e.to_string());
        }
        None => {}
    }

    let mut slices: Vec<(usize, std::ops::Range<usize>, LoadedStep, VerifyOptions)> = Vec::new();
    let (mut checked, mut reused, mut total_solids) = (0usize, 0usize, 0usize);
    for ((i, range), kept) in scene.ranges().enumerate().zip(&known.kept) {
        total_solids += range.len();
        if !scene.looked_at(look, i) {
            continue;
        }
        checked += 1;
        if let (Some(kept), Ok(facts)) = (kept, facts) {
            let mut report = kept.report.clone();
            for (name, value) in [("ink", json!(look.model.display().to_string())), ("step", json!(facts.path)), ("step_sha256", json!(facts.sha256))] {
                report[name] = value;
            }
            (report["target"], report["kept"]) = (json!(scene.instances[i].0), json!(true));
            results[i] = Some(report);
            areas.iter_mut().skip(range.start).zip(&kept.areas).for_each(|(to, a)| *to = Some(*a));
            reused += 1;
            continue;
        }
        match loaded {
            Some(Ok(l)) if range.end <= wanted.len() && !range.is_empty() && at[range.start] + range.len() <= l.bodies.len() => {
                let there = at[range.start]..at[range.start] + range.len();
                slices.push((i, range, l.slice_solids(there), scene.options(look, i)));
            }
            Some(Ok(_)) => results[i] = failed(i, format!("staged assembly readback missing solids {}..{} for {}", range.start, range.end, scene.instances[i].0)),
            _ => results[i] = failed(i, unread.clone().unwrap_or_else(|| "staged assembly readback failed".into())),
        }
    }
    if !slices.is_empty() {
        let items: Vec<(&LoadedStep, VerifyOptions)> = slices.iter().map(|(_, _, slice, opts)| (slice, opts.clone())).collect();
        let checks = verify_many_loaded_step_ink_with_prefetch(look.ink, look.model, &items, prefetched);
        for ((i, range, _, opts), check) in slices.into_iter().zip(checks) {
            results[i] = match check {
                Ok(v) => {
                    if let (true, Some(key), Some(areas)) = (passed(&v, opts.freeform), known.keys[i], areas.get(range).and_then(|a| a.iter().copied().collect())) {
                        let mut report = v.clone();
                        if let Some(o) = report.as_object_mut() {
                            o.retain(|name, _| !NAMED.contains(&name.as_str()));
                        }
                        to_keep.push((key, Checked { report, areas }));
                    }
                    Some(v)
                }
                Err(e) => failed(i, e.to_string()),
            };
        }
    }

    let reports: Vec<Value> = results.iter().flatten().cloned().collect();
    let max_h_mm = reports.iter().filter_map(|v| v["surface"]["hausdorff_mm"].as_f64()).fold(0.0f64, f64::max);
    let read = facts.map_or(0, Facts::solids);
    let all_passed = results.iter().zip(&scene.instances).all(|(v, i)| v.as_ref().is_none_or(|v| passed(v, i.4)));
    // Verify round-tripped AP242 assembly tree leaf instance names match exported instance targets
    let tree_names_ok = facts.is_ok_and(|facts| {
        let mut got_names = Vec::new();
        collect_leaf_names(&facts.tree, &mut got_names);
        let want_names: Vec<String> = scene.instances.iter().map(|(t, ..)| t.rsplit('/').next().unwrap_or(t).to_string()).collect();
        got_names.len() == want_names.len() && want_names.iter().all(|w| got_names.contains(w))
    });
    let ok = all_passed && valid && closed && tree_names_ok && read == total_solids && checked > 0 && reports.len() == checked;
    let [all, analytic] = areas.iter().flatten().fold([0.0; 2], |sum, a| [sum[0] + a[0], sum[1] + a[1]]);
    let verification = json!({
        "ok": ok,
        "mode": "per-instance",
        "n_instances": scene.instances.len(),
        "n_kept": reused,
        "n_solids": total_solids,
        "assembly_readback_valid": valid,
        "assembly_readback_closed": closed,
        "assembly_readback_solids": read,
        "assembly_tree_names_verified": tree_names_ok,
        "analytic_area_fraction": round4(analytic_fraction(analytic, all)),
        "assembly_readback_error": unread,
        "max_hausdorff_mm": round6(max_h_mm),
        "max_hausdorff_um": (max_h_mm * 1e5).round() * 1e-2,
        "xcaf_instances_verified": ok,
    });
    (ok, verification, reports, to_keep)
}

/// Certifies the staged STEP of one part against the Ink model at `look`.
pub(super) fn verify_part(scene: &SceneInstances, look: &Look<'_>, staged_step: &Path) -> (bool, Value) {
    let opts = part_opts(VerifyOptions { vol_tol_pct: look.vol_tol_pct, ..look.opts.clone() }, look.tol_mm, scene.folded, scene.fitted);
    match verify_step_ink(look.ink, look.model, staged_step, &opts) {
        Ok(v) => (passed(&v, opts.freeform), v),
        Err(e) => (false, json!({"ok": false, "error": e.to_string()})),
    }
}

fn passed(report: &Value, fitted: bool) -> bool {
    report["ok"] == true && (!fitted || report["fitted"]["ok"] == true)
}
