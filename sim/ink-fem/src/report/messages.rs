use super::{Buckle, Report, SurfaceMeasure};
use crate::cells::MIN_FRACTION;
use ink_core::V3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Subject {
    Load(usize),
    Fix(usize),
}

impl Subject {
    pub(crate) fn in_bounds(self, loads: usize, fixes: usize) -> bool {
        match self {
            Subject::Load(i) => i < loads,
            Subject::Fix(i) => i < fixes,
        }
    }

    pub(crate) fn resolve<'a>(self, loads: &'a [&str], fixes: &'a [&str]) -> Option<&'a str> {
        match self {
            Subject::Load(i) => loads.get(i).copied(),
            Subject::Fix(i) => fixes.get(i).copied(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NamedMessage {
    parts: Vec<MessagePart>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum MessagePart {
    Text(String),
    Subject(Subject),
}

impl NamedMessage {
    pub(crate) fn with_subject(before: impl Into<String>, subject: Subject, after: impl Into<String>) -> Self {
        Self { parts: vec![MessagePart::Text(before.into()), MessagePart::Subject(subject), MessagePart::Text(after.into())] }
    }

    pub(crate) fn with_two(before: impl Into<String>, a: Subject, mid: impl Into<String>, b: Subject, after: impl Into<String>) -> Self {
        Self { parts: vec![MessagePart::Text(before.into()), MessagePart::Subject(a), MessagePart::Text(mid.into()), MessagePart::Subject(b), MessagePart::Text(after.into())] }
    }

    pub fn render(&self, loads: &[&str], fixes: &[&str]) -> String {
        let mut out = String::new();
        for p in &self.parts {
            match p {
                MessagePart::Text(t) => out.push_str(t),
                MessagePart::Subject(s) => out.push_str(s.resolve(loads, fixes).unwrap_or("")),
            }
        }
        out
    }

    pub fn in_bounds(&self, loads: usize, fixes: usize) -> bool {
        self.parts.iter().all(|p| match p {
            MessagePart::Text(_) => true,
            MessagePart::Subject(s) => s.in_bounds(loads, fixes),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Actor {
    Load { index: usize, heat: bool },
    Film(usize),
    Gravity,
}

impl Actor {
    fn in_bounds(&self, loads: usize, fixes: usize) -> bool {
        match self {
            Self::Load { index, .. } => *index < loads,
            Self::Film(fix) => *fix < fixes,
            Self::Gravity => true,
        }
    }

    fn describe(&self, load_name: &dyn Fn(usize) -> String, fix_name: &dyn Fn(usize) -> String) -> String {
        match self {
            Self::Load { index, heat } => format!("{} '{}'", if *heat { "source" } else { "load" }, load_name(*index)),
            Self::Film(fix) => format!("film '{}'", fix_name(*fix)),
            Self::Gravity => "gravity".to_string(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HeldIssue {
    AbsorbedActed { fix: usize, at: V3, by: Actor, refine: f64 },
    DroppedActed { fix: usize, at: V3, by: Actor },
    SliverActed { fix: usize, at: V3, by: Actor },
    LipActed { fix: usize, thin: f64, at: V3, area: f64, limit: f64, two_cells: f64, within: bool, by: Actor },
    AbsorbedSlivers { fix: usize, volume: f64, cells: usize, at: V3 },
}

fn lip_told(fix: &str, thin: f64, at: V3, area: f64, than: &str, limit: f64) -> String {
    format!(
        "fix '{fix}' leaves free material {thin:.3e} mm thick between its edge and the part's face near {at:?} mm (over {area:.3e} mm^2 of its edge), thinner than a {than} of the cells there ({limit:.4} mm)"
    )
}

fn lip_write(two_cells: f64) -> String {
    format!(
        "write the hold's region out to the part's face, or leave at least two cells ({two_cells:.4} mm) of free material between its edge and the face, or refine (res r) until the lip is two cells thick"
    )
}

impl HeldIssue {
    fn in_bounds(&self, loads: usize, fixes: usize) -> bool {
        match self {
            Self::AbsorbedActed { fix, by, .. } | Self::DroppedActed { fix, by, .. } | Self::SliverActed { fix, by, .. } | Self::LipActed { fix, by, .. } => {
                *fix < fixes && by.in_bounds(loads, fixes)
            }
            Self::AbsorbedSlivers { fix, .. } => *fix < fixes,
        }
    }

    pub(crate) fn describe(&self, load_name: &dyn Fn(usize) -> String, fix_name: &dyn Fn(usize) -> String) -> String {
        match self {
            Self::AbsorbedActed { fix, at, by, refine } => format!(
                "fix '{}' drops or absorbs free material under {}% of a cell near {at:?} mm, and {} acts on it: the cells cannot carry what it puts there, so the study is not settled. To settle it, write the hold's region out to the part's face, or refine (res r) to at least {refine:.4} mm",
                fix_name(*fix),
                100.0 * MIN_FRACTION,
                by.describe(load_name, fix_name),
            ),
            Self::DroppedActed { fix, at, by } => format!(
                "fix '{}' drops free material under {}% of a cell near {at:?} mm, and {} acts on it: the cells cannot carry what it puts there, so the study is not settled. To settle it, write the hold's region out to the part's face, or refine (res r)",
                fix_name(*fix),
                100.0 * MIN_FRACTION,
                by.describe(load_name, fix_name),
            ),
            Self::SliverActed { fix, at, by } => format!(
                "fix '{}' leaves a free sliver near {at:?} mm, and {} acts on it: the cells cannot carry what it puts there, so the study is not settled. To settle it, write the hold's region out to the part's face, or refine (res r)",
                fix_name(*fix),
                by.describe(load_name, fix_name),
            ),
            Self::LipActed { fix, thin, at, area, limit, two_cells, within, by } => {
                let (than, acts, what) = if *within { ("cell", "acts within it", "what is spread through it") } else { ("sample", "acts on it", "what it puts there") };
                format!(
                    "{}, and {} {acts}: the cells cannot carry {what}, so the study is not settled. To settle it, {}",
                    lip_told(&fix_name(*fix), *thin, *at, *area, than, *limit),
                    by.describe(load_name, fix_name),
                    lip_write(*two_cells)
                )
            }
            Self::AbsorbedSlivers { fix, volume, cells, at } => format!(
                "fix '{}' and the fixes beside it also hold {volume:.3e} mm^3 of free material, in {cells} cells near {at:?} mm: free slivers under {}% of a cell with no free material beside them, which the cells cannot carry (as material that thin is dropped), so the study reads as if they were held. Write the hold's region out to the part's face, or refine (res r)",
                fix_name(*fix),
                100.0 * MIN_FRACTION
            ),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) enum Warning {
    Plain(String),
    ContactCorner { fix: usize, area: f64, owners: Vec<usize> },
    IdleLip { fix: usize, thin: f64, at: V3, area: f64, limit: f64, two_cells: f64, held_by: Option<usize> },
    Held(HeldIssue),
    LoadInsideFix { load: usize, heat: bool, share: f64 },
    LoadNearSupport { load: usize, share: f64, margin: f64 },
    UnseenMeasure { measure: usize },
    PressureLost { load: usize, lost: f64, all: f64, solved: bool },
    BucklingUnresolved,
}

impl Warning {
    pub(super) fn in_bounds(&self, loads: usize, fixes: usize, measures: usize) -> bool {
        match self {
            Self::Plain(_) | Self::BucklingUnresolved => true,
            Self::ContactCorner { fix, owners, .. } => *fix < fixes && owners.iter().all(|&j| j < fixes),
            Self::IdleLip { fix, held_by, .. } => *fix < fixes && held_by.is_none_or(|j| j < fixes),
            Self::Held(issue) => issue.in_bounds(loads, fixes),
            Self::LoadInsideFix { load, .. } | Self::LoadNearSupport { load, .. } | Self::PressureLost { load, .. } => *load < loads,
            Self::UnseenMeasure { measure } => *measure < measures,
        }
    }

    pub(crate) fn render(&self, loads: &[&str], fixes: &[&str], measures: &[SurfaceMeasure], buckle: Option<&Buckle>) -> String {
        let load_name = |i: usize| loads.get(i).copied().unwrap_or("").to_string();
        let fix_name = |i: usize| fixes.get(i).copied().unwrap_or("").to_string();
        match self {
            Self::Plain(s) => s.clone(),
            Self::ContactCorner { fix, area, owners } => {
                let mut names: Vec<&str> = owners.iter().filter_map(|&j| fixes.get(j).copied()).collect();
                names.sort_unstable();
                names.dedup();
                format!(
                    "contact '{}' leaves {area:.4} mm^2 of the faces it takes in at a corner to the fix whose face they are ({}), holding its own face there",
                    fix_name(*fix),
                    names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ")
                )
            }
            Self::IdleLip { fix, thin, at, area, limit, two_cells, held_by } => {
                let lip = lip_told(&fix_name(*fix), *thin, *at, *area, "sample", *limit);
                let write = lip_write(*two_cells);
                match held_by {
                    Some(other) => format!(
                        "{lip}, which fix '{}' holds: the two fixes are that far apart, and what passes between them through it is not resolved. To be rid of it, {write}",
                        fix_name(*other)
                    ),
                    None => format!("{lip}: no load or film acts on it, so it idles, read as the cells can. To be rid of it, {write}"),
                }
            }
            Self::Held(issue) => issue.describe(&load_name, &fix_name),
            Self::LoadInsideFix { load, heat, share } => {
                let what = if *heat { "source" } else { "load" };
                format!(
                    "{what} '{}': {:.0}% of it lies inside a fix's region, which holds that material still: that share goes \
                     straight into the fix's reaction and loads nothing else. Move the {what}'s region off the fix if it is to load the part",
                    load_name(*load),
                    share * 100.0
                )
            }
            Self::LoadNearSupport { load, share, margin } => format!(
                "load '{}': {:.0}% of it lies within the support margin ({margin} mm of a fix): the stress it causes there is \
                 left out of the peak stress and the claims on it (max_von_mises_near_supports_mpa reads it); \
                 set a smaller (support-margin mm) to count it, or model the support's contact",
                load_name(*load),
                share * 100.0
            ),
            Self::UnseenMeasure { measure } => format!(
                "{}: its claims are unknown. Refine (res r), or give the region faces the cells hold",
                measures.get(*measure).and_then(SurfaceMeasure::unseen).unwrap_or_default()
            ),
            Self::PressureLost { load, lost, all, solved } => format!(
                "load '{}' (a pressure): {lost:.3} N of its {all:.3} N, over facets of the part's surface no cell holds, was not applied: the study \
                 {} less load than written. Refine (res r), or press faces the cells hold",
                load_name(*load),
                if *solved { "solved the part under" } else { "applies" }
            ),
            Self::BucklingUnresolved => format!(
                "buckling not resolved: {}",
                buckle.and_then(|b| b.failure.as_deref()).unwrap_or("the eigensolver gave no factor. Refine (res r) or check the supported whole part")
            ),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum Incomplete {
    NoFreeLoad { load: usize },
    Separation(String),
    Pressure { applied: usize, at: V3, lost: f64, variation: f64, meant: f64 },
    DuplicateCut { fix: usize },
    SharedHold { fixes: [usize; 2], at: V3 },
    Held(HeldIssue),
}

impl Incomplete {
    pub(super) fn in_bounds(&self, loads: usize, fixes: usize, applied: usize) -> bool {
        match self {
            Self::NoFreeLoad { load } => *load < loads,
            Self::Separation(_) => true,
            Self::Pressure { applied: i, .. } => *i < applied,
            Self::DuplicateCut { fix } => *fix < fixes,
            Self::SharedHold { fixes: [a, b], .. } => *a < fixes && *b < fixes,
            Self::Held(held) => held.in_bounds(loads, fixes),
        }
    }

    pub fn reason(&self, report: &Report) -> String {
        self.reason_with(report, &|i| report.reactions.get(i).map_or_else(String::new, |r| r.0.clone()))
    }

    pub fn reason_with(&self, report: &Report, name: &dyn Fn(usize) -> String) -> String {
        match self {
            Self::NoFreeLoad { load } => {
                let name = report.load_spread.get(*load).map_or("", |l| l.0.as_str());
                let body = report.applied.len().saturating_sub(report.load_spread.len());
                let force = report.applied.get(body + load).map(|(_, f)| ink_core::v3::norm(*f)).filter(|&n| n > 0.).map_or_else(String::new, |n| format!(" ({n} N)"));
                format!("load '{name}'{force} does not reach the free part. Check whether it lies entirely inside a fix. Put it on a free face or remove it from this study")
            }
            Self::Separation(reason) => reason.clone(),
            Self::Held(held) => held.describe(&|i| report.load_spread.get(i).map_or_else(String::new, |l| l.0.clone()), name),
            Self::Pressure { applied, at, lost, variation, meant } => format!(
                "pressure load '{}' near {at:?} mm: on this facet {lost:.4e} N missed the cells and pressure variation between samples allows another {variation:.4e} N, against {meant:.4e} N of sampled magnitude (fraction {:.5}). Refine (res r) across the loaded surface",
                report.applied.get(*applied).map_or("", |a| a.0.as_str()),
                if *meant > 0.0 { (lost + variation) / meant } else { f64::INFINITY }
            ),
            Self::DuplicateCut { fix } => {
                format!("fix '{}' holds the same cut as a declared mirror. Remove the leftover fix, or mark it (support) if it is a physical restraint", name(*fix))
            }
            Self::SharedHold { fixes: [a, b], at } => format!(
                "fixes '{}' and '{}' hold different axes of the same material near {at:?} mm, and one of them moves it with a free motion (a pivot or a slide): \
                 the solver does not couple the two there, so the study is not settled. Hold those axes with one fix, or keep the regions apart",
                name(*a),
                name(*b)
            ),
        }
    }
}
