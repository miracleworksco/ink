//! Linearised modes as Adams/Linear: K phi = omega^2 M phi, massless DOFs condensed out (Guyan), Jacobi shapes.

mod solve;
#[cfg(test)]
mod tests;

use super::*;
use ink_lang::Reload;

pub(super) type Partial = (usize, M3, V3);
pub(super) type Velocity = (usize, V3, V3);

pub struct Spring {
    pub what: String,
    pub stiffness: f64,
    pub turn: bool,
    pub site: String,
}

pub struct Moves {
    pub joint: String,
    pub turn: bool,
    pub motion: Option<f64>,
    pub energy: f64,
}

pub struct Mode {
    pub frequency: f64,
    pub moves: Vec<Moves>,
}

pub struct Modes {
    pub t: f64,
    pub pose: Vec<(String, f64)>,
    pub modes: Vec<Mode>,
    pub springs: Vec<Spring>,
    pub released: Vec<String>,
    pub rigid: Vec<String>,
    pub model: Model,
}

pub(super) struct Joint {
    pub path: String,
    pub turn: bool,
    pub axis: V3,
    pub origin: V3,
    pub along: Vec<f64>,
    pub stiffness: Option<(f64, String)>,
}

struct ModalLine {
    name: String,
    /// The line as a moment's forces read it (`Coupled::line_at`): a link's as the line alone.
    at: crate::model::Line,
    p: V3,
    u: V3,
    h: f64,
    k: Option<f64>,
    tension: f64,
    site: String,
    /// 1 for a line of force, 0 for a torque-only line (its moment H U alone).
    pull: f64,
}

