//! `ink flow`: run a (flow ...) and answer its ports, forces and walls.

use crate::{FlowDef, Progress, Regime, Spread};
use ink_lang::InkError;
use ink_lang::claims::progress;
use ink_lang::command::{Args, Command, Opt, Records, form_named, inexact_reads, measured, n, parse_points, solved, v3};
use ink_lang::view::ModelView;
use serde_json::{Value as J, json};

mod band;
pub(crate) use band::*;
mod grids;
pub(crate) use grids::*;
mod status;
use status::*;
#[cfg(test)]
mod tests;

/// The package's commands.
pub(crate) static COMMANDS: [Command; 1] = [Command {
    name: "flow",
    options: &[Opt::reads("name"), Opt::reads("res"), Opt::reads("points"), Opt::reads("keys"), Opt::reads("placements"), Opt::reads("setup")],
    help: "Run a (flow ...): incompressible flow (steady, or averaged where unsteady) and conjugate heat, by lattice
                Boltzmann on a GPU, or on the CPU by Mesa's lavapipe (INK_GPU=llvmpipe); the fluid is where the shape is
                negative, its walls the field's, no mesh. Gives port pressures and flows, pressure drop, drag and
                temperatures, each with a band measured over placements of the lattice among the cells and at twice and
                four times the cell size (about 4.3 runs' time; where four times closes a passage, at 1.41 times instead:
                about 5.3). ink spec --section Flow: the form.
                [--name NAME] (needed where the file has more than one) [--res MM] (the cell size; default the flow's)
                [--placements N] (4; 1: one run, no band) [--points '[[x,y,z]]'] (probe velocity and pressure) [--keys K]
                [--setup] (set up only, nothing stepped: the lattice built, its cells, time step and warnings (thin
                solids, moved walls, ports), in the run's keys, in the seconds its setup takes; no results or probes)
                example: ink flow examples/pipe.ink",
    tool: r#"Runs a (flow ...) on a GPU or lavapipe: port pressures, flows, drag, heat, each with a measured band (runs it at 4 placements of its lattice, each at 2 and 4 times the cell size; placements 1: one run, no band). {"name": "duct", "res": 1, "placements": 4, "points": [[0, 0, 10]], "keys": "pressure_mpa"}; set up only, nothing stepped: {"setup": true}"#,
    run: ink_lang::command::Run::Model(cmd_flow),
}];

/// Seconds between a running flow's progress lines.
const PROGRESS_S: f64 = 2.0;

fn cmd_flow(s: &mut ModelView, a: &Args) -> Result<J, InkError> {
    solved(s)?;
    let name = form_named::<FlowDef>(s, "flow", a, "name")?;
    let placements = match a.f64("placements")? {
        None => PLACEMENTS,
        Some(k) if (1.0..=T95.len() as f64 + 1.0).contains(&k) && k.fract() == 0.0 => k as usize,
        Some(k) => {
            return Err(InkError::msg(format!(
                "--placements is a whole number from 1 to {}, got {k}: the runs with the lattice moved among the cells that measure the answer's band (1: one run, no band)",
                T95.len() + 1
            )));
        }
    };
    let ctx = s.ctx.clone();
    let res = a.cell("res")?;
    let points = a.get("points").map(|_| parse_points(a)).transpose()?;
    let mut out = if a.flag("setup")? {
        set_up_only(&mut s.doc, &ctx, &name, res)?
    } else {
        let (sol, mut out, _) = banded(&mut s.doc, &ctx, &name, res, None, placements, true, points.is_some())?;
        if let Some(pts) = points {
            let probes: Vec<J> = pts
                .iter()
                .map(|p| {
                    let c: [f64; 3] = std::array::from_fn(|k| ((p[k] - sol.origin[k]) / sol.h).floor());
                    let idx = (0..3).all(|k| c[k] >= 0.0 && (c[k] as usize) < sol.dims[k]).then(|| ink_core::grid::index(c.map(|v| v as usize), sol.dims));
                    match idx {
                        Some(l) => json!({"point": v3(*p), "velocity_mm_s": v3(sol.velocity[l]), "pressure_mpa": n(sol.pressure[l])}),
                        None => json!({"point": v3(*p), "outside": true}),
                    }
                })
                .collect();
            out["probes"] = Records::new(a).shape(probes, &["outside"])?;
        }
        out
    };
    if let Some(e) = s.doc.ext.iter().find(|e| e.name == name) {
        let roots = s.doc.form_inputs(e);
        inexact_reads(s, &mut out, &roots);
    }
    Ok(out)
}

/// `ink flow --setup`: the flow's lattice built (its geometry, ports and
/// kernels: what a run's first seconds find) and not stepped, in `ink
/// flow`'s keys. It does not wait for another process's turn on the GPU
/// (`gpu::Turn`): a setup is seconds, and a run beside it may hold the GPU
/// for hours.
fn set_up_only(doc: &mut ink_lang::Doc, ctx: &crate::eval::Ctx, name: &str, res: Option<f64>) -> Result<J, InkError> {
    let waited = ink_lbm::wait_for_turns(false);
    let sol = crate::run_with(doc, ctx, name, res, None, [0.0; 3], false, &mut |p: &Progress| p.lattice.is_none());
    ink_lbm::wait_for_turns(waited);
    let sol = sol?;
    let r = &sol.report;
    Ok(json!({
        "setup_only": true,
        "flow": name, "res": n(sol.res),
        "grid": {"cells": r.cells, "fluid_cells": r.fluid_cells, "dims": sol.dims},
        "solver": {"adapter": r.adapter, "lattice": {"dx_mm": n(sol.h), "dt_s": n(r.dt), "tau": n(r.tau), "u_lb": n(r.u_lb)},
                   "warnings": r.warnings, "seconds": {"setup": n(r.setup_seconds)}},
        "ports": r.ports.iter().enumerate().map(|(i, (k, ..))| match r.sections.get(i).copied().flatten() {
            Some((area, diameter)) => json!({"name": k, "section": {"area_mm2": n(area), "diameter_mm": n(diameter)}}),
            None => json!({"name": k, "section": null}),
        }).collect::<Vec<_>>(),
    }))
}

/// A flow's answer (`answer`), run with its lattice where the fluid begins
/// (field results as asked), and with `placements` over 1 its band
/// (`measure_band`), with `coarser` its grid's part from runs at twice and
/// four times the cell size (a claim's ladder reads those itself): the run
/// its answer is, the answer, and its band as its metrics read it (`Band`;
/// the answer states the same one).
///
/// `level_as`: the run whose level of its own a refined flow takes or
/// leaves (`crate::run_with`): None, as the answer's own cells have it; a
/// claim's other grids give the claim's own (`forms::FlowDef::run`). Every
/// other run of the band is given the answer's (`Solution::level`), so each
/// has that level round what the answer's run put it round, or none.
#[allow(clippy::too_many_arguments)]
pub(crate) fn banded(
    doc: &mut ink_lang::Doc,
    ctx: &crate::eval::Ctx,
    name: &str,
    res: Option<f64>,
    level_as: Option<crate::LevelAs>,
    placements: usize,
    coarser: bool,
    field_results: bool,
) -> Result<(crate::Solution, J, Option<Band>), InkError> {
    // the free stream, which drag is along
    let stream = doc.pick::<FlowDef>("flow", Some(name))?.faces.iter().flatten().find_map(|f| match f {
        ink_lbm::Face::Free(v) if ink_core::v3::norm(*v) > 0.0 => Some(ink_core::v3::scale(*v, 1.0 / ink_core::v3::norm(*v))),
        _ => None,
    });
    let deadline = ink_lang::command::limit();
    let started = unix();
    let label = |k: usize, coarse: u32| {
        let at = match coarse {
            0 => "",
            1 => ", at twice the cell size",
            2 => ", at four times the cell size",
            _ => ", at 1.41 times the cell size",
        };
        if placements > 1 { format!("{} of {placements}{at}", k + 1) } else { String::new() }
    };
    // (told a run's level, the answer's is that run's: what its own band's
    // runs are told in turn)
    let (sol, stopped) = placement(doc, ctx, name, res, level_as, [0.0; 3], field_results, deadline, None, &label(0, 0))?;
    let (mut out, metrics) = answer(name, &sol, stopped, field_results, stream);
    let band = (placements > 1).then(|| measure_band(doc, ctx, name, &sol, &out, metrics, placements, coarser, deadline, unix() - started, stream, &label));
    if let Some(band) = &band {
        if let (Some(w), Some(ws)) = (&band.incomplete, out["solver"]["warnings"].as_array_mut()) {
            ws.push(json!(format!("the answer's band is incomplete: {w}")));
        }
        out["band"] = band.json();
    }
    Ok((sol, out, band))
}

/// Why none of the band's runs on cells of `h` 2^`level` is taken, if none
/// is, found before any of them steps by setting each up (geometry,
/// relaxation time: `crate::preflight`) at each of `placements`: a run that
/// would be refused, or whose fluid joins the ports otherwise than the
/// answer's does (`base`, the first placement's on cells of h, set up once:
/// a passage narrower than these cells closed), changes the problem, and
/// placements that leave it out are not a sample of where the lattice sits:
/// the cell size is dropped, and the band says why. It is asked before a
/// cell size's first run (`measure_band`), so a call whose time limit
/// leaves no run sets nothing up. The answer's own run (the first
/// placement, cells of h) is not judged here: it runs, and fails as it
/// fails.
#[allow(clippy::too_many_arguments)]
fn rung(doc: &mut ink_lang::Doc, ctx: &crate::eval::Ctx, name: &str, h: f64, level: u32, placements: usize, base: &mut Option<Option<Vec<Vec<usize>>>>) -> Option<String> {
    let base = base.get_or_insert_with(|| crate::preflight(doc, ctx, name, Some(h), [0.0; 3]).ok().map(|p| p.1)).clone()?;
    let ports: Vec<String> = doc.pick::<FlowDef>("flow", Some(name)).map(|f| f.ports.iter().map(|p| p.0.clone()).collect()).unwrap_or_default();
    let said = |g: &[Vec<usize>]| {
        g.iter().map(|g| g.iter().map(|&k| format!("'{}'", ports.get(k).map_or("?", |p| p.as_str()))).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("; ")
    };
    let at = h * CELLS[level as usize];
    for k in (0..placements).filter(|&k| k > 0 || level > 0) {
        let why = match crate::preflight(doc, ctx, name, Some(at), shift(k)) {
            Err(e) => e,
            Ok((_, g)) if g != base => {
                format!("its fluid joins the ports as {} (on the answer's cells, {}): a passage narrower than these cells closes", said(&g), said(&base))
            }
            Ok(_) => continue,
        };
        return Some(format!("placement {} (shift {:?} cells) at {at} mm cells is refused before a step: {why}", k + 1, shift(k).map(|v| (v * 1e3).round() / 1e3), at = mm(at)));
    }
    None
}

fn unix() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// One run of the flow, its lattice moved by `shift` of a cell along each
/// axis, its level of its own taken as `level_as`'s
/// (`crate::run_with`), saying as it goes where it is, prefixed by
/// `label`. Where the call has a time limit (INK_DEADLINE, Unix seconds:
/// `ink mcp` sets it), or the run a `share` of it (seconds from its start),
/// the flow stops at the last check that ends before the sooner, or sooner
/// if its steps slow or its checks' trend makes it steady only past it
/// (`deadline_stop`), and answers with the state reached, as one whose
/// steps ran out does (the second value: why it stopped). As it runs it
/// reports where it is and, once its checks show a trend, when it would be
/// steady (ink_lang::claims::progress: `ink mcp` gives it as progress, and
/// as the answer so far if it is stopped first).
#[allow(clippy::too_many_arguments)]
fn placement(
    doc: &mut ink_lang::Doc,
    ctx: &crate::eval::Ctx,
    name: &str,
    res: Option<f64>,
    level_as: Option<crate::LevelAs>,
    shift: [f64; 3],
    field_results: bool,
    deadline: Option<f64>,
    share: Option<f64>,
    label: &str,
) -> Result<(crate::Solution, Option<String>), InkError> {
    let mut stopped: Option<String> = None;
    // the sooner of the call's limit and the run's share, and what it is
    let own = share.map(|s| (unix() + s, format!("this run's share of the call's time limit ({s:.0} s)")));
    let limit = match (deadline.map(|d| (d, "the call's time limit".to_string())), own) {
        (Some(d), Some(o)) => Some(if o.0 < d.0 { o } else { d }),
        (d, o) => d.or(o),
    };
    // (the time and step of the first call after steps, and of the last)
    let (mut said, mut first, mut last) = (f64::NEG_INFINITY, None, f64::NAN);
    let mut watch = |p: &Progress| {
        let now = unix();
        // The steps' rate since the first sample's (which compiles the
        // kernels, on lavapipe for seconds; a retime keeps them), and the
        // time a sample's steps still queued take (`Gpu::pace`): the
        // last sample's.
        if p.steps == 0 {
            first = None;
        }
        let (queued, per_step) = match first {
            Some((t0, s0)) if p.steps > s0 => (now - last, Some((now - t0) / (p.steps - s0) as f64)),
            _ => (0.0, None),
        };
        if first.is_none() && p.steps > 0 {
            first = Some((now, p.steps));
        }
        last = now;
        if now - said >= PROGRESS_S || p.steps == 0 {
            said = now;
            progress(json!({"status": flow_status(p, per_step), "placement": label, "answer": flow_so_far(name, p)}));
        }
        let Some(why) = limit.as_ref().and_then(|(d, of)| deadline_stop(p, d - now - queued, per_step, of)) else { return true };
        stopped = Some(why);
        false
    };
    // With a time limit it does not wait for another process's turn on the
    // GPU (ink_lbm's gpu::Turn): it runs beside that process's work, and its
    // limit is kept as it is where they share the GPU.
    let waited = ink_lbm::wait_for_turns(limit.is_none());
    let sol = crate::run_with(doc, ctx, name, res, level_as, shift, field_results, &mut watch);
    ink_lbm::wait_for_turns(waited);
    Ok((sol?, stopped))
}

/// A solved flow's answer, as `ink flow` gives it (without probes), its
/// drag along `stream`, the free stream's direction, if it has one.
fn answer(name: &str, sol: &crate::Solution, stopped: Option<String>, field_results: bool, stream: Option<[f64; 3]>) -> (J, Vec<(Metric, f64)>) {
    let r = &sol.report;
    // (each metric's number is the one its claim reads: `metrics`)
    let metrics = metrics(sol, stream);
    let metric = |k: Metric| metrics.iter().find(|m| m.0 == k).map_or(J::Null, |m| n(m.1));
    let regime = match r.regime {
        Regime::Steady => json!({"kind": "steady"}),
        Regime::Unsteady { transient, averaged, fields, stationary, settled } => json!({"kind": "unsteady",
            "averaged_s": n(averaged), "transient_discarded_s": n(transient), "fields_averaged_s": n(fields), "stationary": stationary, "settled_to_1_percent": settled,
            "basis": "time averages over the check intervals (observed in eighths) after the transient MSER-5 cuts (the window starting again if a later cut passes it; the fields over the same window); 95% half-widths from the window's integrated autocorrelation time (Geyer's initial monotone sequence), given only where it spans 50 of them; run until each judged answer (wall forces, port flows and pressures; the fluid's momentum and energy only stationary) is known to 1% of its scale"}),
    };
    let mut warnings = r.warnings.clone();
    warnings.extend(sol.undecided());
    let out = json!({
        "flow": name, "res": n(sol.res),
        // An estimate, as a claim on it is: no guaranteed bound.
        "accuracy": J::Null, "grid": {"cells": r.cells, "fluid_cells": r.fluid_cells, "dims": sol.dims},
        "solver": {"method": "lattice Boltzmann (D3Q27, a cumulant collision, parametrized where the viscosity is low, Geier et al. 2015 and 2017; a sigma-model eddy viscosity), weakly compressible, run to a steady state or, not steady, time-averaged; no-slip walls at the field's zero (interpolated bounce-back on each link), a wall law on a body in a free stream past a boundary layer's transition (walls.wall_model)",
                   "regime": regime,
                   "adapter": r.adapter, "lattice": {"dx_mm": n(sol.h), "dt_s": n(r.dt), "tau": n(r.tau), "u_lb": n(r.u_lb), "density_spread": n(r.density_spread), "retimes": r.retimes, "mass_change": n(r.mass_change)},
                   "steps": r.steps, "check_interval_steps": r.interval,
                   "converged": r.converged, "stopped": stopped, "failure": sol.failure(), "relative_change_per_check": n(r.change), "steady_under": n(r.tol),
                   "change_history": history(&r.history), "warnings": warnings, "ms": n(r.ms),
                   "seconds": {"setup": n(r.setup_seconds), "stepping": n(r.seconds)}, "mlups": n(r.mlups)},
        "results": {
            MAX_SPEED: metric(Metric::MaxSpeed), "cell_reynolds": n(r.reynolds),
            "max_speed_basis": if field_results && sol.rms_speed.is_some() {
                "maximum magnitude of the every-step mean velocity over the averaging window"
            } else {
                "maximum magnitude of the sample-time mean velocity; the sampling stride can alias oscillations"
            },
            "cell_reynolds_basis": "max_speed_mm_s times the cell size divided by kinematic viscosity; uses the same mean velocity and sampling limitations as max_speed_mm_s",
            "ports": r.ports.iter().enumerate().map(|(i, (k, p, _))| {
                let q = metric(Metric::FlowIn(k.clone()));
                let (fs, ps) = r.port_spread.get(i).copied().unwrap_or((None, None));
                let mut port = match (r.port_reynolds.get(i).copied().flatten(), r.sections.get(i).copied().flatten()) {
                    (Some(re), Some((area, diameter))) => json!({"name": k, "pressure_mpa": n(*p), "flow_in_mm3_s": q, "reynolds": n(re),
                                       "section": {"area_mm2": n(area), "diameter_mm": n(diameter)}}),
                    (_, None) => json!({"name": k, "pressure_mpa": n(*p), "flow_in_mm3_s": q, "reynolds": null,
                                   "reynolds_unknown": "the port's sections close on themselves (their oriented area cancels, as round a port inside the passage): no cut across a passage"}),
                    (None, Some(_)) => json!({"name": k, "pressure_mpa": n(*p), "flow_in_mm3_s": q, "reynolds": null,
                                   "reynolds_unknown": "the solve took no step, so it measured no flow"}),
                };
                if fs.is_some() || ps.is_some() {
                    port["flow_spread"] = spread_json(fs, "mm3_s");
                    port["pressure_spread"] = spread_json(ps, "mpa");
                }
                port
            }).collect::<Vec<_>>(),
            "reynolds_basis": "an estimate per port, from its sections as round pipes: a section is a connected piece of where the port's region meets the rest of the fluid, its area the size of its faces' summed oriented areas, diameter sqrt(4 area / pi), Reynolds |flow| x diameter / (area x kinematic viscosity) of its share of the port's flow; the port's the largest of its sections'; a port cut at an angle to its passage reads low by sqrt(cos angle)",
            "force_on_solid_n": v3(r.force),
            // `drag` and `pressure-drop`, the flow's metrics
            "drag_n": metric(Metric::Drag(None)),
            "pressure_drop_mpa": metric(Metric::PressureDrop),
            "force_spread": r.force_spread.map(|f| f.iter().map(|s| spread_json(Some(*s), "n")).collect::<Vec<_>>()),
            "forces": r.pieces.iter().map(|(k, f, sp, unsettled)| {
                let mut piece = json!({"name": k, "force_n": v3(*f)});
                // (`drag` of the piece, `(of NAME)`)
                if stream.is_some() {
                    piece["drag_n"] = metric(Metric::Drag(Some(k.clone())));
                }
                if let Some(sp) = sp {
                    piece["force_spread"] = sp.iter().map(|s| spread_json(Some(*s), "n")).collect::<Vec<_>>().into();
                }
                if let Some(why) = unsettled {
                    piece["settled"] = false.into();
                    piece["why"] = (*why).into();
                }
                piece
            }).collect::<Vec<_>>(),
            "forces_basis": crate::FORCES_BASIS,
            "walls": r.walls.iter().map(|(ports, y, law)| json!({"ports": ports.iter().map(|&k| &r.ports[k].0).collect::<Vec<_>>(),
                "first_node_y_plus": {"min": n(y.min), "mean": n(y.mean), "max": n(y.max)}, "unknown_nodes": y.unknown,
                "wall_model": law.as_ref().map(|l| json!({"law": if l.law { crate::WALL_LAW } else { "none: the no-slip wall (interpolated bounce-back)" }, "nodes": l.nodes, "wall_nodes": l.wall_nodes, "boundary_layer_cells": l.layer_cells.map(n), "why": l.why}))})).collect::<Vec<_>>(),
            "walls_basis": crate::WALLS_BASIS,
        },
        "heat": r.heat.as_ref().map(|hr| json!({
            "max_solid_temperature": {"value": n(hr.max_solid.0), "at": v3(hr.max_solid.1)},
            "sources": hr.sources.iter().map(|(k, t)| json!({"name": k, "mean_temperature": n(*t)})).collect::<Vec<_>>(),
            "outlet_temperature": n(hr.outlet_temperature),
            "energy_balance_w": {"sources": n(hr.power_in), "carried_out_by_flow": n(hr.power_out)},
            "solver": {"iterations": hr.iterations, "corrections": hr.corrections, "relative_residual": n(hr.residual), "advection_settled": hr.settled},
        })),
        "note": "ports are regions held at a pressure, or (flow-rate inlets) fed their flow as a mass source, their pressure measured; flow_in is the volume flow from the port into the fluid (negative: leaving), measured as the mass crossing the port's edge; fields and port values are means: steady, over the last check interval; else over the times solver.regime states, the port values and force over averaged_s with their spread (pressure spreads in MPa), the fields over fields_averaged_s, and where averaged_s is 0 (stopped, or out of steps, before averaging) both over the run's last fields_averaged_s. Results are numerical estimates",
    });
    (out, metrics)
}
