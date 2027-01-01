//! Like holes spaced equally round a pitch circle, found and checked so an `EQ SP ON Ø… BC`
//! callout places every one of them as exactly as dimensioning it would.

use super::{BoltCircle, EQ_SP_POS};
use crate::geom::*;

/// The bolt circle like holes at `at` are spaced equally round, if they are one: three, or five
/// or more, on one circle about their middle and an equal angle apart (either with a hole on a
/// centre line of the view or clocked off both, in which case `clock_deg` gives the acute clocking
/// angle from the nearest cardinal axis). Every hole must sit within [`EQ_SP_POS`] of the place
/// the callout gives it (centre, pitch diameter, and an equal angle from the stated clocking):
/// a looser test of radius and angle apart once called three unrelated holes, 0.18 mm off their
/// circle and 0.47° off 120° apart, `EQ SP`. Four at 45 degrees are a bolt circle only about another
/// round feature's centre (`centres`): four at a rectangle's corners are dimensioned as such.
/// Four on the centre lines, or clocked off them at any other angle, are a bolt circle.
fn single_bolt_circle(at: &[P], dia: f64, centres: &[P]) -> Option<BoltCircle> {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};
    let count = at.len();
    if count < 3 {
        return None;
    }
    // Points equally spaced round a circle have its centre for their mean.
    let centre = [at.iter().map(|p| p[0]).sum::<f64>() / count as f64, at.iter().map(|p| p[1]).sum::<f64>() / count as f64];
    // The pitch diameter as it prints, to 0.01 mm, so the pattern checked is the one stated.
    let r = 0.5 * (200.0 * at.iter().map(|p| dist(*p, centre)).sum::<f64>() / count as f64).round() / 100.0;
    if r <= 0.5 * dia {
        return None;
    }
    let mut by_angle: Vec<(f64, P)> = at.iter().map(|p| (angle_of(centre, *p).rem_euclid(TAU), *p)).collect();
    by_angle.sort_by(|a, b| a.0.total_cmp(&b.0));
    let step = TAU / count as f64;
    // Whether the pattern a callout states, hole `k` (by angle) at `start + k * step` on radius
    // `r`, puts every hole within `EQ_SP_POS` of where it is: that bounds each one's radius and
    // its angle from the others at once.
    let fits = |start: f64| {
        by_angle.iter().enumerate().all(|(k, (_, p))| {
            let a = start + k as f64 * step;
            dist(*p, [centre[0] + r * a.cos(), centre[1] + r * a.sin()]) <= EQ_SP_POS
        })
    };
    // The start that fits them best: the mean of the holes' own, so none is favoured.
    let (sin, cos) = by_angle.iter().enumerate().map(|(k, (a, _))| a - k as f64 * step).fold((0.0, 0.0), |(s, c), a| (s + a.sin(), c + a.cos()));
    let start = sin.atan2(cos);
    if !fits(start) {
        return None;
    }
    // Square to the view where the pattern, turned to be symmetric about x or y (a hole every
    // `half` from that axis), still fits: the holes are where that symmetric pattern puts them.
    let half = PI / count as f64;
    let snap = |axis: f64, unit: f64| axis + ((start - axis) / unit).round() * unit;
    let square = [snap(0.0, half), snap(FRAC_PI_2, half)].into_iter().find(|&s| fits(s));
    let mut start = start;
    if let Some(phase) = square {
        // A hole on a centre line says where the rest are, and no clocking is dimensioned.
        // Straddling both centre lines (four at 45 degrees, eight at 22.5) the same callout
        // would read as well for the pattern turned half a step, so its clocking is stated.
        let on_centre_line = (0..count).any(|k| {
            let quarter = (phase + k as f64 * step) / FRAC_PI_2;
            (quarter - quarter.round()).abs() * FRAC_PI_2 * r <= EQ_SP_POS
        });
        // Four straddling are a square's corners, a bolt circle only about another round feature.
        if count == 4 && !on_centre_line && !centres.iter().any(|c| dist(*c, centre) <= EQ_SP_POS) {
            return None;
        }
        if on_centre_line {
            return Some(BoltCircle { centre, pcd: 2.0 * r, clock_deg: None, ref_hole_angle: phase.rem_euclid(TAU), ref_axis_angle: 0.0 });
        }
        start = phase;
    }
    // Clocked pattern: pick the hole closest in angle to a cardinal axis (preferring +x, +y, and
    // counter-clockwise above +x on ties) so the angular dimension is crisp and acute. Its angle
    // is its place in the fitted pattern, so the clocking stated is that pattern's.
    let cardinals = [0.0, FRAC_PI_2, PI, 3.0 * FRAC_PI_2];
    let mut best: Option<(f64, usize, bool, f64, usize)> = None; // (abs_diff, axis_rank, is_ccw, axis_ang, hole)
    for (rank, &ax) in cardinals.iter().enumerate() {
        for k in 0..count {
            let ha = (start + k as f64 * step).rem_euclid(TAU);
            let diff = (ha - ax + PI).rem_euclid(TAU) - PI;
            let abs_diff = diff.abs();
            let ccw = diff > 0.0;
            let better = match best {
                None => true,
                Some((ba, br, bc, _, _)) => {
                    if (abs_diff - ba).abs() > 1e-3 {
                        abs_diff < ba
                    } else if rank != br {
                        rank < br
                    } else {
                        ccw && !bc
                    }
                }
            };
            if better {
                best = Some((abs_diff, rank, ccw, ax, k));
            }
        }
    }
    let (abs_diff, _, ccw, ref_axis_angle, k) = best?;
    // The clocking as printed, to the fewest places (a tenth of a degree at least) at which the
    // pattern it states still fits; none that is not nought, and the holes are no bolt circle.
    let sign = if ccw { 1.0 } else { -1.0 };
    (1..=4).find_map(|places| {
        let q = 10f64.powi(places);
        let deg = (abs_diff.to_degrees() * q).round() / q;
        let ref_hole_angle = (ref_axis_angle + sign * deg.to_radians()).rem_euclid(TAU);
        (deg > 0.0 && fits(ref_hole_angle - k as f64 * step)).then_some(BoltCircle { centre, pcd: 2.0 * r, clock_deg: Some(deg), ref_hole_angle, ref_axis_angle })
    })
}