pub fn modes(reload: &Reload, target: &str, t: f64) -> Result<Modes, InkError> {
    let doc = reload.with_coordinates(target)?;
    if doc.assembly(target).is_none() {
        return Err(InkError::msg(format!("'{target}' is not a top-level assembly of the file: modes are of the mechanism an assembly's instances pass arguments to")));
    }
    let (ctx, unsolved) = doc.ctx_at(&reload.overrides, t).map_err(InkError::msg)?;
    let mut v = ModelView::new(doc, ctx);
    v.overrides = reload.overrides.clone();
    v.unsolved = unsolved;
    let items = v.doc.items(target).map_err(InkError::msg)?;
    let relations: Vec<crate::coupling::Related> = crate::coupling::related(&mut v.doc, target).into_iter().filter(|r| r.couple.is_some()).collect();
    let stiff = |r: &crate::coupling::Related, k: bool| r.couple.as_ref().unwrap().lines.iter().any(|l| l.stiffness.is_some() == k);
    if !relations.iter().any(|r| stiff(r, true)) && !items.iter().flat_map(|it| &it.links).any(|l| l.joint.as_ref().is_some_and(|j| crate::joint::stiffness(j).is_some())) {
        return Err(InkError {
            hint: Some(
                "a belt's spans are springs given its tensile stiffness, (belt-span SPAN T0 E (tensile-stiffness EA)); a joint is held by (stiffness K) \
                 (a catalog stepper's drive states its holding stiffness; a geared stepper's or a servo's states none)"
                    .into(),
            ),
            ..InkError::msg(format!("nothing under {target} states a stiffness (no coupling line, no joint), so it has no natural frequency"))
        });
    }
    let jointed: HashSet<&str> = items.iter().flat_map(|it| &it.links).filter(|l| l.joint.is_some()).map(|l| l.path.as_str()).collect();
    let resting = |path: &str| springs::resting(&items, &jointed, path, target);
    let close = |seed: Vec<String>| -> Vec<String> {
        let mut released = seed;
        let release = |released: &mut Vec<String>, r: &crate::coupling::Related| {
            for e in resting(&r.a).into_iter().chain(resting(&r.b)) {
                if !released.contains(&e) {
                    released.push(e);
                }
            }
        };
        loop {
            let (sets, _) = carried(&items, &released);
            let before = released.len();
            for r in relations.iter().filter(|r| stiff(r, false) && sets.iter().any(|s| s.contains(&r.a) || s.contains(&r.b))) {
                release(&mut released, r);
            }
            if released.len() == before {
                return released;
            }
        }
    };
    let mut ends: Vec<String> = Vec::new();
    for r in relations.iter().filter(|r| stiff(r, true)) {
        for e in resting(&r.a).into_iter().chain(resting(&r.b)) {
            if !ends.contains(&e) {
                ends.push(e);
            }
        }
    }
    let held: Vec<String> =
        items.iter().flat_map(|it| &it.links).filter(|l| l.joint.as_ref().is_some_and(|j| crate::joint::stiffness(j).is_some())).map(|l| l.path.clone()).collect();
    let mut seed = ends.clone();
    for h in &held {
        if !seed.contains(h) {
            seed.push(h.clone());
        }
    }
    let measured = close(seed);
    let (model, drives) = Model::compile_in(&mut v, target, [0.0; 3], &measured, false, super::build::Purpose::Full, |v, eps, joints| {
        joints
            .into_iter()
            .map(|(path, j)| {
                let along: Vec<_> = eps.iter().map(|&k| v.doc.derivative(j.drive, Var::Param(k))).collect();
                (path, j, along)
            })
            .collect::<Vec<_>>()
    })?;
    let ctx = model.ctx(t).map_err(InkError::msg)?;
    let nq = model.coords.len();
    let at = |d: &Doc, n: NodeId| Num::of(&d.g, n).at(&ctx);
    let mut joints: Vec<Joint> = Vec::new();
    for (path, j, along) in drives {
        let frame = path_frame(&mut v, &items, target, &path).expect("a joint placed under the target");
        let f: Vec<f64> = frame.iter().map(|&n| at(&v.doc, n)).collect();
        let unit = if j.turn { std::f64::consts::PI / 180.0 } else { 1.0 };
        let along = along.into_iter().map(|n| unit * at(&v.doc, n)).collect();
        joints.push(Joint {
            path,
            turn: j.turn,
            axis: [f[j.axis], f[3 + j.axis], f[6 + j.axis]],
            origin: [f[9], f[10], f[11]],
            along,
            stiffness: crate::joint::stiffness(&j).map(|s| (at(&v.doc, s.k), s.site.clone())),
        });
    }
    let mut lines: Vec<ModalLine> = Vec::new();
    for (c, r) in relations.iter().enumerate() {
        let name = &model.couplings[c].name;
        let couple = r.couple.as_ref().unwrap();
        for (i, l) in couple.lines.iter().enumerate() {
            // The line as a moment's forces read it (`Coupled::line_at`), which says whether it is one: a direction of no
            // length divides to no number, which no comparison below would refuse, and one of 1e-200 is a direction
            // (its length taken here by squaring it was none, and refused a link a moment reads).
            let placed = model.couplings[c].line_at(i, &ctx);
            if !placed.read() {
                return Err(InkError::msg(format!(
                    "line {} of {name} has a zero or non-finite direction U, or a point P that is not finite, at t = {t}, so it stretches along nothing",
                    i + 1
                )));
            }
            lines.push(ModalLine {
                name: format!("line {} of {name}", i + 1),
                p: placed.p,
                u: placed.u,
                at: placed,
                h: at(&v.doc, l.pitch),
                k: l.stiffness.map(|n| at(&v.doc, n)),
                tension: at(&v.doc, couple.pretension.ok_or_else(|| InkError::msg(format!("{name} has unknown installed pretension, so its modes are not found")))?),
                site: couple.site.clone(),
                pull: if l.torque { 0.0 } else { 1.0 },
            });
        }
    }
    if let Some(l) = lines.iter().find(|l| l.k.is_some_and(|k| !(k >= 0.0 && k.is_finite()))) {
        return Err(InkError::msg(format!("the stiffness of {} is {}: a stiffness is at least 0 and finite", l.name, l.k.unwrap())));
    }
    if let Some(j) = joints.iter().find(|j| j.stiffness.as_ref().is_some_and(|k| !(k.0 >= 0.0 && k.0.is_finite()))) {
        return Err(InkError::msg(format!("the stiffness of {} is {}: a stiffness is at least 0 and finite", j.path, j.stiffness.as_ref().unwrap().0)));
    }
    let sprung: Vec<&Joint> = joints.iter().filter(|j| j.stiffness.is_some()).collect();
    let shares = |j: &Joint| sprung.iter().any(|o| o.path != j.path && (0..nq).any(|k| j.along[k] != 0.0 && o.along[k] != 0.0));
    let free: Vec<String> = sprung.iter().filter(|j| (j.along.iter().all(|x| *x == 0.0) || shares(j)) && !ends.contains(&j.path)).map(|j| j.path.clone()).collect();
    let mut seed = ends.clone();
    seed.extend(free);
    let released = close(seed);
    let (sets, _) = carried(&items, &released);
    let nr = released.len();
    let n = nq + nr;
    let rj: Vec<&Joint> = released.iter().map(|p| joints.iter().find(|j| j.path == *p).expect("a released joint")).collect();
    let (m, partials) = assemble_inertia(&model, &ctx, nq, n, &rj, &sets, &released)?;
    let (stretch, closing) = assemble_couplings(&model, &ctx, &lines, nq, nr, n, &rj, &sets)?;
    check_dead_points(&model, t, nr, &closing)?;
    let mut terms: Vec<(Vec<f64>, f64)> = Vec::new();
    let mut springs = Vec::new();
    let mut constraints: Vec<Vec<f64>> = Vec::new();
    let mut rigid = Vec::new();
    let (tangent, unpaired) = springs::line_tangents(&stretch, lines.iter().map(|l| (l.k.unwrap_or(0.0), l.tension)));
    for (i, (l, g)) in lines.iter().zip(&stretch).enumerate() {
        match l.k {
            Some(s) => {
                terms.push((g.clone(), tangent[i]));
                springs.push(Spring { what: l.name.clone(), stiffness: s, turn: false, site: l.site.clone() });
            }
            None if g[nq..].iter().any(|x| *x != 0.0) => {
                constraints.push(g.clone());
                rigid.push(l.name.clone());
            }
            None => {}
        }
    }
    if let Some(j) = unpaired {
        return Err(InkError::msg(format!(
            "{} has zero pretension and no matching opposed spring: a common stiffness for both directions of displacement could not be established",
            lines[j].name
        )));
    }
    for j in &joints {
        if let Some((s, site)) = &j.stiffness {
            terms.push((solve::joint_value(j, nq, n, &released), *s));
            springs.push(Spring { what: format!("joint {}", j.path), stiffness: *s, turn: j.turn, site: site.clone() });
        }
    }
    let group: Vec<String> = model.bodies.iter().map(|b| rides(&items, &b.label, target).0.map_or_else(|| b.label.clone(), |(p, _)| p)).collect();
    let out = solve::solve_modes(&m, terms, &constraints, &partials, &group, &joints, &released, nq, n);
    let pose = model.coords.iter().map(|c| (c.name.clone(), c.q.at(&ctx))).collect();
    Ok(Modes { t, pose, modes: out, springs, released, rigid, model })
}

