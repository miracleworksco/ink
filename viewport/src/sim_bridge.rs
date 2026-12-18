//! End-to-end physics producers mapping real `sim` (FEA structural + thermal) and
//! `sim/ink-flow` (3D LBM CFD velocity, pressure, streamlines) into the unified `SimOverlay`
//! visualization contract.

use crate::overlay::{Colormap, FocusTarget, PolylineOverlay, ScalarFieldOverlay, ScalarVolume, SimOverlay, WitnessGeometry, WitnessOverlay, WitnessSeverity, finite_range};
use std::collections::BTreeMap;
use std::path::Path;

mod ports;
mod streamlines;
mod study;
use ports::{compute_flow_port_mask, extrapolate_port_mouths};
pub use streamlines::trace_velocity_streamlines;
pub use study::solved_study_to_overlay;

/// Which physical field to display from a solved `(flow ...)` simulation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FlowOverlayField {
    /// Velocity magnitude `|u|` in `m/s` (default).
    #[default]
    Velocity,
    /// Gauge static pressure `p` in `Pa`.
    Pressure,
}

impl FlowOverlayField {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "velocity" | "speed" | "vel" | "u" => Some(Self::Velocity),
            "pressure" | "press" | "p" => Some(Self::Pressure),
            _ => None,
        }
    }
}

/// Options controlling how a converged `ink::flow::Solution` is converted into a `SimOverlay`.
#[derive(Clone, Copy, Debug)]
pub struct FlowOverlayOptions {
    pub field: FlowOverlayField,
    /// Explicit colormap override (`None` uses `Viridis` for velocity and `Coolwarm` for pressure).
    pub colormap: Option<Colormap>,
    /// Target upper bound on seeded 3D streamlines (0 disables streamlines).
    pub max_streamlines: usize,
    /// Explicit streamline tube radius in mm (`None` scales automatically to hydraulic radius).
    pub streamline_radius_mm: Option<f32>,
    /// Whether to emit a peak-value measurement witness reticle + camera focus target.
    pub include_witness: bool,
}

impl Default for FlowOverlayOptions {
    fn default() -> Self {
        Self { field: FlowOverlayField::Velocity, colormap: None, max_streamlines: 30, streamline_radius_mm: None, include_witness: true }
    }
}

/// The `(flow ...)` named (or the only one): its name, and its fluid shape and port regions (for the port mask).
type PickedFlow = (String, Option<(ink::graph::NodeId, Vec<ink::graph::NodeId>)>);

fn pick_flow(doc: &ink::lang::Doc, name: Option<&str>) -> Result<PickedFlow, ink::InkError> {
    doc.picked::<ink::flow::FlowDef>("flow", name).map(|f| {
        let nodes = (f.form.as_ref() as &dyn std::any::Any).downcast_ref::<ink::flow::FlowDef>().map(|fd| (fd.shape, fd.ports.iter().map(|(_, r, _)| *r).collect()));
        (f.name.clone(), nodes)
    })
}

/// Solve the picked flow, and mask its stripped port cells.
fn run_flow(doc: &mut ink::lang::Doc, ctx: &ink::eval::Ctx, (picked, nodes): &PickedFlow) -> Result<(ink::flow::Solution, Option<Vec<bool>>), String> {
    let sol = ink::flow::run(doc, ctx, picked, None).map_err(|e| e.message)?;
    if let Some(fail) = sol.failure() {
        return Err(format!("flow '{picked}': {fail}"));
    }
    let port_mask = nodes.as_ref().map(|(shape, ports)| compute_flow_port_mask(doc, ctx, *shape, ports, &sol));
    Ok((sol, port_mask))
}

/// Solve a `(study ...)` or `(flow ...)` in a `.ink` file via the simulation packages (finite-cell FEA,
/// thermal, or 3D LBM CFD) and convert the full 3D field, vectors/streamlines, and peak
/// witness into a `SimOverlay`.
pub fn solve_study_overlay(path: &Path, study_name: Option<&str>) -> Result<SimOverlay, String> {
    let overlays = solve_overlays_for_file(path, study_name, FlowOverlayField::Velocity, None)?;
    overlays.into_iter().find(|o| o.visible).ok_or_else(|| "solve produced no visible overlay".into())
}