/// Whether `pts` form an axis-aligned Cartesian grid (every point shares its x and y with another).
fn is_cartesian_grid(pts: &[P], tol: f64) -> bool {
    pts.len() >= 4
        && pts
            .iter()
            .enumerate()
            .all(|(i, p)| pts.iter().enumerate().any(|(j, q)| i != j && (p[0] - q[0]).abs() <= tol) && pts.iter().enumerate().any(|(j, q)| i != j && (p[1] - q[1]).abs() <= tol))
}

/// Partition like holes at `at` into maximal disjoint bolt circles (concentric or spatially
/// separate, square or clocked) plus any leftover non-pattern hole indices.
pub(super) fn partition_bolt_circles(at: &[P], dia: f64, centres: &[P], ext: f64) -> (Vec<(Vec<usize>, BoltCircle)>, Vec<usize>) {
    if let Some(bc) = single_bolt_circle(at, dia, centres) {
        return (vec![((0..at.len()).collect(), bc)], Vec::new());
    }
    if at.len() < 3 {
        return (Vec::new(), (0..at.len()).collect());
    }
    // Holes on a candidate circle within the bound a bolt circle holds them to: a looser one
    // takes in a stray hole near the circle, which then refuses the whole.
    let tol = EQ_SP_POS;
    // Candidate circles `(centre, radius, has_round_centre)`.
    let mut cands: Vec<(P, f64, bool)> = Vec::new();
    let mut push_cand = |c: P, r: f64, has_round: bool| {
        if r <= 0.5 * dia || r > ext || !r.is_finite() {
            return;
        }
        if let Some(existing) = cands.iter_mut().find(|(ec, er, _)| dist(*ec, c) <= tol && (*er - r).abs() <= tol) {
            existing.2 |= has_round;
        } else {
            cands.push((c, r, has_round));
        }
    };
    let grid_all = is_cartesian_grid(at, tol);
    // 1. Circles concentric with existing round features (bores, bosses, outer rims).
    //    Guard against splitting an axis-aligned 3×3 square hole grid around a single bore into
    //    two concentric 4-bolt circles (radius `d` and `d * sqrt(2)`).
    for &c in centres {
        let mut radii: Vec<f64> = at.iter().map(|p| dist(*p, c)).collect();
        radii.sort_by(f64::total_cmp);
        let mut rings: Vec<(f64, usize)> = Vec::new();
        let mut i = 0;
        while i < radii.len() {
            let mut j = i + 1;
            while j < radii.len() && radii[j] - radii[i] <= 2.0 * tol {
                j += 1;
            }
            if j - i >= 3 {
                let r_mean = radii[i..j].iter().sum::<f64>() / (j - i) as f64;
                rings.push((r_mean, j - i));
            }
            i = j;
        }
        let is_square_grid_rings = grid_all && rings.len() == 2 && rings[0].1 == 4 && rings[1].1 == 4 && ((rings[1].0 / rings[0].0) - std::f64::consts::SQRT_2).abs() <= 0.02;
        if is_square_grid_rings {
            continue;
        }
        for (r_mean, _) in rings {
            push_cand(c, r_mean, true);
        }
    }
    // 2. Circumcircles of hole triples (discovers spatially separate bolt circles without central
    //    bores), skipped on plain axis-aligned Cartesian grids with no concentric round centres.
    let allow_triples = at.len() <= 24 && !grid_all;
    if allow_triples {
        for i in 0..at.len() {
            for j in i + 1..at.len() {
                for k in j + 1..at.len() {
                    if let Some((c, r)) = circle_through(at[i], at[j], at[k]) {
                        let has_round = centres.iter().any(|cc| dist(*cc, c) <= tol);
                        push_cand(c, r, has_round);
                    }
                }
            }
        }
    }
    let mut used = vec![false; at.len()];
    let mut circles: Vec<(Vec<usize>, BoltCircle)> = Vec::new();
    loop {
        let mut best: Option<(bool, usize, f64, Vec<usize>, BoltCircle)> = None;
        for &(c, r, has_round) in &cands {
            let members: Vec<usize> = (0..at.len()).filter(|&idx| !used[idx] && (dist(at[idx], c) - r).abs() <= tol).collect();
            if members.len() < 3 {
                continue;
            }
            let pts: Vec<P> = members.iter().map(|&idx| at[idx]).collect();
            let Some(bc) = single_bolt_circle(&pts, dia, centres) else { continue };
            let better = match &best {
                None => true,
                Some((b_round, b_cnt, b_r, _, _)) => {
                    if has_round != *b_round {
                        has_round
                    } else if members.len() != *b_cnt {
                        members.len() > *b_cnt
                    } else {
                        r < *b_r
                    }
                }
            };
            if better {
                best = Some((has_round, members.len(), r, members, bc));
            }
        }
        let Some((_, _, _, members, bc)) = best else { break };
        for &idx in &members {
            used[idx] = true;
        }
        circles.push((members, bc));
    }
    circles.sort_by(|a, b| a.1.centre[0].total_cmp(&b.1.centre[0]).then(a.1.centre[1].total_cmp(&b.1.centre[1])).then(a.1.pcd.total_cmp(&b.1.pcd)));
    let leftover: Vec<usize> = (0..at.len()).filter(|&i| !used[i]).collect();
    (circles, leftover)
}

