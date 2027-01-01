//! Full Spectrum color matching for Bambu PLA Palette (GFA20).
//!
//! Supply Bambu Studio v02.09.02.65's external
//! [recipe file](https://github.com/bambulab/BambuStudio/blob/v02.09.02.65/resources/filament_mixing/standard_color_recipes.json).
//! The published measurements are not distributed with the slicer. Slots are logical
//! filament IDs. Nozzle assignment and physical sublayer scheduling happen downstream.

mod gradient;
pub mod photo;
#[cfg(test)]
mod tests;
pub mod wrap;

use crate::multimaterial::{MultiMaterialPart, SlotMaterialConfig};
use crate::sdf::{load_ink_file, load_ink_str};
use crate::{Result, SlicerError};
use ink_lang::Doc;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// GFA20 spool colors in default logical slot order.
pub const CMYKW: [(&str, &str); 5] = [
    ("Cyan", "#0090DA"),
    ("Magenta", "#E24585"),
    ("Yellow", "#FCE300"),
    ("Black", "#000000"),
    ("White", "#FFFFFF"),
];

/// Ordered (logical slot, percent) pairs. A pure spool has one 100% entry.
pub type Recipe = Vec<(usize, u8)>;

pub struct SpectrumPart {
    /// Zone slots are virtual region IDs. Always plan with the accompanying recipes.
    pub part: MultiMaterialPart,
    /// One recipe per zone, in exactly the same order.
    pub recipes: Vec<Recipe>,
    /// Pass through to MultiMaterialConfig. For programmed zones, percentages
    /// control woven passes only. Solid passes override them in bottom-up order.
    pub optical_stacks: BTreeMap<usize, Vec<Option<usize>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ColorMatch {
    pub recipe: Recipe,
    /// Measured sRGB and D65 Lab for a blend, nominal spool values for a pure color.
    pub rgb: [u8; 3],
    pub lab: [f64; 3],
    pub delta_e: f64,
}

struct Swatch {
    rgb: [u8; 3],
    lab: [f64; 3],
    /// Indexed into CMYKW until mapped to loaded spools.
    components: Recipe,
}

pub struct Palette {
    swatches: Vec<Swatch>,
    explicit: bool,
    stacks: BTreeMap<[u8; 3], String>,
    slots: [usize; 5],
}

#[derive(Deserialize)]
struct Database {
    entries: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Measurement {
    components: Vec<Component>,
    ratios: Vec<u8>,
    measured_lab: [f64; 3],
    measured_rgb: String,
}

#[derive(Deserialize)]
struct Component {
    key: String,
    rgb: String,
}

fn parse_rgb(s: &str) -> Result<[u8; 3]> {
    let invalid = || SlicerError::InvalidConfig(format!("expected #RRGGBB, got {s:?}"));
    if s.len() != 7 || !s.starts_with('#') || !s.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit) {
        return Err(invalid());
    }
    let channel = |i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| invalid());
    Ok([channel(1)?, channel(3)?, channel(5)?])
}

