//! Swept clearance of the whole toolhead along every move of the skin pass.

use super::super::footprint::dist3;
use super::super::scan::{bead_width_from_area, lowered_on_bed, surface_normal};
use super::super::{Move, bead_height_from_area};
use super::{CREST_TOLERANCE_MM, Reread, is_leveling, is_skin, is_wipe};
use crate::error::Result;
use crate::toolhead::{ClearanceChecker, DepositedBead, Motion};
use rayon::prelude::*;

/// The smallest clearance over all moves is resolved to within this (mm).
const SWEEP_TOLERANCE_MM: f64 = 0.005;

/// Moves, spread over the pass, swept first to find a clearance that prunes most of the others.
const SAMPLE_SWEEPS: usize = 256;

/// What was printed when a move ran, which decides what it is swept against.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// Still lifting off the last planar layer: only the planar layers up to that height.
    Liftoff,
    /// During the leveling pass: the planar beads the program left and the leveling beads.
    Leveling,
    /// Everything the program ever lays down.
    Finish,
}

/// One straight stretch of nozzle motion to certify.
struct Sweep {
    index: usize,
    from: [f64; 3],
    to: [f64; 3],
    motion: Motion,
    phase: Phase,
}

/// What [`sweep_clearance`] measured over the skin pass.
pub(super) struct Clearance {
    pub(super) swept_moves_checked: usize,
    pub(super) arc_moves_in_pass: usize,
    pub(super) min_clear: f64,
    pub(super) min_point: Option<[f64; 3]>,
    pub(super) certified_clear: f64,
    pub(super) certified_tip: f64,
    pub(super) toolhead_collisions: usize,
}

