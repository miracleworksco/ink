//! What the viewer says of the model it shows: its selection, products, masses and notes.

use std::collections::{HashMap, HashSet};

use crate::assembly::{Assembly, Product as ProductRef};
use crate::model_checks::{CheckRun, CheckStatus};
use crate::model_mass::{MassStatus, PartMass};
use crate::viewer_mcp::{BuildStatus, InspectRequest, MassSummary, Product, Selection};

/// Resolved `(part_id, [r, g, b])` override list in application order.
pub type PartColorList = Vec<(String, [f64; 3])>;

/// Resolve a complete replacement in application order, with narrower selectors last.
/// None leaves the current colours alone. Validated whole before the view changes.
pub fn inspect_colors(req: &InspectRequest, shown: Option<&Assembly>) -> anyhow::Result<Option<PartColorList>> {
    if req.clear_colors == Some(true) {
        anyhow::ensure!(req.part_colors.is_none(), "cannot set part_colors and clear_colors in the same viewer_inspect call");
        return Ok(Some(Vec::new()));
    }
    let Some(colors) = &req.part_colors else { return Ok(None) };
    let assembly = shown.ok_or_else(|| anyhow::anyhow!("no model is shown yet; open a model before colouring parts"))?;
    struct MatchedColor<'a> {
        count: usize,
        specificity: u8,
        norm: &'a str,
        query: &'a str,
        ids: Vec<String>,
        rgb: [f64; 3],
    }
    let mut matched: Vec<MatchedColor<'_>> = Vec::with_capacity(colors.len());
    for (query, &rgb) in colors {
        anyhow::ensure!(rgb.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)), "part_colors for '{query}' must be finite sRGB values in 0.0..=1.0");
        let ids = assembly.find(query).ok_or_else(|| anyhow::anyhow!("no part or assembly matched '{query}'"))?;
        let trimmed = query.trim();
        let norm = trimmed.trim_matches(['/', ' ']);
        let specificity = if assembly.part(query).is_some() || assembly.part(trimmed).is_some() || assembly.part(norm).is_some() {
            2u8
        } else if norm.contains('/') {
            1
        } else {
            0
        };
        matched.push(MatchedColor { count: ids.len(), specificity, norm, query: query.as_str(), ids, rgb });
    }
    // Broadest count then least-specific query first so exact part ids win over group tints.
    matched.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.specificity.cmp(&b.specificity))
            .then_with(|| a.norm.len().cmp(&b.norm.len()))
            .then_with(|| a.norm.cmp(b.norm))
            .then_with(|| a.query.cmp(b.query))
    });
    Ok(Some(matched.into_iter().flat_map(|m| m.ids.into_iter().map(move |id| (id, m.rgb))).collect()))
}

/// A model that built, with how many of its checks pass and fail.
pub fn built(checks: &[CheckRun]) -> BuildStatus {
    let count = |s| checks.iter().filter(|c| c.status == s).count() as u32;
    BuildStatus::Ok { checks_passed: count(CheckStatus::Pass), checks_failed: count(CheckStatus::Fail) }
}

/// A catalog product drawn as several bodies or with bodies the view does not draw, with its mass.
fn product(a: &Assembly, masses: &HashMap<String, PartMass>, id: &str) -> Option<Product> {
    product_of(a, masses, a.part(id)?.product.as_ref()?, a.unit(id))
}

/// `parts` are every body of `pr`, in drawing order.
fn product_of(a: &Assembly, masses: &HashMap<String, PartMass>, pr: &ProductRef, parts: Vec<String>) -> Option<Product> {
    if parts.len() < 2 && pr.undrawn.is_empty() {
        return None;
    }
    let c = &pr.catalog;
    // A product with a body the view does not draw has no whole mass.
    let drawn_whole = a.undrawn.is_empty() || pr.undrawn.is_empty();
    Some(Product {
        id: pr.id.clone(),
        mass_g: if drawn_whole { parts.iter().map(|id| masses.get(id).map(|m| m.mass_g)).sum() } else { None },
        parts,
        undrawn: pr.undrawn.clone(),
        mpn: c.mpn.clone(),
        manufacturer: c.manufacturer.clone(),
        catalog_name: c.name.clone(),
        supplier_part: c.supplier.clone(),
    })
}

/// Each product with a body in focus, once, in drawing order, with all its bodies.
pub fn products(a: &Assembly, focus: Option<&str>, masses: &HashMap<String, PartMass>) -> Vec<Product> {
    let mut bodies: HashMap<&str, Vec<String>> = HashMap::new();
    let mut order: Vec<&ProductRef> = Vec::new();
    let mut seen = HashSet::new();
    for p in &a.parts {
        let Some(pr) = &p.product else { continue };
        if focus.is_none_or(|f| f == p.subsystem) && seen.insert(pr.id.as_str()) {
            order.push(pr);
        }
        bodies.entry(pr.id.as_str()).or_default().push(p.id.clone());
    }
    order.into_iter().filter_map(|pr| product_of(a, masses, pr, bodies.remove(pr.id.as_str())?)).collect()
}

