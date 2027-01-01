//! PancakeSlicer head JSON import and conservative fitting of nozzle bands and rigid boxes.

use super::{ClearanceSolid, GantryBeam, NONPLANAR_HEAD_SCHEMA, ToolheadEnvelope};
use crate::error::{Result, SlicerError};

/// Wetted-tip height given to envelopes read from PancakeSlicer files: ink-slicer's own value
/// for every preset. Pancake's `allowance_height` (1 mm) belongs to a different contact model,
/// so it is not imported.
const HEAD_JSON_IRONING_ALLOWANCE_MM: f64 = 0.12;

/// One axis-aligned box of a PancakeSlicer head file.
#[derive(Clone, Copy, Debug)]
struct HeadBox {
    lo: [f64; 3],
    hi: [f64; 3],
}

impl HeadBox {
    fn touches(&self, o: &HeadBox) -> bool {
        (0..3).all(|a| self.lo[a] <= o.hi[a] + 1e-9 && o.lo[a] <= self.hi[a] + 1e-9)
    }

    fn union(&self, o: &HeadBox) -> HeadBox {
        HeadBox {
            lo: [0, 1, 2].map(|a| self.lo[a].min(o.lo[a])),
            hi: [0, 1, 2].map(|a| self.hi[a].max(o.hi[a])),
        }
    }

    fn volume(&self) -> f64 {
        (0..3).map(|a| self.hi[a] - self.lo[a]).product()
    }
}