/// Sweep the toolhead envelope along every bead, rapid, plunge and lift of the skin pass.
pub(super) fn sweep_clearance(
    cx: &Reread,
    last_planar_z: f64,
    max_printed_z: f64,
    in_bed: &impl Fn([f64; 3]) -> bool,
    layer_height_at: &impl Fn(f64) -> f64,
) -> Result<Clearance> {
    let Reread {
        placed,
        toolhead,
        r,
        moves,
        pass_start,
        finish_start,
        level_offset,
        fil_area,
        flow_ratio,
        ..
    } = *cx;
    let pass = &moves[pass_start..];

    // Toolhead clearance over the whole of every move of the pass.
    //
    // A bead is swept with its tip allowed on the surface it prints, and so is a wipe back along
    // it. A straight vertical move that ends where a bead starts, or starts where a bead or a
    // wipe ended, is a plunge or a lift and gets the same allowance at the surface it touches.
    // Every other move is a travel and must keep the whole nozzle clear.
    //
    // Until the nozzle first moves sideways it is still lifting off the last planar bead, when
    // only the planar layers up to that height exist. From then on everything the program ever
    // lays down counts as printed, so the skin's own beads are obstacles whatever their order;
    // except that while a leveling pass runs under a finishing shell, the shell does not exist
    // yet and the part stands only as the planar beads left and the leveling beads.
    let moving: Vec<usize> = (pass_start..moves.len())
        .filter(|&k| moves[k].length() > 1e-6)
        .collect();
    let before_pass = (0..pass_start).rev().find(|&k| moves[k].length() > 1e-6);
    let liftoff_len = moving
        .iter()
        .position(|&k| {
            let m = &moves[k];
            (m.to[0] - m.from[0]).hypot(m.to[1] - m.from[1]) > 1e-6
        })
        .unwrap_or(moving.len());
    // The leveling pass rides the true surface lowered, whose normal is the true surface's
    // straight above.
    let touched_normal = |bead: &Move, at: [f64; 3]| {
        if is_skin(bead) || is_wipe(bead) {
            surface_normal(placed, [at[0], at[1], at[2] + cx.offset_of(bead)])
        } else {
            [0.0, 0.0, 1.0]
        }
    };
    let arc_moves_in_pass = moving.iter().filter(|&&k| moves[k].arc.is_some()).count();
    let mut sweeps: Vec<Sweep> = Vec::with_capacity(moving.len());
    for (n, &k) in moving.iter().enumerate() {
        let m = &moves[k];
        if !in_bed(m.from) || !in_bed(m.to) {
            // Already a failure; there is nothing on the machine to sweep.
            continue;
        }
        let phase = if n < liftoff_len {
            Phase::Liftoff
        } else if level_offset > 0.0 && k < finish_start {
            Phase::Leveling
        } else {
            Phase::Finish
        };
        if is_skin(m) || is_wipe(m) {
            let mid = std::array::from_fn(|a| 0.5 * (m.from[a] + m.to[a]));
            sweeps.push(Sweep {
                index: k,
                from: m.from,
                to: m.to,
                motion: Motion::Extrude {
                    surface_normal: touched_normal(m, mid),
                },
                phase,
            });
            continue;
        }
        let prev = if n > 0 {
            Some(moving[n - 1])
        } else {
            before_pass
        };
        let lifts_off = prev.map(|p| &moves[p]).filter(|b| {
            (b.extrudes() || is_wipe(b) || (n == 0 && b.wipe && !b.rapid && b.length() > 1e-6))
                && dist3(b.to, m.from) < 1e-6
        });
        let touches_down = moving
            .get(n + 1)
            .map(|&p| &moves[p])
            .filter(|b| b.extrudes() && dist3(m.to, b.from) < 1e-6);
        let vertical = m.arc.is_none() && (m.to[0] - m.from[0]).hypot(m.to[1] - m.from[1]) < 1e-6;
        let dz = m.to[2] - m.from[2];
        // Only a straight upward move lifting off an extrusion, or a straight downward move
        // plunging onto one (never both), receives tip-contact permission, and only at its
        // fixed touching endpoint.
        let motion = if vertical
            && dz < -1e-6
            && let Some(bead) = touches_down
            && lifts_off.is_none()
        {
            Motion::Touch {
                surface_normal: touched_normal(bead, m.to),
                anchor_bed_mm: m.to,
            }
        } else if vertical
            && dz > 1e-6
            && let Some(bead) = lifts_off
            && touches_down.is_none()
        {
            Motion::Touch {
                surface_normal: touched_normal(bead, m.from),
                anchor_bed_mm: m.from,
            }
        } else {
            Motion::Travel
        };
        let pts = if m.arc.is_some() {
            m.polyline(0.2)
        } else {
            vec![m.from, m.to]
        };
        sweeps.extend(pts.windows(2).map(|w| Sweep {
            index: k,
            from: w[0],
            to: w[1],
            motion,
            phase,
        }));
    }
    // Reconstruct the deposited beads from G-code so sweeps check against actual printed
    // plastic (including any bead outside the design SDF), not only the design surface.
    let beads_from = |slice: &[Move], include_on_surface_skin: bool| -> Vec<DepositedBead> {
        let mut out = Vec::new();
        for m in slice {
            if !m.extrudes() || m.length() <= 1e-6 {
                continue;
            }
            // Extruding moves iron their own on-surface skin bead flush to the design SDF, so
            // exclude on-surface skin beads from the extrude checker while keeping EVERY skin
            // bead (including sloped downhill crowns) in the travel/touch checker.
            if !include_on_surface_skin
                && is_skin(m)
                && placed.eval(m.from) <= CREST_TOLERANCE_MM
                && placed.eval(m.to) <= CREST_TOLERANCE_MM
            {
                continue;
            }
            let area = (m.e * fil_area / m.length()) / flow_ratio;
            let (half_width_mm, height_mm) = if is_skin(m) {
                (
                    0.5 * r.width,
                    bead_height_from_area(r.width, area).max(0.05),
                )
            } else {
                let h = layer_height_at(m.to[2]);
                (0.5 * bead_width_from_area(h, area).max(0.1), h)
            };
            let pts = if m.arc.is_some() {
                m.polyline(0.1)
            } else {
                vec![m.from, m.to]
            };
            for w in pts.windows(2) {
                out.push(DepositedBead {
                    from: w[0],
                    to: w[1],
                    half_width_mm,
                    height_mm,
                });
            }
        }
        out
    };
    let planar_beads = beads_from(&moves[..pass_start], true);
    if cx.cfg.surface.is_some() {
        // Directed passes can precede taller layers. The design is a target,
        // never an obstacle. Include only beads committed before each sweep.
        let mut history = planar_beads
            .into_iter()
            .chain(cx.prior.iter().copied())
            .map(|b| (0, b))
            .collect::<Vec<_>>();
        for (k, m) in pass.iter().enumerate() {
            for b in beads_from(std::slice::from_ref(m), true) {
                history.push((pass_start + k + 1, b));
            }
        }
        return chronological(cx, &sweeps, &history, arc_moves_in_pass);
    }
    let pass_extrude_beads = beads_from(pass, false);
    let pass_travel_beads = beads_from(pass, true);
    // While the leveling pass runs, the finishing shell is not there: under the footprint the
    // part stands only as high as the leveling surface, the part lowered by the shell's
    // thickness. Every planar bead the program left counts as printed on top of that, and the
    // leveling beads count as the finishing beads do later: those riding the lowered surface are
    // the lowered part on a bead, the others obstacles; and every one of them on a travel.
    let leveling: Vec<Move> = pass.iter().filter(|m| is_leveling(m)).copied().collect();
    let lowered = if leveling.is_empty() {
        None
    } else {
        Some(lowered_on_bed(placed, &cx.plan.machine, level_offset)?)
    };
    let leveling_checkers = match &lowered {
        None => None,
        Some(low) => {
            let off_surface: Vec<Move> = leveling
                .par_iter()
                .filter(|m| {
                    low.eval(m.from) > CREST_TOLERANCE_MM || low.eval(m.to) > CREST_TOLERANCE_MM
                })
                .copied()
                .collect();
            let low_base = ClearanceChecker::new(toolhead, low, f64::INFINITY)?
                .with_tolerance(SWEEP_TOLERANCE_MM)?;
            let planar_low =
                ClearanceChecker::filter_protruding_beads(low, f64::INFINITY, planar_beads.clone());
            let mut extrude = planar_low.clone();
            extrude.extend(ClearanceChecker::filter_protruding_beads(
                low,
                f64::INFINITY,
                beads_from(&off_surface, true),
            ));
            let mut travel = planar_low;
            travel.extend(ClearanceChecker::filter_protruding_beads(
                low,
                f64::INFINITY,
                beads_from(&leveling, true),
            ));
            Some((
                low_base.clone().with_protruding_beads(extrude),
                low_base.with_protruding_beads(travel),
            ))
        }
    };
    let placed_base = ClearanceChecker::new(toolhead, placed, max_printed_z)?
        .with_tolerance(SWEEP_TOLERANCE_MM)?;
    let planar_placed =
        ClearanceChecker::filter_protruding_beads(placed, max_printed_z, planar_beads.clone());
    let mut extrude_beads = planar_placed.clone();
    extrude_beads.extend(ClearanceChecker::filter_protruding_beads(
        placed,
        max_printed_z,
        pass_extrude_beads,
    ));
    let mut travel_beads = planar_placed;
    travel_beads.extend(ClearanceChecker::filter_protruding_beads(
        placed,
        max_printed_z,
        pass_travel_beads,
    ));
    let liftoff_checker =
        ClearanceChecker::new(toolhead, placed, last_planar_z)?.with_deposited_beads(planar_beads);
    let extrude_checker = placed_base.clone().with_protruding_beads(extrude_beads);
    let travel_checker = placed_base.with_protruding_beads(travel_beads);
    // Sweep `moves`, pruning each against `known` and the closer moves of its own chunk. Chunks
    // must not share a running minimum: the bounds and the reported point would then depend on
    // which worker got there first.
    type Swept = (f64, Option<[f64; 3]>, f64, f64, usize);
    let sweep_all = |moves: &[&Sweep], known: f64| -> Result<Swept> {
        let chunks = moves
            .par_chunks(16)
            .map(|chunk| -> Result<Swept> {
                let mut best = known;
                let mut point = None;
                let mut certified = f64::INFINITY;
                let mut tip = f64::INFINITY;
                let mut hits = 0usize;
                for s in chunk {
                    let contact = matches!(s.motion, Motion::Extrude { .. } | Motion::Touch { .. });
                    let checker = match (s.phase, &leveling_checkers) {
                        (Phase::Liftoff, _) => &liftoff_checker,
                        (Phase::Leveling, Some((extrude, travel))) => {
                            if contact {
                                extrude
                            } else {
                                travel
                            }
                        }
                        _ if contact => &extrude_checker,
                        _ => &travel_checker,
                    };
                    let threshold = if s.phase == Phase::Liftoff {
                        f64::INFINITY
                    } else {
                        best.max(0.0)
                    };
                    let c = checker.check_sweep(s.from, s.to, s.motion, threshold)?;
                    if c.collides {
                        hits += 1;
                    }
                    certified = certified.min(c.lower_bound_mm);
                    tip = tip.min(c.tip_lower_bound_mm);
                    if c.exact && c.clearance_mm < best {
                        best = c.clearance_mm;
                        point = Some(c.point_bed_mm);
                    }
                }
                Ok((best, point, certified, tip, hits))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(chunks
            .into_iter()
            .fold((known, None, f64::INFINITY, f64::INFINITY, 0), |a, b| {
                let (best, point) = if b.0 < a.0 { (b.0, b.1) } else { (a.0, a.1) };
                (best, point, a.2.min(b.2), a.3.min(b.3), a.4 + b.4)
            }))
    };
    let all: Vec<&Sweep> = sweeps.iter().collect();
    let stride = all.len().div_ceil(SAMPLE_SWEEPS).max(1);
    let sample: Vec<&Sweep> = sweeps.iter().step_by(stride).collect();
    let (known, known_point, ..) = sweep_all(&sample, f64::INFINITY)?;
    let (min_clear, closer_point, certified_clear, certified_tip, toolhead_collisions) =
        sweep_all(&all, known)?;
    let min_point = closer_point.or(known_point);
    Ok(Clearance {
        swept_moves_checked: sweeps.len(),
        arc_moves_in_pass,
        min_clear,
        min_point,
        certified_clear,
        certified_tip,
        toolhead_collisions,
    })
}

/// The distance search is capped at one bead width. Outside the swept
/// bounding boxes grown by that distance a strand cannot affect the result.
/// The zero-height cutoff leaves only the bed under the model in the SDF.
fn chronological(
    cx: &Reread,
    sweeps: &[Sweep],
    history: &[(usize, DepositedBead)],
    arcs: usize,
) -> Result<Clearance> {
    use crate::intent::Volume;
    let base =
        ClearanceChecker::new(cx.toolhead, cx.placed, 0.)?.with_tolerance(SWEEP_TOLERANCE_MM)?;
    let bodies = crate::toolhead::sweep_boxes(cx.toolhead, false);
    let cap = cx.r.width;
    let chunks = history
        .chunks(64)
        .map(|slice| {
            let mut b = Volume {
                min: [f64::INFINITY; 3],
                max: [f64::NEG_INFINITY; 3],
            };
            for (_, bead) in slice {
                let (lo, hi) = bead.aabb();
                for i in 0..3 {
                    b.min[i] = b.min[i].min(lo[i]);
                    b.max[i] = b.max[i].max(hi[i]);
                }
            }
            (b, slice)
        })
        .collect::<Vec<_>>();
    let results = sweeps
        .par_iter()
        .map(|s| {
            let mut candidates = vec![];
            let mut nearby = Vec::<Volume>::new();
            for &(mut b, follows, _) in &bodies {
                for i in 0..3 {
                    if i != 0 || follows {
                        b.min[i] += s.from[i].min(s.to[i]);
                        b.max[i] += s.from[i].max(s.to[i]);
                    }
                    b.min[i] -= cap;
                    b.max[i] += cap;
                }
                nearby.push(b);
            }
            for &(bounds, chunk) in &chunks {
                if chunk[0].0 > s.index {
                    break;
                }
                if !nearby.iter().any(|h| h.overlaps(bounds)) {
                    continue;
                }
                for &(time, b) in chunk {
                    if time > s.index {
                        break;
                    }
                    let (min, max) = b.aabb();
                    if nearby.iter().any(|h| h.overlaps(Volume { min, max })) {
                        candidates.push(b)
                    }
                }
            }
            base.clone()
                .with_protruding_beads(candidates)
                .check_sweep(s.from, s.to, s.motion, cap)
        })
        .collect::<Result<Vec<_>>>()?;
    let mut out = Clearance {
        swept_moves_checked: sweeps.len(),
        arc_moves_in_pass: arcs,
        min_clear: cap,
        min_point: None,
        certified_clear: cap,
        certified_tip: cap,
        toolhead_collisions: 0,
    };
    for c in results {
        if c.clearance_mm < out.min_clear {
            out.min_clear = c.clearance_mm;
            out.min_point = Some(c.point_bed_mm)
        }
        out.certified_clear = out.certified_clear.min(c.lower_bound_mm);
        out.certified_tip = out.certified_tip.min(c.tip_lower_bound_mm);
        out.toolhead_collisions += usize::from(c.collides);
    }
    Ok(out)
}
