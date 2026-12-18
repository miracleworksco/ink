use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use super::{AppState, CheckRun, CheckSource};
use crate::assembly::{Assembly, Part, Undrawn};

#[derive(Clone, Debug, PartialEq)]
pub struct BomLine {
    pub sku: String,
    pub name: String,
    pub qty: usize,
    pub group: String,
    pub color: [f32; 3],
    pub material: Option<String>,
    pub density_kg_m3: Option<f64>,
    pub size_mm: Option<[f32; 3]>,
    pub catalog: Option<crate::assembly::CatalogPart>,
    pub frames: Vec<String>,
    pub part_ids: Vec<String>,
    pub body_names: Vec<String>,
    pub units: Vec<Vec<String>>,
    pub weighed: usize,
    pub weighed_g: f64,
    pub unbounded: usize,
    pub mass_g: Option<f64>,
}

impl BomLine {
    pub fn total_mass_g(&self) -> Option<f64> {
        (self.qty > 0 && self.weighed == self.qty).then_some(self.weighed_g)
    }

    pub fn mass_text(&self) -> Option<(Option<String>, String)> {
        let total = crate::assembly::format_mass(self.total_mass_g()?)?;
        let each = self.mass_g.filter(|_| self.qty > 1).and_then(crate::assembly::format_mass).map(|m| format!("{m} each"));
        Some((each, total))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum MassStatus {
    #[default]
    Nothing,
    NoCli,
    Moving,
    Weighing,
    /// Weighed, at this time of the motion (none for a model that does not move).
    Done(Option<f64>),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartMass {
    pub mass_g: f64,
    pub center_mm: Option<[f64; 3]>,
    pub rough: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MassSummary {
    pub parts: usize,
    pub weighed: usize,
    pub weighed_g: f64,
    pub unbounded: usize,
    pub undrawn: usize,
    pub rough: usize,
    pub center_mm: Option<[f64; 3]>,
}

impl MassSummary {
    pub fn total_g(&self) -> Option<f64> {
        (self.parts > 0 && self.weighed == self.parts).then_some(self.weighed_g)
    }
}

pub fn mass_label<'a>(status: &MassStatus, lines: impl IntoIterator<Item = &'a BomLine>, undrawn: usize) -> Option<String> {
    match status {
        MassStatus::Nothing | MassStatus::NoCli | MassStatus::Moving => None,
        MassStatus::Weighing => Some("Weighing…".into()),
        MassStatus::Failed(_) => Some("Mass unknown".into()),
        MassStatus::Done(_) => {
            let (parts, weighed, unbounded, g) = lines.into_iter().fold((undrawn, 0, 0, 0.0), |(p, w, u, g), l| (p + l.qty, w + l.weighed, u + l.unbounded, g + l.weighed_g));
            match weighed {
                0 if parts > 0 && unbounded == parts => Some("Unbounded".into()),
                0 if parts > 0 && (unbounded > 0 || undrawn > 0) => Some("Mass unknown".into()),
                0 if parts > 0 => Some("No densities".into()),
                0 => None,
                w if w == parts => crate::assembly::format_mass(g),
                w => crate::assembly::format_mass(g).map(|m| format!("{m} ({w}/{parts} parts)")),
            }
        }
    }
}

/// A product's mass, unless one of its bodies is unweighed or it has bodies the view does not draw.
fn mass_of(a: &Assembly, masses: &HashMap<String, PartMass>, ids: &[String]) -> Option<f64> {
    let undrawn = !a.undrawn.is_empty() && ids.iter().any(|id| a.part(id).and_then(|p| p.product.as_ref()).is_some_and(|pr| !pr.undrawn.is_empty()));
    if ids.is_empty() || undrawn {
        return None;
    }
    ids.iter().map(|id| masses.get(id).map(|m| m.mass_g)).sum()
}

fn products_in<'a>(a: &'a Assembly, focus: Option<&str>) -> HashSet<&'a str> {
    a.parts.iter().filter(|p| focus.is_none_or(|f| f == p.subsystem)).filter_map(|p| p.product.as_ref().map(|pr| pr.id.as_str())).collect()
}

/// The focus's own bodies and every body of a product it holds.
fn counted<'a>(a: &'a Assembly, focus: Option<&'a str>) -> impl Iterator<Item = &'a Part> {
    let products = products_in(a, focus);
    a.parts.iter().filter(move |p| focus.is_none_or(|f| f == p.subsystem) || p.product.as_ref().is_some_and(|pr| products.contains(pr.id.as_str())))
}

fn undrawn_counted<'a>(a: &'a Assembly, focus: Option<&str>) -> Vec<&'a Undrawn> {
    let products = products_in(a, focus);
    a.undrawn.iter().filter(|u| focus.is_none_or(|f| f == u.subsystem) || u.product.as_deref().is_some_and(|pr| products.contains(pr))).collect()
}