#[cfg(test)]
mod tests {
    use super::super::*;

    #[test]
    fn bolt_circles_are_holes_equally_spaced_round_a_centre_and_never_a_rectangle_s_corners() {
        let thru = |c: P| Round { c, r: 2.75, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 6.0, near: true, far: true } };
        let bore = Round { c: [0.0, 0.0], r: 10.0, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 6.0, near: true, far: true } };
        let ring = |n: usize, r: f64, phase: f64| -> Vec<Round> { (0..n).map(|i| thru(polar([0.0, 0.0], r, (phase + 360.0 * i as f64 / n as f64).to_radians()))).collect() };
        let with_bore = |mut rounds: Vec<Round>| {
            rounds.push(bore);
            rounds
        };
        let bc = |rounds: &[Round]| holes(rounds, 80.0, &[], &[]).into_iter().find(|h| h.dia < 6.0).unwrap().bolt_circle;
        // Six on a 60 circle about a bore: a bolt circle, called out on it.
        let found = holes(&with_bore(ring(6, 30.0, 0.0)), 80.0, &[], &[]);
        let six = found.iter().find(|h| h.at.len() == 6).unwrap();
        let circle = six.bolt_circle.unwrap();
        assert!(dist(circle.centre, [0.0, 0.0]) < 1e-12 && (circle.pcd - 60.0).abs() < 1e-12, "{circle:?}");
        assert_eq!(six.callout(), ["6\u{d7} \u{d8}5.5 THRU", "EQ SP ON \u{d8}60 BC"]);
        assert!(found.iter().find(|h| h.at.len() == 1).unwrap().bolt_circle.is_none(), "the bore is no pattern");
        // Three, five and eight, with or without anything at their centre, at either clocking
        // square to the view.
        for (n, phase) in [(3, 90.0), (3, 30.0), (5, 90.0), (8, 0.0), (8, 22.5), (6, 30.0)] {
            assert!(bc(&ring(n, 25.0, phase)).is_some(), "{n} at {phase}");
        }
        // Four: on the centre lines (a diamond) always; at a square's corners about a bore only.
        assert!(bc(&ring(4, 25.0, 0.0)).is_some());
        // An ISO 9409-1 wrist flange's four straddle the centre lines: `4x EQ SP` alone reads as
        // well for holes on them, so the 45 degrees from +x to the first hole is stated. So is
        // eight's 22.5; a hole on a centre line needs none.
        let straddling = bc(&with_bore(ring(4, 15.75, 45.0))).unwrap();
        assert_eq!((straddling.clock_deg, straddling.ref_axis_angle), (Some(45.0), 0.0), "{straddling:?}");
        assert!((straddling.ref_hole_angle - std::f64::consts::FRAC_PI_4).abs() < 1e-12, "{straddling:?}");
        assert_eq!(bc(&ring(8, 25.0, 22.5)).unwrap().clock_deg, Some(22.5));
        for (n, phase) in [(4, 0.0), (4, 90.0), (8, 0.0), (6, 30.0), (6, 0.0), (3, 30.0), (3, 90.0), (5, 90.0), (5, 54.0)] {
            assert_eq!(bc(&with_bore(ring(n, 25.0, phase))).unwrap().clock_deg, None, "{n} at {phase}");
        }
        assert!(bc(&ring(4, 25.0, 45.0)).is_none(), "a square's four corners");
        // The bracket's four, at (+-35, +-20) about its bore: on one circle but not equally spaced.
        let corners: Vec<Round> = [[35.0, 20.0], [-35.0, 20.0], [35.0, -20.0], [-35.0, -20.0]].into_iter().map(thru).collect();
        assert!(bc(&with_bore(corners)).is_none());
        // Clocked 10 degrees: recognized as a clocked bolt circle with a 10° angle from +x.
        let clocked = bc(&with_bore(ring(6, 30.0, 10.0))).unwrap();
        assert!((clocked.clock_deg.unwrap() - 10.0).abs() < 1e-6 && clocked.ref_axis_angle.abs() < 1e-6, "{clocked:?}");
        // Clocked 4-bolt circle at 22.5°: recognized even without a central bore.
        let clocked4 = bc(&ring(4, 25.0, 22.5)).unwrap();
        assert!((clocked4.clock_deg.unwrap() - 22.5).abs() < 1e-6, "{clocked4:?}");
        // Concentric bolt circles (inner 4-bolt Ø30 BC + outer 6-bolt Ø60 BC) separate cleanly.
        let mut concentric = with_bore(ring(4, 15.0, 0.0));
        concentric.extend(ring(6, 30.0, 15.0));
        let found_c = holes(&concentric, 80.0, &[], &[]);
        let bcs: Vec<(usize, f64, Option<f64>)> =
            found_c.iter().filter_map(|h| h.bolt_circle.map(|b| (h.at.len(), b.pcd.round(), b.clock_deg.map(|d| (d * 10.0).round() / 10.0)))).collect();
        assert_eq!(bcs, [(4, 30.0, None), (6, 60.0, Some(15.0))]);
        // Two spatially separate 4-bolt circles on one plate separate cleanly.
        let ring_at = |ctr: P, n: usize, r: f64, phase: f64| -> Vec<Round> { (0..n).map(|i| thru(polar(ctr, r, (phase + 360.0 * i as f64 / n as f64).to_radians()))).collect() };
        let mut dual = ring_at([-35.0, 0.0], 4, 15.0, 45.0);
        dual.push(Round { c: [-35.0, 0.0], r: 6.0, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 6.0, near: true, far: true } });
        dual.extend(ring_at([35.0, 0.0], 4, 15.0, 22.5));
        dual.push(Round { c: [35.0, 0.0], r: 6.0, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 6.0, near: true, far: true } });
        let found_d = holes(&dual, 100.0, &[], &[]);
        let dual_bcs: Vec<(i32, usize, Option<f64>)> =
            found_d.iter().filter_map(|h| h.bolt_circle.map(|b| (b.centre[0].round() as i32, h.at.len(), b.clock_deg.map(|d| (d * 10.0).round() / 10.0)))).collect();
        assert_eq!(dual_bcs, [(-35, 4, Some(45.0)), (35, 4, Some(22.5))]);
        // Unequally spaced, off their circle, or too few: none.
        let mut uneven = ring(6, 30.0, 0.0);
        uneven[1] = thru(polar([0.0, 0.0], 30.0, 63f64.to_radians()));
        assert!(bc(&uneven).is_none());
        let mut off = ring(6, 30.0, 0.0);
        off[2].c = polar([0.0, 0.0], 30.5, 120f64.to_radians());
        assert!(bc(&off).is_none());
        assert!(bc(&ring(2, 30.0, 0.0)).is_none());
        let row: Vec<Round> = (0..5).map(|i| thru([10.0 * i as f64, 0.0])).collect();
        assert!(bc(&row).is_none(), "a row of holes");
    }

    /// Where an `EQ SP` callout puts each hole, given the holes it was made of: hole `k` (counting
    /// round from the reference hole) at the reference angle plus `k` equal steps.
    fn claimed(bc: &BoltCircle, n: usize) -> Vec<P> {
        (0..n).map(|k| polar(bc.centre, 0.5 * bc.pcd, bc.ref_hole_angle + k as f64 * std::f64::consts::TAU / n as f64)).collect()
    }

    #[test]
    fn an_eq_sp_callout_puts_every_hole_within_eq_sp_pos_of_where_it_is() {
        let thru = |c: P| Round { c, r: 1.7, visible: true, part: 0, kind: RoundKind::Hole { from: 0.0, to: 3.0, near: true, far: true } };
        let bc = |at: &[P]| holes(&at.iter().map(|c| thru(*c)).collect::<Vec<_>>(), 160.0, &[], &[]).into_iter().find_map(|h| h.bolt_circle);
        // The R5C FPV bottom plate: two flight-controller stack bores and an arm lock bore, 0.18
        // mm apart in radius and 0.47 degrees off 120 apart about their mean. They lie on a
        // circle, as any three do, but are no bolt circle: once called `EQ SP ON Ø49.57 BC`.
        assert_eq!(bc(&[[-26.1629509, 26.1629509], [-15.25, -15.25], [15.25, 15.25]]), None);
        // Three truly 120 apart, about nothing: a bolt circle, square or clocked.
        for phase in [90.0, 17.0, 0.3] {
            let at: Vec<P> = (0..3).map(|k| polar([4.0, -3.0], 24.785, (phase + 120.0 * k as f64).to_radians())).collect();
            assert!(bc(&at).is_some(), "three at {phase}");
        }
        // Moved further than the bound, a hole breaks the pattern; within it, tracing's jitter
        // and a designer's rounding to a thousandth, it does not.
        for (n, phase) in [(3, 90.0), (4, 22.5), (6, 0.0), (6, 10.0), (8, 22.5)] {
            let ring: Vec<P> = (0..n).map(|k| polar([0.0, 0.0], 30.0, (phase + 360.0 * k as f64 / n as f64).to_radians())).collect();
            for (dir, step) in [([1.0, 0.0], 0.0), ([0.6, 0.8], 0.002), ([0.0, 1.0], 0.0035), ([1.0, 0.0], 0.012), ([-0.8, 0.6], 0.03), ([0.0, -1.0], 0.2)] {
                let mut at = ring.clone();
                at[1] = [at[1][0] + step * dir[0], at[1][1] + step * dir[1]];
                // Three, fitted with a centre, a radius and a clocking, take up some of a move;
                // whatever is found must still put every hole within the bound.
                let found = bc(&at);
                if step <= 0.004 || step >= 0.03 {
                    assert_eq!(found.is_some(), step <= 0.004, "{n} at {phase}, one moved {step}: {found:?}");
                }
                if let Some(found) = found {
                    let mut want = claimed(&found, n);
                    for p in &at {
                        let (i, d) = want.iter().enumerate().map(|(i, q)| (i, dist(*p, *q))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                        assert!(d <= EQ_SP_POS, "{n} at {phase}: a hole {d} from where {found:?} puts it");
                        want.remove(i);
                    }
                }
            }
        }
        // Clocked a third of a degree, 0.17 mm round a 30 circle: clocked, not square to the
        // view, and the angle printed fine enough to place the holes.
        let ring: Vec<P> = (0..6).map(|k| polar([0.0, 0.0], 30.0, (0.33 + 60.0 * k as f64).to_radians())).collect();
        let found = bc(&ring).unwrap();
        assert_eq!(found.clock_deg, Some(0.33), "{found:?}");
        assert_eq!(found.clock_text().as_deref(), Some("0.33\u{b0}"));
        let at15: Vec<P> = (0..3).map(|k| polar([0.0, 0.0], 24.785, (15.236 + 120.0 * k as f64).to_radians())).collect();
        // 14.764 degrees off -y (its nearest axis): a tenth, 14.8, would put a hole 0.016 off.
        assert_eq!(bc(&at15).unwrap().clock_text().as_deref(), Some("14.76\u{b0}"));
        let at10: Vec<P> = (0..6).map(|k| polar([0.0, 0.0], 30.0, (10.0 + 60.0 * k as f64).to_radians())).collect();
        assert_eq!(bc(&at10).unwrap().clock_text().as_deref(), Some("10\u{b0}"));
    }
}