fn assemble_inertia(
    model: &Model,
    ctx: &Ctx,
    nq: usize,
    n: usize,
    rj: &[&Joint],
    sets: &[HashSet<String>],
    released: &[String],
) -> Result<(Vec<Vec<f64>>, Vec<(f64, M3, Vec<Velocity>)>), InkError> {
    let mut m = vec![vec![0.0; n]; n];
    let mut heft = vec![0.0; n];
    let mut partials: Vec<(f64, M3, Vec<Velocity>)> = Vec::new();
    let mut cut: Vec<(String, String)> = Vec::new();
    for b in &model.bodies {
        let (r, t) = (rot(&b.at.r.iter().map(|e| e.at(ctx)).collect::<Vec<_>>()), b.at.p.each_ref().map(|e| e.at(ctx)));
        let mut dq: Vec<Partial> = b.at.dq.iter().map(|(k, d)| (*k, split(&d.iter().map(|e| e.at(ctx)).collect::<Vec<_>>()))).map(|(k, (dr, dp))| (k, dr, dp)).collect();
        for (i, j) in rj.iter().enumerate() {
            if sets[i].contains(&b.label) {
                let (dr, dp) = joint_partial(&r, &t, j.axis, j.origin, j.turn);
                dq.push((nq + i, dr, dp));
            }
        }
        for &(k, dr, dp) in dq.iter().filter(|x| x.0 < nq) {
            let (mut er, mut ep, mut size) = (dr, dp, norm(dp) + dr.iter().flatten().map(|x| x.abs()).sum::<f64>());
            for &(i, ur, up) in dq.iter().filter(|x| x.0 >= nq) {
                let a = rj[i - nq].along[k];
                (0..3).for_each(|x| (0..3).for_each(|y| er[x][y] -= a * ur[x][y]));
                (0..3).for_each(|x| ep[x] -= a * up[x]);
                size += a.abs() * (norm(up) + ur.iter().flatten().map(|x| x.abs()).sum::<f64>());
            }
            let off = norm(ep) + er.iter().flatten().map(|x| x.abs()).sum::<f64>();
            if off > 1e-9 * size && rj.iter().any(|j| j.along[k] != 0.0) {
                cut.push((b.label.clone(), model.coords[k].name.clone()));
            }
        }
        let rt = tr(&r);
        let iw = mul(&mul(&r, &b.inertia), &rt);
        let vel: Vec<Velocity> = dq.iter().map(|(k, dr, dp)| (*k, std::array::from_fn(|i| mv(dr, &b.center)[i] + dp[i]), vee(&mul(dr, &rt)))).collect();
        let diagonal = (0..3).map(|i| iw[i][i].abs()).sum::<f64>();
        for (k, jv, jw) in &vel {
            heft[*k] += b.mass * dot(*jv, *jv) + dot(*jw, *jw) * diagonal;
            for (l, kv, kw) in &vel {
                m[*k][*l] += b.mass * dot(*jv, *kv) + dot(*jw, mv(&iw, kw));
            }
        }
        partials.push((b.mass, iw, vel));
    }
    // Inertia within rounding of heft is none: a positive crumb scaled to unit inertia rang at 4e27 Hz.
    let none: Vec<usize> = (0..n).filter(|&i| m[i][i] <= ROUNDING * heft[i]).collect();
    for i in none {
        (0..n).for_each(|j| (m[i][j], m[j][i]) = (0.0, 0.0));
    }
    if !cut.is_empty() {
        let names: Vec<String> = cut.iter().take(3).map(|(b, q)| format!("{b} (with {q})")).collect();
        let more = if cut.len() > 3 { format!(" and {} more", cut.len() - 3) } else { String::new() };
        return Err(InkError {
            hint: Some("relate it to what drives it (gear-mesh, belt-drive, lead-screw: its line then ties it, rigid or a spring), or place it on its driver's frame".into()),
            ..InkError::msg(format!(
                "{}{more} move with a coordinate that also drives joints released for the springs, but not through them: tied to them only by the drives' \
                 expressions, which a mode cannot follow (released: {})",
                names.join(", "),
                released.join(", ")
            ))
        });
    }
    Ok((m, partials))
}