/// Every body and undrawn part in focus. The centre of mass needs every weighed body's centre.
pub fn mass_summary(a: &Assembly, focus: Option<&str>, masses: &HashMap<String, PartMass>, unbounded: &HashSet<String>) -> MassSummary {
    let mut sum = MassSummary::default();
    let mut moment = [0.0; 3];
    let mut centred = true;
    sum.undrawn = undrawn_counted(a, focus).len();
    sum.parts += sum.undrawn;
    for p in counted(a, focus) {
        sum.parts += 1;
        let Some(m) = masses.get(&p.id) else {
            if unbounded.contains(&p.id) {
                sum.unbounded += 1;
            }
            continue;
        };
        sum.weighed += 1;
        sum.weighed_g += m.mass_g;
        sum.rough += usize::from(m.rough);
        match m.center_mm {
            Some(c) => (0..3).for_each(|k| moment[k] += m.mass_g * c[k]),
            None => centred &= m.mass_g == 0.0,
        }
    }
    if sum.total_g().is_some_and(|g| g > 0.0) && centred {
        sum.center_mm = Some(moment.map(|v| v / sum.weighed_g));
    }
    sum
}

pub fn filter_bom<'a>(bom: &'a [BomLine], query: &str) -> Vec<(usize, &'a BomLine)> {
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if tokens.is_empty() {
        return bom.iter().enumerate().collect();
    }
    bom.iter()
        .enumerate()
        .filter(|(_, line)| {
            let name = line.name.to_lowercase();
            let group = line.group.to_lowercase();
            let sku = line.sku.to_lowercase();
            let meta = crate::assembly::format_material_meta(line.material.as_deref(), line.density_kg_m3).map(|m| m.to_lowercase());
            let catalog: Vec<String> = line
                .catalog
                .iter()
                .flat_map(|c| [&c.mpn, &c.manufacturer, &c.supplier, &c.name])
                .flatten()
                .chain(&line.frames)
                .chain(&line.body_names)
                .map(|t| t.to_lowercase())
                .collect();
            let mut lower_paths: Option<Vec<String>> = None;
            tokens.iter().all(|tok| {
                name.contains(tok)
                    || group.contains(tok)
                    || sku.contains(tok)
                    || meta.as_deref().is_some_and(|m| m.contains(tok))
                    || catalog.iter().any(|c| c.contains(tok))
                    || lower_paths.get_or_insert_with(|| line.part_ids.iter().map(|id| id.to_lowercase()).collect()).iter().any(|id| id.contains(tok))
            })
        })
        .collect()
}

impl AppState {
    pub fn bom(&self) -> &[BomLine] {
        self.bom.get_or_init(|| self.make_bom())
    }

