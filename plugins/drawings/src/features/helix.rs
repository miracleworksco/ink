//! Threads modelled as helices, found where no frame marks them. A thread's void is no circle,
//! so no round finds it: seen down its axis it is arcs of its own crests and roots, which once
//! were lettered as radii (`R1.44`, `R1.45`, `2× R1.5` on two M3 taps) while the holes themselves
//! went unsaid. A helix is known by what no other feature does: a ray down its wall meets tooth
//! after tooth a pitch apart, and a quarter turn round its axis meets them a quarter pitch on.

use super::rounds::{lean, opening, quadrants};
use crate::geom::*;
use crate::model::Model;
use crate::trace::Tracer;
use crate::view::View;
use ink_core::V3;

/// A thread's helix a view looks along, with a hole under it.
#[derive(Clone, Copy, Debug)]
pub struct Helix {
    /// Its axis in the view, and its mouth on that axis in the model, its z out of it.
    pub c: P,
    pub at: V3,
    pub out: V3,
    /// Its major radius.
    pub r: f64,
    /// The depths of the view it runs between.
    pub span: (f64, f64),
    /// How wide the hole is across (`Opening::width`) and whether it runs through.
    pub width: f64,
    pub through: bool,
}

/// Where a ray down a thread's wall enters each tooth: through a flank, which leans from the
/// ray as no flat face or bore's wall does.
fn teeth(tracer: &Tracer, p: P) -> Vec<f64> {
    const PART: u16 = 0;
    tracer.cast(p).of(PART).iter().filter(|h| h.enter && (10.0..80.0).contains(&lean(h.n, tracer.cam.d))).map(|h| h.t).collect()
}

