//! Versioned manufacturing intent. Coordinates are in the Ink model, except
//! the park position, which belongs to the machine. No firmware text is input.
mod compile;
mod policy;
mod region;
mod scene;
pub use region::{Bodies, Direction, Mask, Region, Shape, Spine};

use crate::{
    InfillPattern, MaterialSpec, Result, SliceConfig, SlicerError,
    ops::Point,
    supports::{SupportConfig, SupportMode},
};
pub use compile::Manufacturing;
pub use scene::Evidence;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    #[serde(default, deserialize_with = "unique_regions")]
    #[schemars(with = "BTreeMap<String, Region>")]
    pub regions: BTreeMap<String, Region>,
    pub directives: Vec<Directive>,
    #[serde(skip)]
    pub bodies: Bodies,
}

// Deserializing directly to a map would silently replace an earlier volume
// with the same name, changing every claim on it.
fn unique_regions<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, Region>, D::Error> {
    struct Regions;
    impl<'de> serde::de::Visitor<'de> for Regions {
        type Value = BTreeMap<String, Region>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("unique region names")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut regions = BTreeMap::new();
            while let Some((key, value)) = map.next_entry()? {
                if regions.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate region name"));
                }
            }
            Ok(regions)
        }
    }
    d.deserialize_map(Regions)
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            version: 1,
            regions: BTreeMap::new(),
            directives: vec![],
            bodies: Bodies::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Volume {
    pub min: Point,
    pub max: Point,
}