/// What a selected part is. The shell says where it was hit.
pub fn selected(a: &Assembly, masses: &HashMap<String, PartMass>, id: &str) -> Selection {
    let part = a.part(id);
    let catalog = part.and_then(|p| p.catalog.as_ref());
    Selection {
        part: id.to_owned(),
        subsystem: part.map(|p| p.subsystem.clone()),
        point: None,
        normal: None,
        material: part.and_then(|p| p.material.clone()),
        density_kg_m3: part.and_then(|p| p.density_kg_m3),
        mass_g: masses.get(id).map(|m| m.mass_g),
        mpn: catalog.and_then(|c| c.mpn.clone()),
        manufacturer: catalog.and_then(|c| c.manufacturer.clone()),
        catalog_name: catalog.and_then(|c| c.name.clone()),
        supplier_part: catalog.and_then(|c| c.supplier.clone()),
        frames: part.map(|p| p.frames.clone()).unwrap_or_default(),
        placed_on: part.map(|p| p.placed_on.clone()).unwrap_or_default(),
        product: product(a, masses, id),
    }
}

/// Notes on what the picture lacks, colour overrides and what the shown parts declare.
pub fn model_notes(a: &Assembly, colored_parts: usize) -> Vec<String> {
    let mut notes = a.picture_notes.clone();
    if colored_parts > 0 {
        notes.push(format!("Per-part colour overrides are active on {colored_parts} parts (pass clear_colors: true in viewer_inspect to restore original materials)."));
    }
    if !a.parts.is_empty() {
        let has_meta = a.parts.iter().any(|p| p.material.is_some() || p.density_kg_m3.is_some());
        if has_meta {
            notes.push("Parts are named by their instance paths; declared materials and static densities are shown where set.".into());
        } else {
            notes.push("Parts are named by their instance paths; this model declares no materials or static densities.".into());
        }
        let catalog = a.parts.iter().filter(|p| p.catalog.is_some()).count();
        if catalog > 0 {
            notes.push(format!(
                "{catalog} of {} parts are catalog parts: the selection gives a selected one's mpn, manufacturer and catalog_name (or supplier_part), its frames (interfaces) and what it is placed_on.",
                a.parts.len()
            ));
        }
        let mut per_product: HashMap<&str, usize> = HashMap::new();
        for pr in a.parts.iter().filter_map(|p| p.product.as_ref()) {
            *per_product.entry(pr.id.as_str()).or_default() += 1;
        }
        let bodies: usize = per_product.into_values().filter(|&n| n > 1).sum();
        if bodies > 0 {
            notes.push(format!(
                "{bodies} parts are bodies of catalog products (a stepper's housing and rotor are one motor): products lists each placed once, with its bodies, and the selection's product says which one a selected body is of. Parts and mass.parts count bodies; the parts list counts products."
            ));
        }
    }
    notes
}