fn srgb_lab(rgb: [u8; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(|v| {
        let u = f64::from(v) / 255.0;
        if u <= 0.04045 {
            u / 12.92
        } else {
            ((u + 0.055) / 1.055).powf(2.4)
        }
    });
    // IEC sRGB to XYZ, normalized by the D65 reference white, then CIE 1976 Lab.
    let f = |t: f64| {
        if t > (6.0_f64 / 29.0).powi(3) {
            t.cbrt()
        } else {
            841.0 / 108.0 * t + 4.0 / 29.0
        }
    };
    let x = f((0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047);
    let y = f(0.2126729 * r + 0.7151522 * g + 0.0721750 * b);
    let z = f((0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

impl Palette {
    /// Read the complete measured PLA Palette CMYKW table, defaulting to slots 0..4.
    pub fn load(path: &Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).map_err(|e| SlicerError::Io(format!("{}: {e}", path.display())))?;
        let palette = Self::parse(&bytes)?;
        let count = palette.swatches.len() - CMYKW.len();
        if count != 290 {
            return Err(SlicerError::InvalidConfig(format!(
                "expected 290 measured PLA Palette CMYKW recipes, found {count}"
            )));
        }
        Ok(palette)
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let invalid = |e| SlicerError::InvalidConfig(format!("invalid color recipe database: {e}"));
        let db: Database = serde_json::from_slice(bytes).map_err(invalid)?;
        let mut swatches = Vec::new();
        for (index, (_, hex)) in CMYKW.iter().enumerate() {
            let rgb = parse_rgb(hex)?;
            swatches.push(Swatch {
                rgb,
                lab: srgb_lab(rgb),
                components: vec![(index, 100)],
            });
        }
        let mut seen = BTreeSet::new();
        for row in db.entries {
            if row["mode"] != "CMYKW"
                || row["material"] != "PLA Palette"
                || row["source"] != "measured"
            {
                continue;
            }
            let m: Measurement = serde_json::from_value(row).map_err(invalid)?;
            let mut ratios = [0; 5];
            if !(2..=3).contains(&m.ratios.len())
                || m.components.len() != m.ratios.len()
                || m.ratios.contains(&0)
                || m.ratios.iter().map(|&n| u16::from(n)).sum::<u16>() != 100
                || !m.measured_lab.iter().all(|c| c.is_finite())
                || !(0.0..=100.0).contains(&m.measured_lab[0])
            {
                return Err(SlicerError::InvalidConfig(format!(
                    "invalid PLA Palette measurement for {}",
                    m.measured_rgb
                )));
            }
            let mut components = Vec::new();
            for (c, percent) in m.components.iter().zip(m.ratios) {
                let i = CMYKW
                    .iter()
                    .position(|&(name, hex)| name == c.key && hex.eq_ignore_ascii_case(&c.rgb))
                    .ok_or_else(|| {
                        SlicerError::InvalidConfig(format!(
                            "unknown PLA Palette component {} {}",
                            c.key, c.rgb
                        ))
                    })?;
                if ratios[i] != 0 {
                    return Err(SlicerError::InvalidConfig(format!(
                        "duplicate PLA Palette component {}",
                        c.key
                    )));
                }
                ratios[i] = percent;
                components.push((i, percent));
            }
            if !seen.insert(ratios) {
                return Err(SlicerError::InvalidConfig(
                    "duplicate PLA Palette recipe".into(),
                ));
            }
            swatches.push(Swatch {
                rgb: parse_rgb(&m.measured_rgb)?,
                lab: m.measured_lab,
                components,
            });
        }
        Ok(Self {
            swatches,
            explicit: false,
            stacks: BTreeMap::new(),
            slots: [0, 1, 2, 3, 4],
        })
    }

    /// Experimental exact assignments for constant Ink paints. Each row is
    /// ["#RRGGBB", [C,M,Y,K,W]] in whole percentages. RGB identifies the
    /// target, never a measured result. Pure spools are always available.
    /// An optional third field programs the active planes bottom to top.
    /// CMYKW letters force one ingredient and '*' keeps the specified row mix.
    pub fn explicit_mixes(bytes: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Assignment {
            Mix(String, [u8; 5]),
            Stack(String, [u8; 5], String),
        }
        let rows: Vec<Assignment> = serde_json::from_slice(bytes)
            .map_err(|e| SlicerError::InvalidConfig(format!("invalid CMYKW assignments: {e}")))?;
        let mut palette = Self::parse(br#"{"entries":[]}"#)?;
        palette.explicit = true;
        let mut seen: BTreeSet<_> = palette.swatches.iter().map(|s| s.rgb).collect();
        for row in rows {
            let (hex, weights, stack) = match row {
                Assignment::Mix(h, w) => (h, w, None),
                Assignment::Stack(h, w, s) => (h, w, Some(s)),
            };
            let rgb = parse_rgb(&hex)?;
            if !seen.insert(rgb) || weights.iter().map(|&v| u16::from(v)).sum::<u16>() != 100 {
                return Err(SlicerError::InvalidConfig(format!(
                    "duplicate paint or invalid percentages for {hex}"
                )));
            }
            if let Some(stack) = stack {
                let mut used = [false; 5];
                for c in stack.chars() {
                    if c == '*' {
                        used = weights.map(|w| w > 0);
                    } else if let Some(i) = "CMYKW".find(c) {
                        if weights[i] == 0 {
                            return Err(SlicerError::InvalidConfig(format!(
                                "undeclared {c} in stack for {hex}"
                            )));
                        }
                        used[i] = true;
                    } else {
                        return Err(SlicerError::InvalidConfig(format!(
                            "invalid optical pass {c}"
                        )));
                    }
                }
                if used != weights.map(|w| w > 0)
                    || (stack.contains('*') && used.iter().filter(|&&b| b).count() < 2)
                    || stack.ends_with('*')
                {
                    return Err(SlicerError::InvalidConfig(format!(
                        "stack for {hex} needs all ingredients and a solid top"
                    )));
                }
                palette.stacks.insert(rgb, stack);
            }
            let components = weights
                .into_iter()
                .enumerate()
                .filter(|&(_, v)| v > 0)
                .collect();
            palette.swatches.push(Swatch {
                rgb,
                lab: srgb_lab(rgb),
                components,
            });
        }
        Ok(palette)
    }

    /// Resolve stack letters to component indices before dense job-tool remapping.
    fn optical_stacks(
        &self,
        part: &MultiMaterialPart,
    ) -> Result<BTreeMap<usize, Vec<Option<usize>>>> {
        let mut result = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for (i, zone) in part.zones.iter().enumerate() {
            let swatch = &self.swatches[zone.slot];
            if let Some(stack) = self.stacks.get(&swatch.rgb) {
                seen.insert(swatch.rgb);
                let mix = &swatch.components;
                let passes = stack
                    .chars()
                    .map(|c| {
                        if c == '*' {
                            return None;
                        }
                        let slot = "CMYKW".find(c).expect("validated stack");
                        Some(
                            mix.iter()
                                .position(|&(s, _)| s == slot)
                                .expect("declared spool"),
                        )
                    })
                    .collect();
                result.insert(i, passes);
            }
        }
        if seen.len() != self.stacks.len() {
            return Err(SlicerError::InvalidConfig(
                "unused optical stack paint".into(),
            ));
        }
        Ok(result)
    }

    fn exact(&self, rgb: [u8; 3]) -> Result<usize> {
        self.swatches
            .iter()
            .position(|s| s.rgb == rgb)
            .ok_or_else(|| {
                SlicerError::InvalidConfig(format!(
                    "missing explicit CMYKW assignment for #{:02X}{:02X}{:02X}",
                    rgb[0], rgb[1], rgb[2]
                ))
            })
    }

    /// Resolve all five GFA20 spools by their exact colors in the planner's inventory.
    /// Other materials never participate, even if their display color matches.
    pub fn with_loaded(mut self, loaded: &BTreeMap<usize, SlotMaterialConfig>) -> Result<Self> {
        for (i, (name, hex)) in CMYKW.iter().enumerate() {
            let mut slots = loaded.iter().filter_map(|(&slot, profile)| {
                (profile.tray_info_idx.as_deref() == Some("GFA20")
                    && profile
                        .color_hex
                        .as_ref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(hex)))
                .then_some(slot)
            });
            let Some(slot @ 0..=15) = slots.next() else {
                return Err(SlicerError::InvalidConfig(format!(
                    "missing GFA20 {name} {hex} in logical slots 0..=15"
                )));
            };
            if slots.next().is_some() {
                return Err(SlicerError::InvalidConfig(format!(
                    "ambiguous GFA20 {name} spool"
                )));
            }
            self.slots[i] = slot;
        }
        Ok(self)
    }

    /// Exact spool colors bypass the blend search. Otherwise minimize ΔE76 over
    /// measured Lab values, retaining file order on ties.
    pub fn match_hex(&self, hex: &str) -> Result<ColorMatch> {
        let rgb = parse_rgb(hex)?;
        let (index, delta_e) = if self.explicit {
            (self.exact(rgb)?, 0.)
        } else {
            self.nearest(rgb)
        };
        let swatch = &self.swatches[index];
        Ok(ColorMatch {
            recipe: self.recipe(index),
            rgb: swatch.rgb,
            lab: swatch.lab,
            delta_e,
        })
    }

    fn nearest(&self, rgb: [u8; 3]) -> (usize, f64) {
        if let Some(i) = self.swatches[..CMYKW.len()]
            .iter()
            .position(|s| s.rgb == rgb)
        {
            return (i, 0.0);
        }
        let lab = srgb_lab(rgb);
        let (index, squared) = self
            .swatches
            .iter()
            .enumerate()
            .skip(CMYKW.len())
            .map(|(i, s)| (i, distance_squared(lab, s.lab)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("validated measured palette");
        (index, squared.sqrt())
    }

    fn recipe(&self, index: usize) -> Recipe {
        self.swatches[index]
            .components
            .iter()
            .map(|&(i, percent)| (self.slots[i], percent))
            .collect()
    }

    /// Preserve explicit paint boundaries and use up to `bands` (1..=32) regions
    /// per continuous field. Each band is matched at its mean sampled sRGB color.
    /// All bodies need RGB paint, compatible PLA material, and no extruder override.
    /// The returned zones share one placement and merge touching regions of the same recipe.
    pub fn quantize_file(
        &self,
        path: &Path,
        target: Option<&str>,
        bands: usize,
    ) -> Result<SpectrumPart> {
        let (doc, name) = load_ink_file(path, &[])?;
        self.quantize(doc, name, target, bands)
    }

    /// Like [`Self::quantize_file`], with Ink source and a base for imports.
    pub fn quantize_str(
        &self,
        src: &str,
        name: &str,
        base: &Path,
        target: Option<&str>,
        bands: usize,
    ) -> Result<SpectrumPart> {
        self.quantize(load_ink_str(src, name, base)?, name.into(), target, bands)
    }

    fn quantize(
        &self,
        doc: Doc,
        name: String,
        target: Option<&str>,
        bands: usize,
    ) -> Result<SpectrumPart> {
        if !(1..=32).contains(&bands) {
            return Err(SlicerError::InvalidConfig(
                "expected 1..=32 color bands".into(),
            ));
        }
        let mut part = MultiMaterialPart::from_doc(doc, name, target, Some((self, bands)))?;
        let optical_stacks = self.optical_stacks(&part)?;
        let recipes = part
            .zones
            .iter_mut()
            .enumerate()
            .map(|(id, zone)| {
                let recipe = self.recipe(zone.slot);
                zone.slot = id;
                recipe
            })
            .collect();
        Ok(SpectrumPart {
            part,
            recipes,
            optical_stacks,
        })
    }
}