impl Volume {
    pub(crate) fn contains(&self, p: Point) -> bool {
        (0..3).all(|i| self.min[i] <= p[i] && p[i] <= self.max[i])
    }
    pub(crate) fn overlaps(self, b: Self) -> bool {
        (0..3).all(|i| self.min[i] < b.max[i] && b.min[i] < self.max[i])
    }
    fn valid(self) -> bool {
        (0..3).all(|i| {
            self.min[i].is_finite() && self.max[i].is_finite() && self.min[i] < self.max[i]
        })
    }
    fn translated(self, d: Point) -> Self {
        let add = |p: Point| std::array::from_fn(|i| p[i] + d[i]);
        Self {
            min: add(self.min),
            max: add(self.max),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Directive {
    Shell {
        region: String,
        #[schemars(range(min = 1, max = 20))]
        walls: usize,
    },
    Fill {
        region: String,
        field: Field,
        #[schemars(range(min = 0, max = 1))]
        density: f64,
    },
    Finish {
        surface: String,
        method: Finish,
    },
    Reinforce {
        region: String,
        direction: Direction,
        #[schemars(range(min = 1, max = 1024))]
        budget: usize,
        layer: usize,
    },
    Support {
        region: String,
        strategy: Strategy,
    },
    Material {
        region: String,
        assignment: Assignment,
    },
    Reserve {
        volume: String,
        purpose: Purpose,
    },
    Insert {
        component: String,
        window: Window,
    },
    CustomPath {
        region: String,
        material: Material,
        section: Section,
        backing: Backing,
        purpose: String,
        after_layer: usize,
        points: Vec<Point>,
    },
}
macro_rules! choices {
    ($name:ident { $($v:ident),+ }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($v),+ }
    }
}
choices!(Pause {
    Bambu,
    Klipper,
    Marlin
});
choices!(Material { Pla, Petg, Abs });
choices!(Purpose {
    Channel,
    Void,
    Corridor,
    KeepOut
});
choices!(Field { Gyroid, Cubic });
choices!(Backing {
    Bed,
    Continuous,
    Anchors
});
choices!(Closure { Seal, Avoid });
choices!(Interface {
    Bond,
    Breakaway,
    Interlock
});

impl Pause {
    pub(crate) fn command(self) -> &'static str {
        match self {
            Self::Bambu => "M400 U1",
            Self::Klipper => "PAUSE",
            Self::Marlin => "M0",
        }
    }
}
impl Material {
    fn spec(self) -> MaterialSpec {
        match self {
            Self::Pla => MaterialSpec::pla(),
            Self::Petg => MaterialSpec::petg(),
            Self::Abs => MaterialSpec::abs(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Finish {
    Planar,
    Conformal {
        #[schemars(range(min = 1, max = 2))]
        passes: usize,
        grain_deg: Option<f64>,
        after_layer: Option<usize>,
    },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Section {
    Fused { width: f64, height: f64 },
    Suspended { diameter: f64 },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub material: Material,
    pub tool: usize,
    pub interface: Interface,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Strategy {
    Auto,
    Designed,
    Hybrid,
    Forbidden,
    Material { assignment: Assignment },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub after_layer: usize,
    pub before_layer: usize,
    pub envelope: String,
    pub access: String,
    pub park_mm: Point,
    pub pause: Pause,
    pub closure: Closure,
}

fn invalid(s: impl Into<String>) -> SlicerError {
    SlicerError::InvalidConfig(s.into())
}

impl Recipe {
    pub fn schema() -> schemars::Schema {
        schemars::schema_for!(Self)
    }
    pub fn from_json(input: &str) -> Result<Self> {
        let r: Self =
            serde_json::from_str(input).map_err(|e| invalid(format!("directives: {e}")))?;
        r.validate()?;
        Ok(r)
    }
    fn validate(&self) -> Result<()> {
        if self.version != 1
            || self
                .regions
                .iter()
                .any(|(id, _)| id.trim().is_empty() || id == "part")
        {
            return Err(invalid("expected version 1 and valid named volumes"));
        }
        let mut masks = BTreeMap::new();
        for (id, r) in &self.regions {
            if !r.needs_body() || !self.bodies.0.is_empty() {
                masks.insert(id.clone(), r.resolve(&self.bodies, [0.; 3])?);
            }
        }
        let mut claims: Vec<(&str, &str)> = vec![];
        let mut ids = std::collections::HashSet::new();
        for d in &self.directives {
            use Directive::*;
            match d {
                Shell { walls, .. } if !(1..=20).contains(walls) => {
                    return Err(invalid("invalid wall count"));
                }
                Fill { density, .. } if !(0.0..=1.).contains(density) => {
                    return Err(invalid("invalid density"));
                }
                Reinforce {
                    budget, direction, ..
                } if !(1..=1024).contains(budget) || !direction.valid() => {
                    return Err(invalid("invalid reinforcement field or budget"));
                }
                Finish {
                    method: self::Finish::Conformal { passes, .. },
                    ..
                } if !(1..=2).contains(passes) => return Err(invalid("invalid pass count")),
                _ => {}
            }
            let (role, id) = match d {
                Shell { region, .. } => ("shell", region),
                Fill { region, .. } => ("fill", region),
                Finish { surface, .. } => ("finish", surface),
                Support { region, .. } => ("support", region),
                Material { region, .. } => ("material", region),
                Reinforce { region, .. } | CustomPath { region, .. } => ("path", region),
                Reserve { volume, .. } => ("reserve", volume),
                Insert {
                    component,
                    window: w,
                } => {
                    if component.trim().is_empty()
                        || !ids.insert(component)
                        || w.after_layer >= w.before_layer
                        || !self.regions.contains_key(&w.access)
                        || !self.regions.contains_key(&w.envelope)
                        || !w.park_mm.iter().all(|x| x.is_finite())
                    {
                        return Err(invalid("invalid insertion window or duplicate component"));
                    }
                    ("insert", &w.envelope)
                }
            };
            if id != "part" && !self.regions.contains_key(id) {
                return Err(invalid(format!("unknown region {id}")));
            }
            if matches!(role, "path" | "reserve") && id == "part" {
                return Err(invalid("explicit volume required"));
            }
            for &(other, name) in &claims {
                if (role == other
                    || matches!((role, other), ("path", "reserve") | ("reserve", "path")))
                    && (id == "part"
                        || name == "part"
                        || id == name
                        || masks
                            .get(id)
                            .zip(masks.get(name))
                            .is_some_and(|(a, b)| a.overlaps(b)))
                {
                    return Err(invalid(format!(
                        "conflicting {role} ownership of {id} and {name}"
                    )));
                }
            }
            claims.push((role, id));
        }
        Ok(())
    }
    pub fn plan_geometry(
        &self,
        sdf: &crate::SdfField,
        c: &SliceConfig,
        q: &crate::MotionQualityConfig,
    ) -> Result<crate::SliceStage1> {
        let mut config = c.clone();
        self.configure(&mut config, &mut SupportConfig::default())?;
        self.regional_geometry(sdf, &config, q)
    }

    pub(crate) fn layer_policies(
        &self,
        placed: &crate::SdfField,
        c: &SliceConfig,
        slots: &[(f64, f64, f64)],
    ) -> Result<Vec<(SliceConfig, crate::profile::DerivedSettings)>> {
        let mut configs = vec![];
        let (lo, hi) = placed.bed_bounds();
        for d in &self.directives {
            let (Directive::Shell { region, .. } | Directive::Fill { region, .. }) = d else {
                continue;
            };
            if region == "part" {
                continue;
            }
            let Region::Box(b) = self.regions[region] else {
                continue;
            };
            let b = b.translated(placed.bed_offset());
            if (0..2).any(|i| b.min[i] > lo[i] || b.max[i] < hi[i]) {
                continue;
            }
            if configs.is_empty() {
                configs = vec![c.clone(); slots.len()];
            }
            let mut used = false;
            for (config, &(z, _, _)) in configs.iter_mut().zip(slots) {
                if b.min[2] <= z && z < b.max[2] {
                    d.apply(config);
                    used = true;
                }
            }
            if !used {
                return Err(invalid("empty layer region"));
            }
        }
        configs
            .into_iter()
            .map(|config| Ok((config.clone(), config.derive()?)))
            .collect()
    }
    /// Resolve geometry-affecting choices before constructing any layers.
    pub fn configure(&self, c: &mut SliceConfig, s: &mut SupportConfig) -> Result<Option<bool>> {
        self.validate()?;
        let mut supports = None;
        for d in &self.directives {
            match d {
                Directive::Shell { region, .. } | Directive::Fill { region, .. }
                    if region == "part" =>
                {
                    d.apply(c)
                }
                Directive::Support { region, strategy } => {
                    if region != "part" {
                        if !matches!(strategy, Strategy::Forbidden) {
                            return Err(invalid("support generation requires part"));
                        }
                        continue;
                    }
                    supports = Some(!matches!(strategy, Strategy::Forbidden));
                    s.mode = match strategy {
                        Strategy::Designed => SupportMode::Designed,
                        Strategy::Hybrid => SupportMode::Hybrid,
                        Strategy::Material { .. } => {
                            s.dissimilar_interface_material = true;
                            s.z_contact_gap_mm = 0.;
                            s.bottom_z_distance_mm = 0.;
                            s.mode
                        }
                        _ => SupportMode::Auto,
                    }
                }
                Directive::Material {
                    region,
                    assignment: a,
                } if region == "part" => {
                    if a.tool != 0 || a.interface != Interface::Bond {
                        return Err(invalid("part requires bonded tool 0"));
                    }
                    c.material = a.material.spec();
                    c.cap_flow();
                }
                _ => {}
            }
        }
        if !self.directives.is_empty() {
            c.enable_arcs = false;
        }
        Ok(supports)
    }
}

impl Directive {
    fn apply(&self, c: &mut SliceConfig) {
        match self {
            Self::Shell { walls, .. } => c.wall_count_override = Some(*walls),
            Self::Fill { field, density, .. } => {
                c.infill_pattern = match field {
                    Field::Gyroid => InfillPattern::Gyroid,
                    Field::Cubic => InfillPattern::Cubic,
                };
                c.infill_density_override = Some(*density);
            }
            _ => unreachable!(),
        }
    }
}
