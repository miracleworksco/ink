//! `molded-plastic`: draft against the pull direction, undercuts needing side actions, wall
//! thickness and its uniformity (sink/warp), and rib-to-wall ratio, against the catalog resin rows.

use super::geom::{PartField, Sample, axpy, basis, cluster, cluster_radius, cross, dist, dot, normalize, scale};
use super::rules::DfmRules;
use super::{DfmDiagnostic, DfmOptions, DfmSeverity, PartCtx, diag, fmt_pt, sort_take, thin_wall_diags};
use ink_core::V3;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlasticFeatureKind {
    Rib,
    Boss,
}

/// A rib or screw boss stated explicitly, checked against the resin's catalog ratios.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlasticFeatureSpec {
    pub name: String,
    pub kind: PlasticFeatureKind,
    #[serde(default)]
    pub location_mm: V3,
    /// Nominal wall the feature stands on (mm).
    pub wall_mm: f64,
    /// Rib root thickness (mm).
    #[serde(default)]
    pub thickness_mm: Option<f64>,
    /// Rib root fillet radius (mm).
    #[serde(default)]
    pub root_radius_mm: Option<f64>,
    /// Boss: nominal screw diameter, outside and pilot (inside) diameters (mm).
    #[serde(default)]
    pub screw_mm: Option<f64>,
    #[serde(default)]
    pub od_mm: Option<f64>,
    #[serde(default)]
    pub id_mm: Option<f64>,
}