type ClosingLines = Vec<(String, Vec<(f64, f64)>)>;

#[allow(clippy::too_many_arguments)]
fn assemble_couplings(
    model: &Model,
    ctx: &Ctx,
    lines: &[ModalLine],
    nq: usize,
    nr: usize,
    n: usize,
    rj: &[&Joint],
    sets: &[HashSet<String>],
) -> Result<(Vec<Vec<f64>>, ClosingLines), InkError> {
    if let Some((c, why)) = model.couplings.iter().find_map(|c| Some((c, c.unsound(ctx)?))) {
        let (forward, back) = c.efficiency.as_ref().map_or((0.0, 0.0), |(e, b)| (e.at(ctx), b.at(ctx)));
        let hint = (back > 1.0 && back != forward)
            .then(|| "if a tensile stiffness was meant, it is (tensile-stiffness EA) among the optional arguments, not a number after the efficiency".to_string());
        return Err(InkError { hint, ..InkError::msg(why) });
    }
    let vals = |ns: &[Num]| -> Vec<f64> { ns.iter().map(|e| e.at(ctx)).collect() };
    let mut stretch: Vec<Vec<f64>> = Vec::new();
    let mut closing: ClosingLines = Vec::new();
    let mut li = 0;
    for c in &model.couplings {
        let ends: Vec<(M3, V3, Vec<Partial>)> = c
            .ends
            .iter()
            .map(|e| {
                let (r, o) = split(&vals(&e.on));
                (r, o, e.dq.iter().map(|(k, d)| (*k, split(&vals(d)))).map(|(k, (dr, dp))| (k, dr, dp)).collect())
            })
            .collect();
        let tol = if c.torque || c.link { crate::model::CLOSES } else { 1e-3 };
        for (i, _) in c.lines.iter().enumerate() {
            let l = &lines[li];
            li += 1;
            if c.torque {
                if let Some(why) = c.off_axis(l.p, l.u, ctx) {
                    return Err(InkError::msg(why));
                }
                if let Some(why) = c.torque_dt_error(i, l.u, l.h, ctx) {
                    return Err(InkError::msg(why));
                }
            }
            // A link's line is held as a moment's forces hold it: over t as along each coordinate, and where it passes nearest
            // each part's frame, so its own point, which may be any on it, sets nothing.
            if c.link
                && let Some(why) = c.link_dt_error(i, ctx)
            {
                return Err(InkError::msg(why.to_string()));
            }
            let mut g = vec![0.0; n];
            let mut size = vec![0.0; n];
            let moved = |r: &M3, o: &V3, dr: &M3, dp: &V3| -> (V3, V3, f64) {
                let w = mul(dr, &tr(r));
                let arm: V3 = l.at.arm(*o);
                let turn = mv(&w, &arm);
                (std::array::from_fn(|j| l.pull * (turn[j] + dp[j])), vee(&w), l.pull * (norm(turn) + norm(*dp)))
            };
            for (e, sign) in [(0, 1.0), (1, -1.0)] {
                let (r, o, dq) = &ends[e];
                let mut each: Vec<Partial> = dq.clone();
                for (i, j) in rj.iter().enumerate() {
                    if sets[i].contains(&c.ends[e].path) {
                        let (dr, dp) = joint_partial(r, o, j.axis, j.origin, j.turn);
                        each.push((nq + i, dr, dp));
                    }
                }
                for (k, dr, dp) in &each {
                    let (vel, w, s) = moved(r, o, dr, dp);
                    g[*k] += sign * (dot(l.u, vel) + l.h * dot(l.u, w));
                    size[*k] += s + l.h.abs() * norm(w);
                }
            }
            if let Some(k) = (0..nq).find(|&k| l.k.is_none() && !(g[k].abs() <= tol * size[k])) {
                return Err(InkError::msg(format!(
                    "{} separates its parts at {:.6} mm per unit of {}: the coupling does not match the joints' motion, so its stretch is not the \
                     joints' (ink effort names the same)",
                    l.name, g[k], model.coords[k].name
                )));
            }
            // A link's line is rigid: what the released joints move of it is the loop's hold on them, kept with the
            // motion each joint gives the line's part where the line meets it.
            let reads = |i: usize| sets[i].contains(&c.ends[0].path) != sets[i].contains(&c.ends[1].path);
            if c.link && (0..nr).any(reads) {
                closing.push((l.name.clone(), (0..nr).map(|i| if reads(i) { (g[nq + i], size[nq + i]) } else { (0.0, 0.0) }).collect()));
            }
            stretch.push(g);
        }
    }
    Ok((stretch, closing))
}