/// Solve a `(study ...)` or `(flow ...)` in a `.ink` file and return all produced `SimOverlay`s.
///
/// For `(flow ...)` models, LBM is solved once and BOTH `Flow (Velocity)` and `Flow (Pressure)`
/// overlays are returned (with `active_field` visible and the sibling ready for instant toggle).
pub fn solve_overlays_for_file(path: &Path, target_name: Option<&str>, active_field: FlowOverlayField, colormap_override: Option<Colormap>) -> Result<Vec<SimOverlay>, String> {
    let dirs: Vec<_> = crate::ink_open::import_root(path).into_iter().collect();
    let mut doc = ink::load_file_importing(path, &[], &dirs).map_err(|e| e.message)?;
    let ctx = doc.ctx(&[], doc.t_span.map_or(0.0, |s| s.0))?;

    // Try structural/thermal `(study ...)` first when present and matching `target_name`,
    // otherwise fall back seamlessly to `(flow ...)`.
    let study_err = match doc.picked::<ink::sim::Study>("study", target_name).map(|s| s.name.clone()) {
        Ok(picked) => {
            let solved = ink::sim::SolvedStudy::run(&mut doc, &ctx, &picked, &ink::lang::RunOpts::default()).map_err(|e| e.message)?;
            let mut ov = solved_study_to_overlay(&picked, &solved)?;
            if let (Some(cmap), Some(sc)) = (colormap_override, ov.scalar.as_mut()) {
                sc.colormap = cmap;
            }
            return Ok(vec![ov]);
        }
        Err(e) => e,
    };
    match pick_flow(&doc, target_name) {
        Ok(flow) => {
            let (sol, port_mask) = run_flow(&mut doc, &ctx, &flow)?;
            flow_solution_to_overlays_with_mask(&flow.0, &sol, active_field, colormap_override, port_mask.as_deref())
        }
        Err(_) if target_name.is_none() => Err("no (study ...) or (flow ...) form found in model".into()),
        Err(flow_err) => Err(format!("{}; {}", study_err.message, flow_err.message)),
    }
}

/// Solve a `(flow ...)` in a `.ink` file and convert it to a single `SimOverlay` with custom options.
pub fn solve_flow_overlay(path: &Path, flow_name: Option<&str>, opts: &FlowOverlayOptions) -> Result<SimOverlay, String> {
    let dirs: Vec<_> = crate::ink_open::import_root(path).into_iter().collect();
    let mut doc = ink::load_file_importing(path, &[], &dirs).map_err(|e| e.message)?;
    let flow = pick_flow(&doc, flow_name).map_err(|e| e.message)?;
    let ctx = doc.ctx(&[], doc.t_span.map_or(0.0, |s| s.0))?;
    let (sol, port_mask) = run_flow(&mut doc, &ctx, &flow)?;
    flow_solution_to_overlay_with_mask(&flow.0, &sol, opts, port_mask.as_deref())
}

/// Convert a converged `ink::flow::Solution` into BOTH `Flow (Velocity)` (`m/s`) and
/// `Flow (Pressure)` (`Pa`) overlays in one pass so switching fields needs zero re-solving.
pub fn flow_solution_to_overlays(
    flow_name: &str,
    sol: &ink::flow::Solution,
    active_field: FlowOverlayField,
    colormap_override: Option<Colormap>,
) -> Result<Vec<SimOverlay>, String> {
    flow_solution_to_overlays_with_mask(flow_name, sol, active_field, colormap_override, None)
}