/// The helices of a lone part that `view` looks along. Each is sought at a centre the view's
/// arcs and circles share (a thread's mouth and roots are arcs about its axis, more than half a
/// turn of them in all) and is one only where the field says so: at four places a quarter turn
/// apart, just inside its major radius, rays meet teeth one pitch apart, each place's a quarter
/// pitch on from the last (two turns of thread at least, so there is a pitch to measure); the
/// face round it is flat; and it is a hole there (`opening`).
pub fn helices(model: &Model, view: &View, ext: f64) -> Vec<Helix> {
    use std::f64::consts::TAU;
    const PART: u16 = 0;
    let (same, flat) = (1e-4 * ext, 1e-6 * ext);
    let cam = view.cam;
    // The circles about each centre: their radii, and how far round their strokes run in all.
    let mut centres: Vec<(P, Vec<f64>, f64)> = Vec::new();
    for curve in view.curves.iter().filter(|k| k.part == PART) {
        let (c, r, sweep) = match curve.prim {
            Prim::Arc { c, r, a0, a1 } => (c, r, a1 - a0),
            Prim::Circle { c, r } => (c, r, TAU),
            _ => continue,
        };
        match centres.iter_mut().find(|k| dist(k.0, c) <= same) {
            Some(k) => {
                k.2 += sweep;
                if !k.1.iter().any(|q| (q - r).abs() <= same) {
                    k.1.push(r);
                }
            }
            None => centres.push((c, vec![r], sweep)),
        }
    }
    centres.retain(|k| k.2 >= 200f64.to_radians());
    if centres.is_empty() {
        return Vec::new();
    }
    // The fullest first: a thread's flanks are fitted with short arcs about centres beside its
    // axis, which a helix already found there speaks for.
    centres.sort_by(|a, b| b.2.total_cmp(&a.2));
    let reach = 1.5 * centres.iter().flat_map(|k| &k.1).fold(0.0_f64, |a, r| a.max(*r)) + flat;
    let tracer = Tracer::of(model, cam, ([view.lo[0] - reach, view.lo[1] - reach], [view.hi[0] + reach, view.hi[1] + reach]), 8.0 * view.h, None, false, Some(&[PART]));
    let mut out: Vec<Helix> = Vec::new();
    for (c, mut radii, _) in centres {
        if out.iter().any(|h| dist(h.c, c) <= h.r) {
            continue;
        }
        radii.sort_by(|a, b| b.total_cmp(a));
        // Just inside each radius, and nearer it for a thread too fine for that.
        let found = radii.into_iter().flat_map(|r| [(r, 0.98 * r), (r, 0.995 * r)]).find_map(|(r, at)| {
            let mut rays: Vec<Vec<f64>> = Vec::new();
            for a in quadrants() {
                let ray = teeth(&tracer, polar(c, at, a));
                if ray.len() < 2 {
                    return None;
                }
                rays.push(ray);
            }
            let pitch = rays[0][1] - rays[0][0];
            let turn = |a: f64, b: f64| ((a - b) / pitch + 0.5).rem_euclid(1.0) - 0.5;
            let one_pitch = rays.iter().all(|t| (t[1] - t[0] - pitch).abs() <= 0.02 * pitch);
            // Either hand: the teeth come nearer or go deeper with the turn.
            let helical = [0.25, -0.25].into_iter().any(|quarter| (1..4).all(|k| turn(rays[k][0] - rays[0][0], k as f64 * quarter * pitch).abs() <= 0.02));
            if !(pitch > flat && one_pitch && helical) {
                return None;
            }
            // The wall it is cut in, beside it each way: one flat face at its mouth.
            let middle = 0.5 * (rays[0][0] + rays[0][1]);
            let wall = |a: f64, out: f64| tracer.cast(polar(c, out * r, a)).material(PART).into_iter().find(|w| w.0 < middle && middle < w.1);
            let helix = |mouth: f64, sign: f64, certify: bool| {
                let (at, z) = (cam.point(c, mouth), cam.d.map(|d| sign * d));
                let o = opening(model, &cam, ext, at, z, certify)?;
                Some(Helix { c, at, out: z, r, span: (o.mouth.min(o.end), o.mouth.max(o.end)), width: o.width, through: o.through })
            };
            let walls: Vec<(f64, f64)> = quadrants().filter_map(|a| wall(a, 1.5)).collect();
            let flat_mouth = (walls.len() == 4).then(|| {
                [(false, -1.0), (true, 1.0)].into_iter().find_map(|(far, sign)| {
                    let face = |w: &(f64, f64)| if far { w.1 } else { w.0 };
                    let mouth = face(&walls[0]);
                    if walls.iter().any(|w| (face(w) - mouth).abs() > flat) {
                        return None;
                    }
                    helix(mouth, sign, true)
                })
            });
            // Else its teeth still say it is a thread: tapped radially into a round hub (its
            // mouth on a cylinder), in a boss walled thinner than half its radius, or with its
            // axis nearer an edge than that. Where its axis is a hole (no screw's thread), it is
            // told at its mouth: on its axis, level with the wall round it where that is nearest
            // out of the open end of the axis's air (a hub's top beside it, a boss's face).
            flat_mouth.flatten().or_else(|| {
                let air = tracer.cast(c).material(PART);
                if air.iter().any(|w| w.0 <= middle && middle <= w.1) {
                    return None;
                }
                let (near, far) = (air.iter().all(|w| w.0 > middle), air.iter().all(|w| w.1 < middle));
                let walls: Vec<(f64, f64)> = quadrants().flat_map(|a| [1.5, 1.25, 1.1, 1.02].map(|out| (a, out))).filter_map(|(a, out)| wall(a, out)).collect();
                if walls.is_empty() {
                    return None;
                }
                if near {
                    helix(walls.iter().map(|w| w.0).fold(f64::INFINITY, f64::min), -1.0, false)
                } else if far {
                    helix(walls.iter().map(|w| w.1).fold(f64::NEG_INFINITY, f64::max), 1.0, false)
                } else {
                    None
                }
            })
        });
        out.extend(found);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace::Camera;

    fn found(shape: &str) -> Vec<Helix> {
        let model = Model::of(&format!("(import \"std\")\n(fn tap (d p depth) (max (thread-iso d p) (slab-z (neg depth) 0.2)))\n(body plate (shape {shape}))"));
        let view = View::new(&model, Camera::TOP, None, true, 0.2, None, true);
        helices(&model, &view, model.extent())
    }

    #[test]
    fn a_helix_is_found_by_its_teeth_and_nothing_else_is_one() {
        // Two M3 taps through a plate, an M4 blind from below over its drill, and a left-hand one.
        let taps = found(
            "(subtract (box-bounds -20 20 -15 15 0 6) (min
                (place (tap 3 0.5 7) (at (move -10 7 6))) (place (tap 3 0.5 7) (at (move 10 7 6)))
                (place (min (tap 4 0.7 4) (move (cylinder-z 1.65 5) 0 0 -2.5)) (at (rot-x 180) (move 0 -7 0)))
                (place (mirror-y (tap 5 0.8 7)) (at (move -10 -7 6)))))",
        );
        let mut seen: Vec<(i32, i32, i32, i32, bool)> =
            taps.iter().map(|h| (h.c[0].round() as i32, h.c[1].round() as i32, (2.0 * h.r).round() as i32, h.out[2] as i32, h.through)).collect();
        seen.sort();
        assert_eq!(seen, [(-10, -7, 5, 1, true), (-10, 7, 3, 1, true), (0, -7, 4, -1, false), (10, 7, 3, 1, true)], "{taps:?}");
        for h in &taps {
            let (want, mouth) = ([h.c[0].round(), h.c[1].round()], if h.out[2] > 0.0 { 6.0 } else { 0.0 });
            assert!(dist(h.c, want) < 1e-6 && (h.at[2] - mouth).abs() < 1e-6, "{h:?}");
        }
        // Plain and stepped bores, a countersink, a keyed bore, rings turned in a bore (teeth a
        // pitch apart that no turn moves), a round-ended pocket and a filleted one: none.
        let plain = found(
            "(subtract (box-bounds -30 30 -15 15 0 6) (min
                (move (cylinder-z 1.25 20) -24 7 0) (move (cylinder-z 2 4) -24 7 6)
                (move (cone-z 1.5 3 -1.5 0) -24 -7 6) (move (cylinder-z 1.5 20) -24 -7 0)
                (move (min (cylinder-z 3 20) (move (box 2 4 20) 0 3 0)) -12 0 0)
                (move (min (cylinder-z 2 20) (reduce min (map (lambda (k) (move (revolve-z (polygon (vec (vec 1.9 -0.25) (vec 2.4 0) (vec 1.9 0.25)))) 0 0 k)) (range 5)))) 0 0 1)
                (move (extrude-z (rounded-rect-2d 8 4 2) 3 7) 12 7 0)
                (move (extrude-z (rounded-rect-2d 8 6 1) 3 7) 12 -7 0)))",
        );
        assert!(plain.is_empty(), "{plain:?}");
    }

    #[test]
    fn a_helix_whose_wall_is_not_one_flat_face_round_it_is_found_too() {
        // An M3 tapped radially into a Ø20 hub, its mouth on the cylinder; one in a Ø4.4 boss,
        // walled 0.7; and one with its axis 2 from a plate's edge, square to where one of the
        // walls beside it was looked for (`quadrants`): each a blind hole, its mouth
        // on its axis level with the boss's face and the plate's, and with the hub's surface
        // beside it, within its own radius of the hub's top (10 - 9.887).
        let mut wrong = Vec::new();
        for (shape, (lo, hi)) in [
            ("(subtract (place (cylinder-z 10 30) (at (rot-y 90))) (place (tap 3 0.5 7) (at (move 0 0 10))))", (9.887, 10.0)),
            ("(subtract (min (box-bounds -10 10 -10 10 0 4) (move (cylinder-z 2.2 8) 0 0 4)) (place (tap 3 0.5 7) (at (move 0 0 8))))", (8.0, 8.0)),
            ("(subtract (rotate-z (box-bounds -10 2 -10 10 0 6) 52) (place (tap 3 0.5 4) (at (move 0 0 6))))", (6.0, 6.0)),
        ] {
            let taps = found(shape);
            let right =
                |h: &Helix| dist(h.c, [0.0, 0.0]) < 1e-6 && (2.0 * h.r - 3.0).abs() < 0.1 && h.out == [0.0, 0.0, 1.0] && !h.through && lo - 1e-6 <= h.at[2] && h.at[2] <= hi + 1e-6;
            if !(taps.len() == 1 && right(&taps[0])) {
                wrong.push(format!("{shape}: {taps:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        // A screw's thread standing on a plate is no hole: its teeth are round no void.
        let rod = found("(min (box-bounds -10 10 -10 10 0 2) (max (thread-iso 3 0.5) (slab-z 0 10)))");
        assert!(rod.is_empty(), "{rod:?}");
    }
}