fn check_dead_points(model: &Model, t: f64, nr: usize, closing: &ClosingLines) -> Result<(), InkError> {
    // The solver preserves this reason even when rolling back all joint errors.
    if model.couplings.iter().any(|c| c.link)
        && let Some(why) = &model.at(t).dead_point
    {
        return Err(InkError::msg(format!(
            "{why}. The pose does not say which way the loop moves on from it, and each way has an inertia of its own, so no frequency is the mechanism's"
        )));
    }
    // Check the links' holds on the joints released for the springs: where they lose their rank (one holds nothing to
    // first order, or two hold alike), the line left out held nothing and one way's frequency was given as the mechanism's.
    //
    // The holds are read without their units, and so that no scaling changes which of them hold alike: a joint's whole
    // column is over the most that joint moves any link's part (its own unit of motion), then a line's whole row over the
    // most of its joints' motions left (its own unit of hold). One factor a joint and one a line leave the holds' rank as
    // it is. Each hold over its own part's motion did not: a pin at (1, -1) between pivots at (0, 0) and (-1, 0) holds
    // them through [1, -1] along x and [1, -2] along y, which read [1, -1] twice, a dead point of a rigid triangle.
    let moved: Vec<f64> = (0..nr).map(|i| closing.iter().map(|c| c.1[i].1).fold(0.0f64, f64::max)).collect();
    let over = |i: usize, x: f64| if moved[i] > 0.0 { x / moved[i] } else { 0.0 };
    let rows: Vec<Vec<f64>> = closing
        .iter()
        .map(|(_, line)| {
            let most = (0..nr).map(|i| over(i, line[i].1)).fold(0.0f64, f64::max);
            (0..nr).map(|i| if most > 0.0 { over(i, line[i].0) / most } else { 0.0 }).collect()
        })
        .collect();
    let held = crate::couple::svd(&rows, nr).0;
    if held.iter().filter(|s| **s > crate::couple::DEAD).count() < rows.len() {
        let least = held.iter().fold(f64::INFINITY, |m, s| m.min(*s));
        let names: Vec<&str> = closing.iter().map(|c| c.0.as_str()).collect();
        return Err(InkError::msg(format!(
            "{} is at a dead point at this pose: its links hold the joints released for the springs through {least:.3e} of their motion along \
             them (a link in line with what it joins, or square to its slide, holds nothing there; so do two that hold alike). The pose does \
             not say which way the loop moves on from it, and each way has an inertia of its own, so no frequency is the mechanism's (ink \
             effort refuses its forces there too)",
            names.join(", ")
        )));
    }
    Ok(())
}

#[test]
fn incompatible_slide_speeds_are_not_a_singular_pose() {
    static REG: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Dynamics]);
    let source = r#"(import "std") (t-span 0 1s)
(fn pin-link (p q) (lambda (fa fb sa sb) (relation pin-link (couple (vec (vec "link" q (unit (- p q)))) 0))))
(body block (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (pair (q 0))
  (instance a block (at) (slide x q) (effort-limits -1e6N 1e6N))
  (instance b block (at) (slide x (+ q 100 (* 5 (/ t 1s)))))
  (relate a b (pin-link (get (frame-of a) "origin") (get (frame-of b) "origin"))))
(assembly root (instance p (pair 0)))"#;
    let doc = ink_lang::Doc::load_str_in(&REG, source, "slides.ink", std::path::Path::new("."), &[]).unwrap();
    let model = crate::build(&doc.reloader().unwrap(), "root", [0., -9.81, 0.], 0., &[], false).unwrap();
    let moment = model.at(0.);
    let explanation = moment.coupling.as_deref().unwrap();
    assert!(explanation.contains("-5.000000 mm/s") && explanation.contains("dead point"), "{explanation}");
    assert!(moment.dead_point.is_none());
    check_dead_points(&model, 0., 0, &vec![]).unwrap();
}