fn flow_solution_to_overlays_with_mask(
    flow_name: &str,
    sol: &ink::flow::Solution,
    active_field: FlowOverlayField,
    colormap_override: Option<Colormap>,
    port_mask: Option<&[bool]>,
) -> Result<Vec<SimOverlay>, String> {
    let overlay = |field| -> Result<SimOverlay, String> {
        let opts = FlowOverlayOptions { field, colormap: colormap_override.filter(|_| active_field == field), ..FlowOverlayOptions::default() };
        let ov = flow_solution_to_overlay_with_mask(flow_name, sol, &opts, port_mask)?;
        Ok(SimOverlay { visible: active_field == field, ..ov })
    };
    Ok(vec![overlay(FlowOverlayField::Velocity)?, overlay(FlowOverlayField::Pressure)?])
}

/// Convert a converged `ink::flow::Solution` into a `SimOverlay` containing:
/// - A 3D cell-centered scalar volume (`m/s` velocity magnitude or `Pa` static pressure),
/// - Smooth RK4-integrated 3D velocity streamlines color-mapped to the active scalar field, and
/// - An optional peak-probe witness reticle + camera focus target.
pub fn flow_solution_to_overlay(flow_name: &str, sol: &ink::flow::Solution, opts: &FlowOverlayOptions) -> Result<SimOverlay, String> {
    flow_solution_to_overlay_with_mask(flow_name, sol, opts, None)
}