pub(super) fn check(ctx: &PartCtx, settings: &mut Vec<super::MoldSettings>) -> Result<Vec<DfmDiagnostic>, String> {
    let o = &ctx.opts.mold;
    let pull = normalize(o.pull_dir).ok_or("mold.pull_dir must be a non-zero vector")?;
    let material = ctx.material();
    let (resin, known) = ctx.rules.plastic(material);
    let min_draft = o.min_draft_deg.unwrap_or(resin.draft_deg);
    let rib_limit = o.rib_per_wall.unwrap_or(resin.rib_per_wall);
    let part = ctx.scene.parts[ctx.idx].name.clone();

    if !(0.0..90.0).contains(&min_draft) {
        return Err("minimum draft must be at least 0 and less than 90 degrees".into());
    }
    settings.push(super::MoldSettings { part: part.clone(), pull_dir: pull, min_draft_deg: min_draft });
    let rule = format!("molded min wall {} mm", o.min_wall_mm);
    let (mut out, placed) = thin_wall_diags(
        ctx,
        "mold_thin_wall",
        o.min_wall_mm,
        None,
        &rule,
        |_| false,
        |t| format!("Thicken this wall from {t:.2} mm to at least {:.2} mm so the resin fills it.", o.min_wall_mm),
        |_| None,
    )?;
    let wall = &placed.report;
    let field = PartField::new(ctx.scene, ctx.idx);
    if !known {
        let names = ctx
            .rules
            .plastics
            .keys()
            .filter_map(|key| ink_lang::materials::instead(key))
            .filter(|name| ctx.rules.plastic(Some(name)).1)
            .map(|name| format!("(attr material \"{name}\")"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push(diag(
            DfmSeverity::Info,
            "mold_material_assumed",
            &part,
            format!("plastics.{}", resin.name),
            min_draft,
            min_draft,
            "deg",
            field.aabb.center(),
            format!("Material '{}' is not in the catalog's plastics table; using the {} row.", material.unwrap_or("unspecified"), resin.name),
            format!("Set the body material to a supported resin. Options include {names}."),
        ));
    }
    let samples = placed.surface_samples();
    if samples.is_empty() {
        return Err(format!("part '{part}': no surface samples converged"));
    }
    let resin_src = format!("plastics.{}", resin.name);
    out.extend(draft_and_undercuts(ctx, &field, &samples, pull, min_draft, &resin_src));
    let nominal = wall.median_mm;
    if nominal.is_finite() && nominal > 0.0 {
        out.extend(thick_sections(ctx, &field, &samples, nominal));
        out.extend(ribs(ctx, &field, &samples, nominal, rib_limit, &resin_src));
    }
    out.extend(super::heat_set::check(ctx, &field));
    Ok(out)
}

fn draft_and_undercuts(ctx: &PartCtx, field: &PartField, samples: &[Sample], pull: V3, min_draft: f64, resin_src: &str) -> Vec<DfmDiagnostic> {
    let down = scale(pull, -1.0);
    // (draft degrees if a side wall, undercut?)
    let verdicts: Vec<(Option<f64>, bool)> = samples
        .par_iter()
        .map_init(Vec::new, |slots, s| {
            if s.crease {
                return (None, false);
            }
            let c = dot(s.n, pull);
            // A half can pull a face only if the face does not lean back against it (c >= 0 for
            // +pull) and nothing of the part lies in front of it along the pull.
            let mut half_ok = |d: V3, lean: f64| lean >= -1e-3 && field.ray_escapes(s.p, s.n, d, 0.1, slots);
            let moldable = half_ok(pull, c) || half_ok(down, -c);
            let draft = (c.abs() < 0.7).then(|| c.abs().asin().to_degrees());
            (draft.filter(|_| moldable), !moldable)
        })
        .collect();
    let part = &field.name;
    let mut out = Vec::new();

    let low: Vec<usize> = (0..samples.len()).filter(|&i| verdicts[i].0.is_some_and(|d| d < min_draft * (1.0 - 1e-3))).collect();
    let pts: Vec<V3> = low.iter().map(|&i| samples[i].p).collect();
    let mut groups = cluster(&pts, cluster_radius(field.diag, ctx.opts.n_samples));
    groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
    for g in groups.iter().take(ctx.opts.max_findings_per_check) {
        let &k = g.iter().min_by(|&&a, &&b| verdicts[low[a]].0.unwrap_or(0.0).total_cmp(&verdicts[low[b]].0.unwrap_or(0.0))).expect("non-empty");
        let s = &samples[low[k]];
        let d = verdicts[low[k]].0.unwrap_or(0.0);
        out.push(diag(
            DfmSeverity::Error,
            "mold_insufficient_draft",
            part,
            format!("min draft {min_draft}° ({})", if ctx.opts.mold.min_draft_deg.is_some() { "override" } else { resin_src }),
            d,
            min_draft,
            "deg",
            s.p,
            format!(
                "Side wall at {} (normal {}) has {d:.2}° draft to the pull axis {}, under {min_draft}°; {} samples. It will drag and scuff on ejection.",
                fmt_pt(s.p),
                fmt_pt(s.n),
                fmt_pt(pull),
                g.len()
            ),
            format!(
                "Taper this wall by at least {min_draft}° so it opens towards the mould half that pulls it (in Ink, give the feature a draft angle, e.g. the `D` of a drafted extrude)."
            ),
        ));
    }

    let under: Vec<usize> = (0..samples.len()).filter(|&i| verdicts[i].1).collect();
    let pts: Vec<V3> = under.iter().map(|&i| samples[i].p).collect();
    let mut groups = cluster(&pts, cluster_radius(field.diag, ctx.opts.n_samples));
    groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
    for g in groups.iter().take(ctx.opts.max_findings_per_check) {
        let c = scale(g.iter().fold([0.0; 3], |a, &k| axpy(a, 1.0, pts[k])), 1.0 / g.len() as f64);
        let &k = g.iter().min_by(|&&a, &&b| dist(pts[a], c).total_cmp(&dist(pts[b], c))).expect("non-empty");
        let s = &samples[under[k]];
        out.push(diag(
            DfmSeverity::Error,
            "mold_undercut",
            part,
            format!("released along ±{}", fmt_pt(pull)),
            g.len() as f64,
            0.0,
            "count",
            s.p,
            format!(
                "Surface at {} (normal {}) is trapped: part material lies in front of it along both {} and {} ({} samples). The mould cannot open without a side action.",
                fmt_pt(s.p),
                fmt_pt(s.n),
                fmt_pt(pull),
                fmt_pt(scale(pull, -1.0)),
                g.len()
            ),
            "Remove the undercut (open the feature along the pull, or add a pass-through window under a hook), move the parting line, or budget a side action/lifter.",
        ));
    }
    out
}

fn thick_sections(ctx: &PartCtx, field: &PartField, samples: &[Sample], nominal: f64) -> Vec<DfmDiagnostic> {
    let o = &ctx.opts.mold;
    let cap = 3.0 * o.max_thickness_ratio * nominal;
    let thick: Vec<(f64, V3)> = samples
        .par_iter()
        .filter(|s| !s.crease)
        .filter_map(|s| {
            let t = field.ball_thickness(s.p, s.n, cap);
            (t > o.max_thickness_ratio * nominal).then(|| (t, axpy(s.p, -0.5 * t, s.n)))
        })
        .collect();
    let pts: Vec<V3> = thick.iter().map(|t| t.1).collect();
    let mut out = Vec::new();
    for g in cluster(&pts, nominal.max(1.0)) {
        let &(t, c) = g.iter().map(|&i| &thick[i]).max_by(|a, b| a.0.total_cmp(&b.0)).expect("non-empty");
        let ratio = t / nominal;
        let capped = t >= cap * (1.0 - 1e-9);
        out.push(diag(
            DfmSeverity::Warning,
            "mold_wall_nonuniform",
            &field.name,
            format!("max local thickness {} x nominal wall", o.max_thickness_ratio),
            ratio,
            o.max_thickness_ratio,
            "ratio",
            c,
            format!(
                "Section centred at {} is {}{t:.2} mm thick, {}{ratio:.1}x the {nominal:.2} mm nominal wall: it cools last and sinks, voids or warps.",
                fmt_pt(c),
                if capped { "at least " } else { "" },
                if capped { "at least " } else { "" }
            ),
            format!("Core this section out to about {nominal:.2} mm walls (hollow it and add ribs for stiffness), or blend thickness changes over at least 3x the step."),
        ));
    }
    sort_take(out, ctx.opts.max_findings_per_check)
}

/// Ribs found as thin plates ending in a T-junction with a wall: the wall continues on both
/// sides of the rib's mid-plane where the rib meets it.
/// The wall must be a real shell wall (at least 0.75 x nominal), not a thin lip or step.
fn ribs(ctx: &PartCtx, field: &PartField, samples: &[Sample], nominal: f64, limit: f64, resin_src: &str) -> Vec<DfmDiagnostic> {
    // Use the same relative resolution for face flatness and excess thickness.
    const RESOLUTION: f64 = 0.05;
    let stride = (samples.len() / 3000).max(1);
    let recs: Vec<(f64, f64, f64, V3)> = samples
        .par_iter()
        .step_by(stride)
        .filter(|s| !s.crease)
        .map_init(Vec::new, |slots, s| {
            let inward = scale(s.n, -1.0);
            let r = field.march(axpy(s.p, 1e-4, inward), inward, 0.0, 1.5 * nominal, true, slots)? + 1e-4;
            let m = axpy(s.p, 0.5 * r, inward);
            let (u, v) = basis(s.n);
            let off = 1.5 * r;
            let mut best: Option<(f64, f64, f64, V3)> = None;
            // Twelve headings round the plate, so a wall at any heading is crossed within 15
            // degrees of square (its thickness read at most 3.5% long).
            for k in 0..12 {
                let a = k as f64 * std::f64::consts::PI / 6.0;
                let w = axpy(scale(u, a.cos()), a.sin(), v);
                let Some(e) = field.march(m, w, 0.0, 8.0 * nominal, true, slots) else { continue };
                let walled = |x: f64| {
                    let y = axpy(m, x, w);
                    field.f(axpy(y, off, s.n)) < 0.0 && field.f(axpy(y, -off, s.n)) < 0.0
                };
                let step = (r / 3.0).max(0.02);
                let mut k = 1.0;
                let mut hit = None;
                while k * step < e {
                    if walled(k * step) {
                        hit = Some(k * step);
                        break;
                    }
                    k += 1.0;
                }
                let Some(mut hi) = hit else { continue };
                let mut lo = hi - step;
                for _ in 0..12 {
                    let mid = 0.5 * (lo + hi);
                    if walled(mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                let t_w = e - hi;
                if !(t_w > 0.75 * nominal && t_w < 3.0 * nominal && walled(hi + 0.5 * t_w)) {
                    continue;
                }
                // A flat rib continues in the tangent plane along the junction.
                // An annular boss curves away from that plane on both sides.
                let along = cross(s.n, w);
                // Bracket the same face with solid and air. A nearby top or
                // base can also give a small field value in the tangent plane.
                if ![-r, r].iter().all(|&d| {
                    let q = axpy(s.p, d, along);
                    field.f(axpy(q, -RESOLUTION * r, s.n)) < 0.0 && field.f(axpy(q, RESOLUTION * r, s.n)) > 0.0
                }) {
                    continue;
                }
                let ratio = r / t_w;
                if best.is_none_or(|b| ratio > b.0) {
                    best = Some((ratio, r, t_w, axpy(m, hi, w)));
                }
            }
            best
        })
        .flatten()
        .filter(|x| x.0 > limit * (1.0 + RESOLUTION))
        .collect();
    let pts: Vec<V3> = recs.iter().map(|x| x.3).collect();
    let mut out = Vec::new();
    for g in cluster(&pts, nominal.max(1.0) * 2.0) {
        let &(ratio, r, t_w, j) = g.iter().map(|&i| &recs[i]).max_by(|a, b| a.0.total_cmp(&b.0)).expect("non-empty");
        out.push(diag(
            DfmSeverity::Warning,
            "mold_rib_ratio",
            &field.name,
            format!("max rib/wall {limit} ({resin_src})"),
            ratio,
            limit,
            "ratio",
            j,
            format!(
                "Rib {r:.2} mm thick meets a {t_w:.2} mm wall at {} (rib/wall {ratio:.2}, limit {limit}): the junction is thick and leaves a sink mark on the far face.",
                fmt_pt(j)
            ),
            format!("Thin the rib root to at most {:.2} mm ({limit} x wall), keeping height by adding a second thinner rib if needed.", limit * t_w),
        ));
    }
    sort_take(out, ctx.opts.max_findings_per_check)
}

/// Explicit rib and boss specs against the resin row.
pub(super) fn check_features(features: &[PlasticFeatureSpec], rules: &DfmRules, opts: &DfmOptions, material: Option<&str>) -> Result<Vec<DfmDiagnostic>, String> {
    if let Some(f) = features.iter().find(|f| !(f.wall_mm > 0.0 && f.wall_mm.is_finite())) {
        return Err(format!("plastic feature '{}': wall_mm must be > 0", f.name));
    }
    let (resin, _) = rules.plastic(material);
    let rib_limit = opts.mold.rib_per_wall.unwrap_or(resin.rib_per_wall);
    let src = format!("plastics.{}", resin.name);
    let mut out = Vec::new();
    for f in features {
        let w = f.wall_mm;
        match f.kind {
            PlasticFeatureKind::Rib => {
                if let Some(t) = f.thickness_mm
                    && t / w > rib_limit * (1.0 + 1e-6)
                {
                    out.push(diag(
                        DfmSeverity::Error,
                        "mold_rib_ratio",
                        &f.name,
                        format!("max rib/wall {rib_limit} ({src})"),
                        t / w,
                        rib_limit,
                        "ratio",
                        f.location_mm,
                        format!("Rib '{}' is {t:.2} mm on a {w:.2} mm wall (ratio {:.2} > {rib_limit}): sink mark opposite the rib.", f.name, t / w),
                        format!("Make rib '{}' at most {:.2} mm thick at its root.", f.name, rib_limit * w),
                    ));
                }
                let min_root = resin.root_radius_per_wall * w;
                if let Some(rr) = f.root_radius_mm
                    && rr < min_root * (1.0 - 1e-6)
                {
                    out.push(diag(
                        DfmSeverity::Warning,
                        "mold_rib_root_radius",
                        &f.name,
                        format!("min root radius {} x wall ({src})", resin.root_radius_per_wall),
                        rr,
                        min_root,
                        "mm",
                        f.location_mm,
                        format!("Rib '{}' root radius {rr:.2} mm is under {min_root:.2} mm: a stress riser.", f.name),
                        format!("Fillet the root of rib '{}' with at least {min_root:.2} mm.", f.name),
                    ));
                }
            }
            PlasticFeatureKind::Boss => {
                let Some(screw) = f.screw_mm else { continue };
                let need_od = resin.boss_od_per_screw * screw;
                if let Some(od) = f.od_mm
                    && od < need_od * (1.0 - 1e-6)
                {
                    out.push(diag(
                        DfmSeverity::Error,
                        "mold_boss_od",
                        &f.name,
                        format!("boss OD >= {} x screw ({src})", resin.boss_od_per_screw),
                        od,
                        need_od,
                        "mm",
                        f.location_mm,
                        format!("Boss '{}' is {od:.2} mm across for a {screw} mm screw, under {need_od:.2} mm: it will split when the screw is driven.", f.name),
                        format!("Make boss '{}' at least {need_od:.2} mm in outside diameter (gusset it to the wall).", f.name),
                    ));
                }
                let pilot = resin.boss_id_per_screw * screw;
                if let Some(id) = f.id_mm
                    && (id - pilot).abs() > 0.05 * screw
                {
                    out.push(diag(
                        DfmSeverity::Warning,
                        "mold_boss_pilot",
                        &f.name,
                        format!("pilot = {} x screw ({src})", resin.boss_id_per_screw),
                        id,
                        pilot,
                        "mm",
                        f.location_mm,
                        format!(
                            "Boss '{}' pilot is {id:.2} mm for a {screw} mm screw; the resin's pilot is {pilot:.2} mm ({}).",
                            f.name,
                            if id < pilot { "too tight: boss splits" } else { "too loose: threads strip" }
                        ),
                        format!("Set boss '{}' pilot hole to {pilot:.2} mm.", f.name),
                    ));
                }
            }
        }
    }
    Ok(out)
}