    fn make_bom(&self) -> Vec<BomLine> {
        let mut lines: Vec<BomLine> = Vec::new();
        let mut by_sku: HashMap<&str, usize> = HashMap::new();
        let mut unit_at: Vec<HashMap<&str, usize>> = Vec::new();
        for p in counted(&self.assembly, self.scope_id()) {
            let unit = p.product.as_ref().map_or(p.id.as_str(), |pr| pr.id.as_str());
            let catalog = p.product.as_ref().map(|pr| &pr.catalog).or(p.catalog.as_ref());
            match by_sku.get(p.sku.as_str()) {
                Some(&i) => {
                    let l = &mut lines[i];
                    if l.material != p.material {
                        l.material = None;
                    }
                    if !crate::assembly::same_density(l.density_kg_m3, p.density_kg_m3) {
                        l.density_kg_m3 = None;
                    }
                    if l.catalog.as_ref() != catalog {
                        l.catalog = None;
                    }
                    for f in &p.frames {
                        if !l.frames.contains(f) {
                            l.frames.push(f.clone());
                        }
                    }
                    l.part_ids.push(p.id.clone());
                    if let Some(b) = &p.body_name
                        && !l.body_names.contains(b)
                    {
                        l.body_names.push(b.clone());
                    }
                    match unit_at[i].get(unit) {
                        Some(&u) => l.units[u].push(p.id.clone()),
                        None => {
                            unit_at[i].insert(unit, l.units.len());
                            l.units.push(vec![p.id.clone()]);
                        }
                    }
                }
                None => {
                    by_sku.insert(&p.sku, lines.len());
                    unit_at.push(HashMap::from([(unit, 0)]));
                    lines.push(BomLine {
                        sku: p.sku.clone(),
                        name: p.name.clone(),
                        qty: 0,
                        group: if p.group.is_empty() { self.subsystem(&p.subsystem).map_or_else(|| p.subsystem.clone(), |s| s.name.clone()) } else { p.group.clone() },
                        color: p.color,
                        material: p.material.clone(),
                        density_kg_m3: p.density_kg_m3,
                        size_mm: p.size_mm,
                        catalog: catalog.cloned(),
                        frames: p.frames.clone(),
                        part_ids: vec![p.id.clone()],
                        body_names: p.body_name.iter().cloned().collect(),
                        units: vec![vec![p.id.clone()]],
                        weighed: 0,
                        weighed_g: 0.0,
                        unbounded: 0,
                        mass_g: None,
                    });
                }
            }
        }
        for l in &mut lines {
            l.qty = l.units.len();
            let mut each: Option<Option<f64>> = None;
            for u in &l.units {
                let mass = self.mass_of(u);
                match mass {
                    Some(m) => {
                        l.weighed += 1;
                        l.weighed_g += m;
                    }
                    None => l.unbounded += usize::from(u.iter().any(|id| self.part_mass(id).is_none() && self.unbounded_parts.contains(id))),
                }
                each = Some(match each {
                    None => mass,
                    Some(e) => e.zip(mass).filter(|&(a, b)| (a - b).abs() <= 1e-6 * a.abs().max(b.abs())).map(|(a, _)| a),
                });
            }
            l.mass_g = each.flatten();
        }
        let mut order: HashMap<String, usize> = HashMap::new();
        for l in &lines {
            let n = order.len();
            order.entry(l.group.clone()).or_insert(n);
        }
        lines.sort_by_key(|l| if l.group == crate::assembly::FASTENERS { usize::MAX } else { order.get(&l.group).copied().unwrap_or(0) });
        lines
    }

    pub fn set_masses(&mut self, status: MassStatus, masses: HashMap<String, PartMass>, unbounded: HashSet<String>) {
        self.mass_status = status;
        self.masses = masses;
        self.unbounded_parts = unbounded;
        self.bom = OnceCell::new();
    }

    pub fn part_mass(&self, id: &str) -> Option<&PartMass> {
        self.masses.get(id)
    }

    pub fn mass_of(&self, ids: &[String]) -> Option<f64> {
        mass_of(&self.assembly, &self.masses, ids)
    }

    pub fn undrawn_alone(&self) -> usize {
        undrawn_counted(&self.assembly, self.scope_id()).iter().filter(|u| u.product.is_none()).count()
    }

    pub fn selected_unit(&self) -> Vec<String> {
        self.selection.as_ref().map(|s| self.assembly.unit(&s.part_id)).unwrap_or_default()
    }

    pub fn mass_summary(&self) -> MassSummary {
        mass_summary(&self.assembly, self.scope_id(), &self.masses, &self.unbounded_parts)
    }

    pub fn set_model_checks(&mut self, checks: Vec<CheckRun>) {
        self.checks.retain(|c| c.source != CheckSource::Model);
        self.checks.extend(checks.into_iter().map(|c| CheckRun { source: CheckSource::Model, ..c }));
    }

    pub fn checks_in_scope(&self) -> Vec<&CheckRun> {
        self.checks.iter().rev().filter(|c| c.subsystem.as_deref().is_none_or(|s| self.in_scope(s))).collect()
    }
}