fn flow_solution_to_overlay_with_mask(flow_name: &str, sol: &ink::flow::Solution, opts: &FlowOverlayOptions, port_mask: Option<&[bool]>) -> Result<SimOverlay, String> {
    let dims = sol.dims.map(|d| d as u32);
    let n = sol.dims[0].checked_mul(sol.dims[1]).and_then(|v| v.checked_mul(sol.dims[2])).ok_or("flow grid dimensions overflow")?;
    if n == 0 || sol.velocity.len() != n || sol.pressure.len() != n {
        return Err(format!("flow '{flow_name}' has inconsistent grid dims {:?} vs field lengths", sol.dims));
    }
    let h = sol.h as f32;
    let origin_mm = sol.origin.map(|o| o as f32);

    // Extrapolate strictly across true stripped port-region cells inside the fluid shape (never into
    // solid walls, T-junction corners, or outer bounding-box padding air) so cut-planes and streamlines
    // terminate flush with every port face.
    let mut vel_vis = sol.velocity.clone();
    let mut press_vis = sol.pressure.clone();
    extrapolate_port_mouths(sol.dims, &mut vel_vis, &mut press_vis, 4, port_mask);

    let [nx, ny, nz] = sol.dims;
    let at = |ix: usize, iy: usize, iz: usize| ix + nx * (iy + ny * iz);
    let vis_fluid = |idx: usize| finite3(vel_vis[idx]);
    // True channel-interior solved fluid cell: finite in the original solution and surrounded on all
    // 6 sides by fluid (including port-mouth continuation) so solid-wall corner spikes are excluded
    // while genuine port-face peaks (e.g. pipe inlet pressure) are included accurately.
    let is_channel_interior = |ix: usize, iy: usize, iz: usize| -> bool {
        if ix < 1 || ix + 1 >= nx || iy < 1 || iy + 1 >= ny || iz < 1 || iz + 1 >= nz {
            return false;
        }
        finite3(sol.velocity[at(ix, iy, iz)])
            && vis_fluid(at(ix - 1, iy, iz))
            && vis_fluid(at(ix + 1, iy, iz))
            && vis_fluid(at(ix, iy - 1, iz))
            && vis_fluid(at(ix, iy + 1, iz))
            && vis_fluid(at(ix, iy, iz - 1))
            && vis_fluid(at(ix, iy, iz + 1))
    };

    let pressure = opts.field == FlowOverlayField::Pressure;
    let (values, default_cmap, mut min_v, mut max_v, mut center) = if pressure {
        // `press_vis` is in MPa -> convert to exact physical Pa.
        let vals: Vec<f32> = press_vis.iter().map(|&p| if p.is_finite() { (p * 1e6) as f32 } else { f32::NAN }).collect();
        let (cmap, lo, hi, c) = pressure_colormap_range(&vals, None).ok_or_else(|| format!("flow '{flow_name}' produced no finite pressures"))?;
        (vals, cmap, lo, hi, c)
    } else {
        // `vel_vis` is in mm/s -> convert to exact physical m/s.
        let vals: Vec<f32> = vel_vis.iter().map(|&u| if finite3(u) { (norm3(u) * 1e-3) as f32 } else { f32::NAN }).collect();
        let (raw_min, raw_max) = finite_range(&vals).ok_or_else(|| format!("flow '{flow_name}' produced no finite velocities"))?;
        (vals, Colormap::Viridis, raw_min.min(0.0), raw_max, None)
    };

    // Locate the interior channel peak first so the colorbar upper bound and Peak witness always agree.
    let cells = || (0..nz).flat_map(move |iz| (0..ny).flat_map(move |iy| (0..nx).map(move |ix| (ix, iy, iz))));
    let mut global_max = cells()
        .filter(|&(x, y, z)| is_channel_interior(x, y, z))
        .map(|(x, y, z)| values[at(x, y, z)])
        .filter(|v| v.is_finite())
        .fold(f32::NEG_INFINITY, |a, v| if v > a { v } else { a });
    let use_interior = global_max.is_finite();
    if !use_interior {
        global_max = values.iter().copied().filter(|v| v.is_finite()).fold(f32::NEG_INFINITY, f32::max);
    }
    if pressure
        && global_max.is_finite()
        && let Some((_, lo, hi, c)) = pressure_colormap_range(&values, Some(global_max))
    {
        (min_v, max_v, center) = (lo, hi, c);
    }
    let plateau_tol = (global_max - min_v).abs() * 0.015;
    let mid: [f64; 3] = std::array::from_fn(|k| sol.origin[k] + 0.5 * sol.dims[k] as f64 * sol.h);
    let mut peak_val = f32::NEG_INFINITY;
    let mut peak_pos = [0.0f32; 3];
    let mut peak_center_dist2 = f64::INFINITY;
    for (ix, iy, iz) in cells() {
        if use_interior && !is_channel_interior(ix, iy, iz) {
            continue;
        }
        let v = values[at(ix, iy, iz)];
        if !v.is_finite() {
            continue;
        }
        let p = cell_center(sol.origin, sol.h, [ix, iy, iz]);
        let d2 = dist2(p, mid);
        let better = if v >= global_max - plateau_tol { peak_val < global_max - plateau_tol || d2 < peak_center_dist2 } else { v > peak_val };
        if better {
            (peak_val, peak_center_dist2, peak_pos) = (v, d2, p.map(|c| c as f32));
        }
    }

    let colormap = opts.colormap.unwrap_or(default_cmap);
    center = center.filter(|_| colormap == Colormap::Coolwarm);
    let vol = ScalarVolume { origin_mm, step_mm: [h, h, h], dims, values };

    let mut streamlines = Vec::new();
    if opts.max_streamlines > 0 {
        let max_lines = if pressure { opts.max_streamlines.min(18) } else { opts.max_streamlines };
        streamlines = trace_velocity_streamlines(sol.origin, sol.h, sol.dims, &vel_vis, &vol.values, min_v, max_v, colormap, max_lines, opts.streamline_radius_mm);
        if pressure {
            // In pressure mode, render streamlines thinner and in refined dark graphite so they reveal
            // 3D trajectories clearly without masking or clashing against the pressure colormap.
            for line in &mut streamlines {
                line.values.clear();
                line.color = [0.16, 0.19, 0.24];
                line.radius_mm = (line.radius_mm * 0.68).max(0.055);
            }
        }
    }

    let mut witnesses = Vec::new();
    if opts.include_witness && peak_val.is_finite() {
        let domain_hi: [f64; 3] = std::array::from_fn(|k| sol.origin[k] + sol.dims[k] as f64 * sol.h);
        let wit_r = (0.04 * bounds_diag((sol.origin, domain_hi))).clamp(0.9, 8.0);
        let display_peak = if global_max.is_finite() { global_max } else { peak_val };
        let (wid, label, detail) = if pressure {
            (
                format!("{flow_name}:peak-pressure"),
                format!("Peak {display_peak:.0} Pa"),
                format!("Maximum static pressure in '{flow_name}' ({} fluid cells)", sol.report.fluid_cells),
            )
        } else {
            (
                format!("{flow_name}:peak-velocity"),
                format!("Peak {display_peak:.2} m/s"),
                format!("Maximum flow speed in '{flow_name}' ({} fluid cells, Re {:.0})", sol.report.fluid_cells, sol.report.reynolds),
            )
        };
        witnesses.push(peak_witness(wid, label, detail, WitnessSeverity::Info, peak_pos, wit_r, 3.0));
    }

    let (id, title, units) = if pressure { ("pressure", "Pressure", "Pa") } else { ("velocity", "Velocity", "m/s") };
    let ov = volume_overlay(format!("flow:{flow_name}:{id}"), title, units, (min_v, max_v, center), colormap, vol, true);
    Ok(SimOverlay { polylines: streamlines, witnesses, ..ov })
}