/// The mass summary of the bodies in focus and the note that explains it.
pub fn mass_answer(status: &MassStatus, sum: crate::model_mass::MassSummary, a: &Assembly) -> (Option<MassSummary>, Option<String>) {
    let first = |e: &str| e.lines().next().unwrap_or("").to_owned();
    let label = match status {
        MassStatus::Nothing => return (None, a.what.starts_with("definition ").then(|| format!("The view draws a {}, not bodies: nothing is weighed.", a.what))),
        MassStatus::NoCli => return (None, Some("Part masses are integrated by the ink CLI, which was not found: none are given.".into())),
        MassStatus::Weighing => "weighing",
        MassStatus::Done(_) => "done",
        MassStatus::Failed(_) => "failed",
    };
    let note = match status {
        MassStatus::Weighing => Some("ink mass is integrating each part's mass in the background (a large model takes minutes); mass is filled in when it finishes.".into()),
        MassStatus::Failed(e) => Some(format!("ink mass could not weigh the parts: {}", first(e))),
        _ if sum.weighed < sum.parts => {
            let missing = sum.parts - sum.weighed;
            let no_density = missing.saturating_sub(sum.unbounded + sum.undrawn);
            let subtotal = if sum.weighed > 0 { format!(" and mass.weighed_g is the other {} alone", sum.weighed) } else { String::new() };
            Some(match (no_density, sum.unbounded, sum.undrawn) {
                (0, u, 0) => format!("{u} of {} parts in focus are unbounded (not proven bounded, so no finite mass), so mass.total_g is null{subtotal}.", sum.parts),
                (d, 0, 0) => format!(
                    "{d} of {} parts in focus have no density (no material or density of their own, no published mass), so mass.total_g is null{subtotal}. `ink mass` lists them under without_mass.",
                    sum.parts
                ),
                (0, 0, n) => format!("{n} of {} parts in focus are not drawn by the view, so their masses are not counted and mass.total_g is null{subtotal}.", sum.parts),
                (d, u, n) => {
                    let why = [(d, "have no density, listed by `ink mass` under without_mass"), (u, "are unbounded"), (n, "are not drawn, so not counted")];
                    let why: Vec<String> = why.iter().filter(|w| w.0 > 0).map(|(k, w)| format!("{k} {w}")).collect();
                    format!("{missing} of {} parts in focus were not weighed ({}), so mass.total_g is null{subtotal}.", sum.parts, why.join("; "))
                }
            })
        }
        MassStatus::Done(Some(t)) if a.time_span.1 > a.time_span.0 => {
            Some(format!("Masses and centre of mass are in grams and mm at t = {t} s, integrated by ink mass from each body's density."))
        }
        _ => Some("Masses are in grams, integrated by ink mass from each body's density.".into()),
    };
    let done = matches!(status, MassStatus::Done(_));
    // A subtotal of a moving model is of a moment too: the one its parts were weighed at.
    let note = match (note, status) {
        (Some(n), MassStatus::Done(Some(t))) if sum.weighed > 0 && sum.weighed < sum.parts && a.time_span.1 > a.time_span.0 => {
            Some(format!("{n} The parts weighed were weighed at t = {t} s."))
        }
        (n, _) => n,
    };
    let note = match note {
        Some(n) if done && sum.rough > 0 => {
            Some(format!("{n} {} of the masses are estimates that did not settle to the kernel's accuracy; `ink mass` gives their proven bounds.", sum.rough))
        }
        n => n,
    };
    let summary = MassSummary {
        status: label.into(),
        parts: sum.parts,
        weighed_parts: sum.weighed,
        total_g: sum.total_g(),
        weighed_g: (done && sum.weighed > 0 && sum.weighed < sum.parts).then_some(sum.weighed_g),
        center_of_mass_mm: sum.center_mm,
    };
    (Some(summary), note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::{from_labels, test_robot};
    use std::path::Path;

    fn colours(a: Option<&Assembly>, colors: &[(&str, [f64; 3])]) -> anyhow::Result<PartColorList> {
        let req = InspectRequest { part_colors: Some(colors.iter().map(|&(q, rgb)| (q.into(), rgb)).collect()), ..Default::default() };
        inspect_colors(&req, a).map(Option::unwrap)
    }

    /// What is drawn: the last colour each part is given.
    fn drawn(a: &Assembly, colors: &[(&str, [f64; 3])]) -> HashMap<String, [f64; 3]> {
        colours(Some(a), colors).unwrap().into_iter().collect()
    }

    fn labelled(labels: &[&str]) -> Assembly {
        from_labels(Path::new("a.ink"), &labels.iter().map(|l| l.to_string()).collect::<Vec<_>>(), None)
    }

    const RED: [f64; 3] = [0.9, 0.1, 0.1];
    const GREEN: [f64; 3] = [0.1, 0.9, 0.2];

    #[test]
    fn part_colors_are_validated_whole() {
        let a = test_robot();
        assert!(colours(None, &[("arm", RED)]).is_err(), "nothing shown");
        for bad in [[1.5, 0.0, 0.0], [1.00000001, 0.0, 0.0], [-1e-50, 0.5, 0.5], [f64::NAN, 0.0, 0.0]] {
            assert!(colours(Some(&a), &[("intake", RED), ("arm", bad)]).is_err(), "{bad:?}");
        }
        assert!(colours(Some(&a), &[("arm", RED), ("no-such-part", GREEN)]).unwrap_err().to_string().contains("no part or assembly matched 'no-such-part'"));
        let both = InspectRequest { part_colors: Some(Default::default()), clear_colors: Some(true), ..Default::default() };
        assert!(inspect_colors(&both, Some(&a)).is_err());
        assert_eq!(inspect_colors(&InspectRequest { clear_colors: Some(true), ..Default::default() }, None).unwrap(), Some(Vec::new()));
        assert_eq!(inspect_colors(&InspectRequest::default(), None).unwrap(), None, "left alone");
    }

    #[test]
    fn narrow_part_colors_win_over_broad_ones() {
        let on_arm = drawn(&test_robot(), &[("arm", RED), ("root/arm/beam", GREEN)]);
        assert_eq!(on_arm, HashMap::from([("root/arm/beam".into(), GREEN), ("root/arm/claw-roller".into(), RED)]));
        let one = labelled(&["root/z/beam"]);
        assert_eq!(drawn(&one, &[("root/z/beam", GREEN), ("z", RED)])["root/z/beam"], GREEN, "an exact id over a group of one");
        assert_eq!(drawn(&one, &[("root/z/          ", RED), (" root/z/beam ", GREEN)])["root/z/beam"], GREEN, "however they are padded");
    }

    #[test]
    fn a_part_colors_name_is_whole_words_dots_and_all() {
        let a = labelled(&["root/i#other/plate", "root/plate", "root/plate.", "root/rail/s", "root/rail./s"]);
        let ids = |q: &str| drawn(&a, &[(q, RED)]).into_keys().collect::<Vec<_>>();
        assert_eq!(ids("root/plate."), ["root/plate."]);
        assert_eq!(ids("root/rail."), ["root/rail./s"]);
        assert!(colours(Some(&a), &[("i", RED)]).is_err(), "i is no word of i#other");
        assert!(colours(Some(&labelled(&["root/outer/root/plate."])), &[("/root/plate.", RED)]).is_err(), "a leading / starts at the root");
    }
}