/// `name` without a trailing `_<digits>` tile counter (`idle_left_hotend_nozzle_017`).
fn tile_stem(name: &str) -> &str {
    match name.rsplit_once('_') {
        Some((stem, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => stem,
        _ => name,
    }
}

/// The single cone (flat tip radius `r0`, flank slope `t = tan(half angle)`) containing every
/// nozzle band `(z_bottom, radius)` that minimises `r0 + a·t`, the flank reach at the wetted
/// height `a`, which is what sets [`ToolheadEnvelope::max_safe_tilt_deg`]. The optimum of this
/// two-variable linear programme lies on a slope through two bands (or a band and the tip), so
/// those candidate slopes are tried.
fn fit_nozzle_cone(tip: f64, bands: &[(f64, f64)], a: f64) -> (f64, f64) {
    let (t_min, t_max) = (1f64.to_radians().tan(), 85f64.to_radians().tan());
    let mut slopes = vec![t_min];
    let pts: Vec<(f64, f64)> = std::iter::once((0.0, tip))
        .chain(bands.iter().copied())
        .collect();
    for (i, &(zi, ri)) in pts.iter().enumerate() {
        for &(zj, rj) in &pts[i + 1..] {
            if (zi - zj).abs() > 1e-9 {
                slopes.push(((ri - rj) / (zi - zj)).clamp(t_min, t_max));
            }
        }
    }
    let r0_for = |t: f64| bands.iter().map(|&(z, r)| r - z * t).fold(tip, f64::max);
    slopes
        .into_iter()
        .map(|t| (r0_for(t), t))
        .min_by(|x, y| (x.0 + a * x.1).total_cmp(&(y.0 + a * y.1)))
        .unwrap_or((tip, t_min))
}

impl ToolheadEnvelope {
    /// Read a PancakeSlicer toolhead envelope (`orca.head_envelope.v1`, as in
    /// `resources/nonplanar/heads/*.json`) as an envelope containing every body Pancake checks:
    ///
    /// - **Nozzle boxes** (flagged `nozzle`, or sitting on the tip within `allowance_radius`,
    ///   Pancake's own rule) tile a solid of revolution in height bands; each band's radius is
    ///   its circumscribed corner reach `hypot(reach_x, reach_y)` so square, hex and off-center
    ///   nozzle boxes stay strictly inside the revolved cone and shank. They become the tightest
    ///   single cone over all bands (see [`fit_nozzle_cone`]) and, as `heater_block`, a cylinder
    ///   of the widest band radius from the cone top to the top of the nozzle boxes. Nozzle
    ///   boxes are not grown, as in Pancake, and must sit at `z >= 0`.
    /// - **Rigid boxes** grow by `lateral_margin` in X/Y and `margin` in Z, as Pancake grows
    ///   them for its clearance checks. Touching boxes that differ only by a trailing tile
    ///   counter (`idle_left_hotend_nozzle_000`..`_111`) merge into their bounding box; the
    ///   largest becomes the `shroud`, the rest `extra_solids`.
    /// - **`infinite_x` boxes** become the gantry beam (their Y/Z bounds, grown the same way),
    ///   spanning ±5000 mm in X until fitted to a bed.
    ///
    /// The envelope is validated before it is returned. `side_profile` heads and `infinite_y`
    /// beams have no counterpart here and are refused.
    pub fn from_nonplanar_head_json(json: &str) -> Result<Self> {
        use serde_json::Value;
        let bad = |msg: String| SlicerError::InvalidConfig(format!("nonplanar head: {msg}"));
        let root: Value = serde_json::from_str(json.trim_start_matches('\u{feff}'))
            .map_err(|e| bad(format!("invalid JSON: {e}")))?;
        let obj = root
            .as_object()
            .ok_or_else(|| bad("top level must be an object".into()))?;
        let schema = obj.get("schema").and_then(Value::as_str).unwrap_or("");
        if schema != NONPLANAR_HEAD_SCHEMA {
            return Err(bad(format!(
                "schema is '{schema}', expected '{NONPLANAR_HEAD_SCHEMA}'"
            )));
        }
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| bad("'id' must be a non-empty string".into()))?
            .to_string();
        if obj.contains_key("side_profile") {
            return Err(bad(format!(
                "'{id}': side_profile envelopes are not supported; list boxes"
            )));
        }
        let number = |o: &serde_json::Map<String, Value>, key: &str, default: f64| match o.get(key)
        {
            None => Ok(default),
            Some(v) => v
                .as_f64()
                .filter(|x| x.is_finite() && *x >= 0.0)
                .ok_or_else(|| bad(format!("'{id}': {key} must be a non-negative number"))),
        };
        let margin = number(obj, "margin", 0.3)?;
        let lateral = number(obj, "lateral_margin", 0.3)?;
        let empty = serde_json::Map::new();
        let nozzle = match obj.get("nozzle") {
            Some(Value::Object(n)) => n,
            None => &empty,
            Some(_) => return Err(bad(format!("'{id}': nozzle must be an object"))),
        };
        let tip = number(nozzle, "tip_flat_radius", 0.5)?;
        let allowance_radius = number(nozzle, "allowance_radius", 0.0)?;
        let boxes = obj
            .get("boxes")
            .and_then(Value::as_array)
            .filter(|b| !b.is_empty())
            .ok_or_else(|| bad(format!("'{id}': 'boxes' must be a non-empty array")))?;

        let mut bands: Vec<(f64, f64)> = Vec::new();
        let mut nozzle_top = 0.0f64;
        let mut gantry: Option<HeadBox> = None;
        let mut groups: Vec<(String, Vec<HeadBox>)> = Vec::new();
        for (i, b) in boxes.iter().enumerate() {
            let at = format!("'{id}' boxes[{i}]");
            let b = b
                .as_object()
                .ok_or_else(|| bad(format!("{at} must be an object")))?;
            let vec3 = |key: &str| -> Result<[f64; 3]> {
                let a = b
                    .get(key)
                    .and_then(Value::as_array)
                    .filter(|a| a.len() == 3);
                let v: Option<Vec<f64>> = a.map(|a| a.iter().filter_map(Value::as_f64).collect());
                match v {
                    Some(v) if v.len() == 3 && v.iter().all(|x| x.is_finite()) => {
                        Ok([v[0], v[1], v[2]])
                    }
                    _ => Err(bad(format!("{at}.{key} must be three finite numbers"))),
                }
            };
            let flag = |key: &str| b.get(key).and_then(Value::as_bool).unwrap_or(false);
            let (lo, hi) = (vec3("min")?, vec3("max")?);
            let (inf_x, inf_y) = (flag("infinite_x"), flag("infinite_y"));
            if inf_y {
                return Err(bad(format!("{at}: infinite_y beams are not supported")));
            }
            if (0..3).any(|a| lo[a] > hi[a] && !(a == 0 && inf_x)) {
                return Err(bad(format!("{at}: min must not exceed max")));
            }
            let reach_x = lo[0].abs().max(hi[0].abs());
            let reach_y = lo[1].abs().max(hi[1].abs());
            let is_nozzle = !inf_x
                && (flag("nozzle")
                    || (lo[2] == 0.0
                        && lo[0].max(lo[1]) <= 0.0
                        && hi[0].min(hi[1]) >= 0.0
                        && reach_x.hypot(reach_y) <= allowance_radius));
            if is_nozzle {
                if lo[2] < 0.0 {
                    return Err(bad(format!(
                        "{at}: nozzle box min Z must be >= 0, got {}",
                        lo[2]
                    )));
                }
                bands.push((lo[2], reach_x.hypot(reach_y)));
                nozzle_top = nozzle_top.max(hi[2]);
                continue;
            }
            let grown = HeadBox {
                lo: [lo[0] - lateral, lo[1] - lateral, lo[2] - margin],
                hi: [hi[0] + lateral, hi[1] + lateral, hi[2] + margin],
            };
            if inf_x {
                gantry = Some(gantry.map_or(grown, |g| g.union(&grown)));
                continue;
            }
            let name = b.get("name").and_then(Value::as_str).unwrap_or("");
            let stem = if name.is_empty() {
                format!("#{i}")
            } else {
                tile_stem(name).to_string()
            };
            match groups.iter_mut().find(|(s, _)| *s == stem) {
                Some((_, v)) => v.push(grown),
                None => groups.push((stem, vec![grown])),
            }
        }
        if bands.is_empty() {
            return Err(bad(format!("'{id}' has no nozzle boxes")));
        }

        // Merge each group's touching tiles into clusters of bounding boxes.
        let mut solids: Vec<HeadBox> = Vec::new();
        for (_, tiles) in groups {
            let mut clusters: Vec<HeadBox> = Vec::new();
            for t in tiles {
                let mut merged = t;
                while let Some(k) = clusters.iter().position(|c| c.touches(&merged)) {
                    merged = merged.union(&clusters.swap_remove(k));
                }
                clusters.push(merged);
            }
            solids.extend(clusters);
        }

        let a = HEAD_JSON_IRONING_ALLOWANCE_MM;
        let (mut r0, mut t) = fit_nozzle_cone(tip, &bands, a);
        let r_max = bands.iter().map(|b| b.1).fold(r0, f64::max);
        let mut h = ((r_max - r0) / t).max(2.0 * a);
        if h > 50.0 {
            h = 50.0;
            t = t.max((r_max - r0) / h);
        }
        let cone_half_angle_deg = t.atan().to_degrees();
        let t_eff = cone_half_angle_deg.to_radians().tan();
        // Refit `r0` against the post-roundtrip cone slope and add a tiny 1e-11 mm guard so
        // IEEE-754 rounding (`hypot` vs `sqrt`, `z / h`) never leaves a corner at +1 ULP.
        r0 = bands
            .iter()
            .map(|&(z, r)| if z <= h { r - z * t_eff } else { r - h * t_eff })
            .fold(r0.max(tip), f64::max);
        let mut r1 = r0 + h * t_eff;
        let max_miss = bands
            .iter()
            .map(|&(z, r)| {
                let cone_r = if z <= h { r0 + (r1 - r0) * (z / h) } else { r1 };
                r - cone_r
            })
            .fold(0.0_f64, f64::max);
        let guard = 1e-11;
        if max_miss > 0.0 || r0 + guard <= 10.0 {
            r0 += max_miss + guard;
            r1 = r0 + h * t_eff;
        }
        if nozzle_top + guard > 500.0 {
            return Err(bad(format!(
                "'{id}': nozzle box top {nozzle_top} exceeds maximum supported shank height 500 mm"
            )));
        }
        let shank = ClearanceSolid::Cylinder {
            center_xy_mm: [0.0, 0.0],
            radius_mm: r1,
            z0_mm: h,
            z1_mm: (nozzle_top + guard).max(h + 0.1),
        };
        let as_solid = |b: &HeadBox| ClearanceSolid::Box {
            center_xy_mm: [0.5 * (b.lo[0] + b.hi[0]), 0.5 * (b.lo[1] + b.hi[1])],
            half_xy_mm: [0.5 * (b.hi[0] - b.lo[0]), 0.5 * (b.hi[1] - b.lo[1])],
            z0_mm: b.lo[2],
            z1_mm: b.hi[2],
        };
        solids.sort_by(|x, y| y.volume().total_cmp(&x.volume()));
        let shroud = solids.first().map_or_else(|| shank.clone(), as_solid);
        let extra_solids: Vec<ClearanceSolid> = solids.iter().skip(1).map(as_solid).collect();
        let gantry = gantry.map(|g| GantryBeam {
            x_span_mm: [-5000.0, 5000.0],
            y_offset_mm: [g.lo[1], g.hi[1]],
            z_offset_mm: [g.lo[2], g.hi[2]],
        });
        let th = Self {
            name: id,
            tip_flat_radius_mm: r0,
            cone_half_angle_deg,
            cone_height_mm: h,
            heater_block: shank,
            shroud,
            extra_solids,
            gantry,
            ironing_allowance_mm: a,
        };
        th.validate()?;
        Ok(th)
    }
}