/// Select pressure colormap and `[min, max]` range so the scale encompasses any verified interior
/// peak (preventing a Peak witness from exceeding its own stated colorbar range).
fn pressure_colormap_range(vals: &[f32], interior_peak: Option<f32>) -> Option<(Colormap, f32, f32, Option<f32>)> {
    let (p01, p99) = robust_percentile_range(vals, 0.01, 0.99)?;
    let peak = interior_peak.filter(|v| v.is_finite());
    let truly_diverging = p01 < 0.0 && p99 > 0.0 && (-p01) > 0.15 * p99 && p99 > 0.15 * (-p01);
    if truly_diverging {
        let m = (-p01).max(p99).max(peak.map_or(0.0, f32::abs));
        Some((Colormap::Coolwarm, -m, m, Some(0.0)))
    } else {
        let lo = if p01 < 0.0 || p01 < 0.05 * p99.abs() { 0.0 } else { p01 };
        let hi = p99.max(peak.unwrap_or(p99)).max(lo + 1e-3);
        Some((Colormap::Inferno, lo, hi, None))
    }
}

fn robust_percentile_range(values: &[f32], q_lo: f32, q_hi: f32) -> Option<(f32, f32)> {
    let mut finite: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return None;
    }
    finite.sort_by(|a, b| a.total_cmp(b));
    let n = finite.len();
    if n < 64 {
        return Some((finite[0], finite[n - 1]));
    }
    let i_lo = ((q_lo * (n - 1) as f32).floor() as usize).min(n - 1);
    let i_hi = ((q_hi * (n - 1) as f32).ceil() as usize).min(n - 1);
    let (lo, hi) = (finite[i_lo], finite[i_hi]);
    if hi > lo { Some((lo, hi)) } else { Some((finite[0], finite[n - 1])) }
}

/// A visible overlay of one opaque scalar volume over every part (`(min, max, center)` its range).
fn volume_overlay(id: String, title: &str, units: &str, (min, max, center): (f32, f32, Option<f32>), colormap: Colormap, volume: ScalarVolume, fluid: bool) -> SimOverlay {
    SimOverlay {
        id,
        title: title.into(),
        visible: true,
        scalar: Some(ScalarFieldOverlay {
            units: units.into(),
            min,
            max,
            center,
            colormap,
            opacity: 1.0,
            volume: Some(volume),
            part_values: BTreeMap::new(),
            part_filter: Vec::new(),
            fluid,
        }),
        vectors: Vec::new(),
        polylines: Vec::new(),
        witnesses: Vec::new(),
    }
}

