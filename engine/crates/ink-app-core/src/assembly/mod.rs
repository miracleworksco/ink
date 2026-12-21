use std::collections::HashMap;
use std::path::PathBuf;

pub use ink_viewport::ink_open::{CatalogPart, Product};

mod find;
mod format;
mod labels;
mod parts;

pub(crate) use format::same_density;
pub use format::{catalog_label, format_density_meta, format_mass, format_material_meta, summarize_frames};
pub use labels::{from_labels, path_prefix};
pub use parts::{from_parts, from_placed_parts};

#[cfg(test)]
use labels::unnumbered;
#[cfg(test)]
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Assembly {
    pub name: String,
    pub file: PathBuf,
    pub subsystems: Vec<SubsystemInfo>,
    pub parts: Vec<Part>,
    pub time_span: (f64, f64),
    pub bounds: Option<([f32; 3], [f32; 3])>,
    pub sources: Option<u128>,
    pub what: String,
    pub undrawn: Vec<Undrawn>,
    /// The studies forces can be drawn from, as `ink solve --study` names them.
    pub studies: Vec<String>,
    /// O(1) lookup by `Part::id` when `parts.len() == part_index.len()`.
    pub(crate) part_index: HashMap<String, usize>,
    /// O(1) lookup by `Product::id` when `parts.len() == product_indexed_len`.
    pub(crate) product_index: HashMap<String, Vec<usize>>,
    pub(crate) product_indexed_len: usize,
}

impl PartialEq for Assembly {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.file == other.file
            && self.subsystems == other.subsystems
            && self.parts == other.parts
            && self.time_span == other.time_span
            && self.bounds == other.bounds
            && self.sources == other.sources
            && self.what == other.what
            && self.undrawn == other.undrawn
            && self.studies == other.studies
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Undrawn {
    pub path: String,
    pub subsystem: String,
    pub product: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubsystemInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: String,
    pub path: String,
    pub name: String,
    pub body_name: Option<String>,
    pub material: Option<String>,
    pub density_kg_m3: Option<f64>,
    pub sku: String,
    pub subsystem: String,
    pub color: [f32; 3],
    pub group: String,
    pub size_mm: Option<[f32; 3]>,
    pub catalog: Option<CatalogPart>,
    pub frames: Vec<String>,
    pub placed_on: Vec<String>,
    pub product: Option<Product>,
}

impl Assembly {
    pub fn empty() -> Assembly {
        Assembly {
            name: String::new(),
            file: PathBuf::new(),
            subsystems: Vec::new(),
            parts: Vec::new(),
            time_span: (0.0, 0.0),
            bounds: None,
            sources: None,
            what: String::new(),
            undrawn: Vec::new(),
            studies: Vec::new(),
            part_index: HashMap::new(),
            product_index: HashMap::new(),
            product_indexed_len: 0,
        }
    }

    /// The native timeline is available only for a nonempty interval.
    pub fn playback_span(&self) -> Option<[f64; 2]> {
        let (start, end) = self.time_span;
        (start.is_finite() && end.is_finite() && end > start).then_some([start, end])
    }

    pub fn moment(&self, t: f64) -> Option<f64> {
        self.playback_span().map(|[lo, hi]| if t.is_finite() { t.clamp(lo, hi) } else { lo })
    }

    pub fn part(&self, id: &str) -> Option<&Part> {
        if self.part_index.len() == self.parts.len() {
            return self.part_index.get(id).and_then(|&idx| self.parts.get(idx)).filter(|p| p.id == id);
        }
        self.parts.iter().find(|p| p.id == id)
    }

    pub(super) fn product_part_ids(&self, product_id: &str) -> Vec<String> {
        if self.product_indexed_len == self.parts.len() {
            let Some(indices) = self.product_index.get(product_id) else {
                return Vec::new();
            };
            let indexed: Option<Vec<String>> =
                indices.iter().map(|&i| self.parts.get(i).filter(|p| p.product.as_ref().is_some_and(|q| q.id == product_id)).map(|p| p.id.clone())).collect();
            if let Some(ids) = indexed {
                return ids;
            }
        }
        self.parts.iter().filter(|p| p.product.as_ref().is_some_and(|q| q.id == product_id)).map(|p| p.id.clone()).collect()
    }

    pub fn unit(&self, id: &str) -> Vec<String> {
        match self.part(id) {
            Some(Part { product: Some(pr), .. }) => self.product_part_ids(&pr.id),
            Some(p) => vec![p.id.clone()],
            None => Vec::new(),
        }
    }

    pub fn frame_path(&self, ids: &[String]) -> Option<String> {
        let parts: Vec<&Part> = ids.iter().filter_map(|id| self.part(id)).collect();
        if let [one] = parts.as_slice() {
            return Some(one.path.clone());
        }
        let common = common_path(parts.iter().map(|p| p.path.as_str()))?;
        let under = |p: &Part| ink_viewport::path_matches(&p.path, &common);
        (parts.iter().all(|p| under(p)) && self.parts.iter().filter(|p| under(p)).count() == parts.len()).then_some(common)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: String,
    pub ids: Vec<String>,
}

pub fn path_of(id: &str) -> &str {
    id.split('#').next().unwrap_or(id)
}

fn common_path<'a>(paths: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut paths = paths.into_iter();
    let first = paths.next()?;
    let words_end: Vec<usize> = first.match_indices('/').map(|(i, _)| i).chain([first.len()]).collect();
    let mut end = first.len();
    for p in paths {
        end = words_end.iter().copied().filter(|&k| k <= end && p.starts_with(&first[..k]) && matches!(p.as_bytes().get(k), None | Some(b'/'))).max().unwrap_or(0);
    }
    Some(if end == 0 { first.to_string() } else { first[..end].to_string() })
}

pub const WHOLE: &str = "assembly";

pub const FASTENERS: &str = "Fasteners";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlacedPart {
    pub path: String,
    pub body: u32,
    pub body_name: Option<String>,
    pub def_key: Option<String>,
    pub local_size: [f32; 3],
    pub material: Option<String>,
    pub density_kg_m3: Option<f64>,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub color: [f32; 3],
    pub catalog: Option<CatalogPart>,
    pub frames: Vec<String>,
    pub placed_on: Vec<String>,
    pub product: Option<Product>,
}

fn title_case(id: &str) -> String {
    if id.len() <= 2 && id.chars().all(|c| c.is_ascii_alphabetic()) {
        return id.to_uppercase();
    }
    let words = id.replace(['_', '-'], " ");
    let mut c = words.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

#[cfg(test)]
pub(crate) fn test_robot() -> Assembly {
    let labels: Vec<String> = [
        "root/drivetrain/rail-1",
        "root/drivetrain/rail-2",
        "root/drivetrain/wheel-1",
        "root/drivetrain/wheel-2",
        "root/drivetrain/wheel-3",
        "root/drivetrain/wheel-4",
        "root/intake/roller-1",
        "root/intake/roller-2",
        "root/elevator/carriage",
        "root/arm/beam",
        "root/arm/claw-roller",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut a = from_labels(Path::new("ridgeback.ink"), &labels, Some((0.0, 4.0)));
    a.bounds = Some(([-100.0, -50.0, 0.0], [100.0, 50.0, 200.0]));
    a.what = "root".into();
    a
}

#[cfg(test)]
mod label_tests;

#[cfg(test)]
mod find_tests;

#[cfg(test)]
mod mass_tests;
