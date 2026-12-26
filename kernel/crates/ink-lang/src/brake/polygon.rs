//! Split a straight-edged polygon across the two tangencies of each
//! full-width bend. No field sampling: each cut must cross just two
//! squared edges and contain the complete rectangular bend zone.
use super::{
    Bend,
    solid::triangulate,
    tree::{self, Tree},
};
use crate::v2::{P, add, dot, mul, norm, sub};
use crate::{Ctx, Graph, Value};

const EPS: f64 = 1e-8;

fn clip(face: &[P], origin: P, n: P, half: f64) -> Vec<P> {
    let mut out = Vec::new();
    let mut a = *face.last().unwrap();
    for &b in face {
        let da = dot(sub(a, origin), n) - half;
        let db = dot(sub(b, origin), n) - half;
        if (da > EPS && db < -EPS) || (da < -EPS && db > EPS) {
            out.push(add(a, mul(sub(b, a), da / (da - db))));
        }
        if db >= -EPS {
            out.push(b);
        }
        a = b;
    }
    out
}

pub(super) fn split(g: &Graph, ctx: &Ctx, sheet: &[Value], points: &[P], marks: &mut [Bend]) -> Result<Tree, String> {
    if points.len() > 4096 || triangulate(points).is_none() {
        return Err("Unverified: need a simple straight-edged blank".into());
    }
    // A drafting vertex in the middle of a straight edge is not a corner.
    let mut ring = points.to_vec();
    if ring.first() == ring.last() {
        ring.pop();
    }
    ring.dedup();
    let mut outline = Vec::new();
    for (i, &b) in ring.iter().enumerate() {
        let a = ring[(i + ring.len() - 1) % ring.len()];
        let c = ring[(i + 1) % ring.len()];
        if crate::v2::cross(sub(b, a), sub(c, b)) != 0. {
            outline.push(b);
        }
    }
    let mut faces = vec![outline];
    let mut sides: Vec<[usize; 2]> = Vec::new();
    for k in 0..marks.len() {
        let m = &marks[k];
        let d = sub(m.to, m.from);
        let len = norm(d);
        let u = mul(d, 1. / len);
        let n = [-u[1], u[0]];
        let half = m.allowance_mm / 2.;
        let bad = || format!("Unverified: bend {} needs a continuous zone with square, relieved ends", m.bend);
        if !(len > EPS && half > EPS) {
            return Err(bad());
        }
        let across = |p| dot(sub(p, m.from), n);
        let mut cut = None;
        for (i, face) in faces.iter().enumerate() {
            if face.iter().all(|&p| across(p) <= -half + EPS) || face.iter().all(|&p| across(p) >= half - EPS) {
                continue;
            }
            if cut.is_some() {
                return Err(bad());
            }
            let mut ends = Vec::new();
            for (&a, &b) in face.iter().zip(face.iter().cycle().skip(1)) {
                let (x, y) = (across(a), across(b));
                if x.max(y) <= -half + EPS || x.min(y) >= half - EPS {
                    continue;
                }
                if x.min(y) > -half + EPS || x.max(y) < half - EPS || dot(sub(a, b), u).abs() > EPS {
                    return Err(bad());
                }
                ends.push(dot(sub(a, m.from), u));
            }
            ends.sort_by(f64::total_cmp);
            if ends.len() != 2 || ends[0] < -EPS || ends[1] > len + EPS || ends[1] - ends[0] <= EPS {
                return Err(bad());
            }
            cut = Some((i, ends[0], ends[1]));
        }
        let (right, start, end) = cut.ok_or_else(bad)?;
        let left = faces.len();
        let a = clip(&faces[right], m.from, mul(n, -1.), half);
        let b = clip(&faces[right], m.from, n, half);
        if triangulate(&a).is_none() || triangulate(&b).is_none() {
            return Err(bad());
        }
        faces[right] = a;
        faces.push(b);
        // Move every earlier adjoining bend with its half of the split.
        for (j, pair) in sides.iter_mut().enumerate() {
            let other = &marks[j];
            let v = sub(other.to, other.from);
            let span = other.allowance_mm / 2. * dot(u, v).abs() / norm(v);
            let (x, y) = (across(other.from), across(other.to));
            if x.min(y) - span >= half - EPS {
                for id in pair {
                    if *id == right {
                        *id = left;
                    }
                }
            } else if x.max(y) + span > -half + EPS {
                return Err(format!("Unverified: bends {} and {} lack a separating web", j + 1, k + 1));
            }
        }
        // Marks can extend into air. Limit both the forming zone and
        // segmented punch to the actual material, as on the drawing.
        let origin = m.from;
        marks[k].from = add(origin, mul(u, start));
        marks[k].to = add(origin, mul(u, end));
        sides.push([right, left]);
    }
    let Some(Value::Vec(chains)) = sheet.get(5) else { return Err("Unverified: missing sheet bend lineage".into()) };
    let (folds, _) = tree::lineage(g, ctx, chains, faces.len(), &sides)?;
    for (k, m) in marks.iter().enumerate() {
        let d = sub(m.to, m.from);
        let normal = mul([-d[1], d[0]], 1. / norm(d));
        for (face, &folded) in faces.iter().zip(&folds[k]) {
            let sign = if folded { 1. } else { -1. };
            if face.iter().any(|&p| sign * dot(sub(p, m.from), normal) < m.allowance_mm / 2. - EPS) {
                return Err(format!("Unverified: bend {} carries a different flange in the sheet model", m.bend));
            }
        }
    }
    // Filling a cutout only enlarges the swept solid. Prove that
    // none can sever a face or interrupt a tangent edge first.
    let Some(Value::Vec(holes)) = sheet.get(1) else { return Err("Unverified: missing sheet cutouts".into()) };
    let mut budget = 400_000usize;
    for (j, hole) in holes.iter().enumerate() {
        let Value::Field(id, _) = hole else { return Err("Unverified: cutout is not a field".into()) };
        let tape = crate::Tape::new(g, *id);
        for face in faces.iter().chain(std::iter::once(&ring)) {
            let mut edges: Vec<_> = face.iter().copied().zip(face.iter().copied().cycle().skip(1)).collect();
            while let Some((a, b)) = edges.pop() {
                use ink_core::interval::I;
                let axis = |i: usize| I::new(a[i].min(b[i]), a[i].max(b[i]));
                if crate::eval::eval_interval(&tape, ctx, [axis(0), axis(1), I::point(0.)], None).lo > 0. {
                    continue;
                }
                if budget == 0 || norm(sub(a, b)) <= EPS {
                    return Err(format!("Unverified: cutout {} may intersect a face or bend boundary", j + 1));
                }
                budget -= 1;
                let mid = mul(add(a, b), 0.5);
                edges.extend([(a, mid), (mid, b)]);
            }
        }
    }
    Ok(Tree { faces, sides, rounds: Vec::new() })
}