/// A peak probe at `at`, the camera framing `focus` times its radius around it.
fn peak_witness(id: String, label: String, detail: String, severity: WitnessSeverity, at: [f32; 3], radius_mm: f32, focus: f32) -> WitnessOverlay {
    WitnessOverlay {
        id,
        label,
        detail,
        severity,
        geometry: WitnessGeometry::Point { at_mm: at },
        radius_mm,
        parts: Vec::new(),
        camera_focus: Some(FocusTarget { target_mm: at, radius_mm: radius_mm * focus, direction: None }),
    }
}

fn bounds_diag((lo, hi): ([f64; 3], [f64; 3])) -> f32 {
    let d2: f64 = (0..3).map(|k| (hi[k] - lo[k]).max(0.0).powi(2)).sum();
    let d = d2.sqrt() as f32;
    if d.is_finite() && d > 1e-3 { d } else { 100.0 }
}

fn finite3(u: [f64; 3]) -> bool {
    u[0].is_finite() && u[1].is_finite() && u[2].is_finite()
}

fn norm3(u: [f64; 3]) -> f64 {
    (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt()
}

fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

/// The center (mm) of grid cell `i` of a grid with minimum corner `origin` and cells `h` wide.
fn cell_center(origin: [f64; 3], h: f64, i: [usize; 3]) -> [f64; 3] {
    std::array::from_fn(|k| origin[k] + (i[k] as f64 + 0.5) * h)
}

/// Zero-conflict helper for CFD / `research/flow` (or any 3D velocity/pressure field producer)
/// to package a scalar grid + optional streamlines into a portable `SimOverlay` / `.inkv`.
pub fn flow_field_to_overlay(
    id: impl Into<String>,
    title: impl Into<String>,
    units: impl Into<String>,
    colormap: Colormap,
    center: Option<f32>,
    volume: ScalarVolume,
    streamlines: Vec<PolylineOverlay>,
) -> Result<SimOverlay, String> {
    if !volume.is_valid() {
        return Err("flow scalar volume has invalid dims, step, or value count".into());
    }
    let (min, max) = volume.finite_range().ok_or("flow scalar volume has no finite samples")?;
    let ov = volume_overlay(id.into(), &title.into(), &units.into(), (min, max, center), colormap, volume, true);
    Ok(SimOverlay { polylines: streamlines, ..ov })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_field_name_parsing_handles_aliases() {
        assert_eq!(FlowOverlayField::from_name("velocity"), Some(FlowOverlayField::Velocity));
        assert_eq!(FlowOverlayField::from_name("SPEED"), Some(FlowOverlayField::Velocity));
        assert_eq!(FlowOverlayField::from_name("pressure"), Some(FlowOverlayField::Pressure));
        assert_eq!(FlowOverlayField::from_name("p"), Some(FlowOverlayField::Pressure));
        assert_eq!(FlowOverlayField::from_name("vorticity"), None);
    }

    #[test]
    fn pressure_range_covers_interior_peak_above_p99() {
        // 200 cells in [0..18] Pa plus 1 localized interior stagnation cell at 30 Pa (above p99).
        let mut vals: Vec<f32> = (0..200).map(|i| (i as f32 / 199.0) * 18.0).collect();
        vals.push(30.0);
        let (cmap, lo, hi, center) = pressure_colormap_range(&vals, Some(30.0)).unwrap();
        assert_eq!(cmap, Colormap::Inferno);
        assert_eq!(lo, 0.0);
        assert!(hi >= 30.0 - 1e-4, "upper bound {hi} must cover interior peak 30 Pa");
        assert_eq!(center, None);

        // Truly diverging field preserves symmetric Coolwarm range covering the interior peak.
        let mut div: Vec<f32> = (-100..=100).map(|i| i as f32 * 0.1).collect();
        div.push(15.0);
        let (dcmap, dlo, dhi, dcenter) = pressure_colormap_range(&div, Some(15.0)).unwrap();
        assert_eq!(dcmap, Colormap::Coolwarm);
        assert!((dlo + 15.0).abs() < 1e-4 && (dhi - 15.0).abs() < 1e-4);
        assert_eq!(dcenter, Some(0.0));
    }
}
