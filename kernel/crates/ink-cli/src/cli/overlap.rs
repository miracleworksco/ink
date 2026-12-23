//! What `ink interfere` says of the bare solids behind a row that rests or moves with neither: how deep an overlap a
//! contact zone hides, or one too close to the accuracy to call, and a move that parts two that overlap.

use crate::*;
use ink::claims::{Check, ClaimOptions, Status, check};
use ink::lang::Claim;
use ink::lang::answer::check_json;
use ink::lang::interfere::{Answer, Pair};

fn asked(s: &mut Session, a: u32, b: u32, tol: f64) -> Option<Check> {
    check(s, Claim::Disjoint(a, b), None, ClaimOptions { accuracy: Some(tol), ..Default::default() }).ok()
}

/// A point inside both solids, and how deep.
type Deepest = (V3, f64);

/// The bare solids `a` and `b`, asked at half of `tol` so that an overlap about as deep as it is found: `Some(None)`
/// proven clear of each other, `Some(Some(_))` their overlap. `None`: not settled.
fn bare(s: &mut Session, a: u32, b: u32, tol: f64) -> Option<Option<Deepest>> {
    let found = asked(s, a, b, 0.5 * tol)?;
    match found.status {
        Status::Holds => Some(None),
        Status::Fails => Some(Some(deepest(&check_json(&found, &[]))?)),
        Status::Unknown => None,
    }
}

fn deepest(row: &J) -> Option<Deepest> {
    let w = row["witness"].as_array()?;
    Some(([w.first()?.as_f64()?, w.get(1)?.as_f64()?, w.get(2)?.as_f64()?], row["depth"].as_f64()?))
}

/// A straight move of `b` proven to part it from `a`, to `tol`: out of the nearer face of either at the deepest point
/// found, by what both are entered there. `depth` is half of that where two faces are pushed into each other. Not
/// always the shortest move; `None` where neither way parts them (a thread, a pin in a hole).
fn parted_by(s: &mut Session, a: u32, b: u32, at: V3, tol: f64) -> Option<(f64, V3)> {
    let tapes = [a, b].map(|f| Tape::new(&s.doc.g, f));
    let value = |k: usize, p: V3| ink::eval::eval_point(&tapes[k], &s.ctx, p);
    let by = -(value(0, at) + value(1, at));
    let outward = |k: usize| {
        const H: f64 = 1e-4;
        let slope: V3 = std::array::from_fn(|i| {
            let step = |h: f64| value(k, std::array::from_fn(|j| at[j] + if i == j { h } else { 0.0 }));
            step(H) - step(-H)
        });
        ink::v3::direction(slope.map(|c| if c.abs() < 1e-6 * H { 0.0 } else { c }))
    };
    let ways = [outward(0), outward(1).map(|u| u.map(|c| -c))];
    if !(by.is_finite() && by > 0.0) {
        return None;
    }
    ways.into_iter().flatten().find_map(|u| {
        let mut xf = s.doc.identity();
        xf.t = u.map(|c| s.doc.g.constant(c * by));
        let moved = s.doc.warped(b, &xf);
        (asked(s, a, moved, tol)?.status == Status::Holds).then_some((by, u))
    })
}

/// What was found of a pair, in its first part's frame.
#[derive(Clone, Copy)]
enum Found {
    Overlap(Option<Option<Deepest>>),
    Parted(Option<(f64, V3)>),
}

/// Two parts' shapes, how the second stands to the first, the accuracy asked, and which question: pairs placed alike
/// (each copy of a sub-assembly) are asked once.
type Alike = (u32, u32, [i64; 12], u64, bool);

fn inverse(p: &Rigid) -> Rigid {
    let r: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| p.r[j][i]));
    Rigid { r, t: std::array::from_fn(|i| -(0..3).map(|k| r[i][k] * p.t[k]).sum::<f64>()) }
}

fn alike(a: &Item, b: &Item, [pa, pb]: [Rigid; 2], tol: f64, fails: bool) -> Alike {
    let home = inverse(&pa);
    let turned = (0..9).map(|k| (0..3).map(|m| home.r[k / 3][m] * pb.r[m][k % 3]).sum::<f64>() * 1e9);
    let of: Vec<i64> = turned.chain(home.apply(pb.t).map(|x| x * 1e7)).map(|x| x.round() as i64).collect();
    (a.shape, b.shape, of.try_into().expect("twelve entries"), tol.to_bits(), fails)
}

/// What explaining may take: this much of the time the pairs took, or [`LEAST`] seconds. Before the call's own limit it
/// takes at most half of what is left.
const SHARE: f64 = 0.5;
const LEAST: f64 = 0.5;

/// [`describe`] on its own allowance: running out leaves rows not settled, and never marks the answer stopped.
pub(super) fn explain(s: &mut Session, items: &[Item], pairs: &[Pair], rows: &mut [J], accuracy: f64, took: f64) -> std::collections::HashSet<usize> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs_f64((SHARE * took).max(LEAST));
    ink::stop::within(0.5, || describe(s, items, pairs, rows, accuracy, until)).0
}

/// Adds to the still rows of `rows`: `allowed_overlap` where a declared contact holds an overlap, `overlap` and a hint
/// where one is as deep as the accuracy, `parted_by` where one fails. A contact's overlap not settled says so. Returns which contacts hold something, by index.
fn describe(s: &mut Session, items: &[Item], pairs: &[Pair], rows: &mut [J], accuracy: f64, until: std::time::Instant) -> std::collections::HashSet<usize> {
    let (mut used, mut known) = (std::collections::HashSet::new(), std::collections::HashMap::new());
    let by_label: std::collections::HashMap<&str, &Item> = items.iter().map(|it| (it.label.as_str(), it)).collect();
    let moment = s.ctx.clone();
    for (p, row) in pairs.iter().zip(rows) {
        let Answer::Still { check, .. } = &p.answer else {
            used.extend(&p.zones);
            continue;
        };
        let (declared, tol) = (!p.zones.is_empty(), check.asked.unwrap_or(accuracy));
        let told = match check.status {
            Status::Holds => declared,
            Status::Unknown => !declared && !check.stopped(),
            Status::Fails => check.ranged.is_empty(),
        };
        let (Some(&a), Some(&b)) = (by_label.get(p.items[0].as_str()), by_label.get(p.items[1].as_str())) else { continue };
        if !told {
            used.extend(&p.zones);
            continue;
        }
        let poses = super::fastener::pose_of(s, a, &moment).zip(super::fastener::pose_of(s, b, &moment)).map(|(x, y)| [x, y]);
        let key = poses.map(|at| alike(a, b, at, tol, check.status == Status::Fails));
        // Into the first part's frame and out of it, a point or (`turn`) a direction.
        let frame = poses.map_or(Rigid::IDENTITY, |at| at[0]);
        let turn = |r: &Rigid, v: V3| std::array::from_fn(|i| (0..3).map(|k| r.r[i][k] * v[k]).sum());
        let found = key.and_then(|k| known.get(&k).copied()).unwrap_or_else(|| {
            if ink::stop::reached() || std::time::Instant::now() >= until {
                return Found::Overlap(None);
            }
            let (fa, fb, home) = (s.doc.placed_field(a), s.doc.placed_field(b), inverse(&frame));
            match check.status {
                Status::Fails => Found::Parted(deepest(row).and_then(|(at, _)| parted_by(s, fa, fb, at, tol)).map(|(by, u)| (by, turn(&home, u)))),
                _ => Found::Overlap(bare(s, fa, fb, tol).map(|o| o.map(|(at, depth)| (home.apply(at), depth)))),
            }
        });
        known.extend(key.map(|k| (k, found)));
        // Proven clear without its contacts, they hold nothing here.
        if !matches!(found, Found::Overlap(Some(None))) {
            used.extend(&p.zones);
        }
        match (found, check.status) {
            (Found::Overlap(Some(Some((at, depth)))), status) => {
                let overlap = json!({"witness": frame.apply(at).map(n), "depth": n(depth)});
                if status == Status::Holds {
                    row["allowed_overlap"] = overlap;
                    continue;
                }
                row["overlap"] = overlap;
                row["hint"] = json!(format!(
                    "The parts overlap by {depth:.3} mm, about as deep as the accuracy asked ({tol} mm), so they are proven neither clear nor deeper than it. \
                     A smaller --accuracy looks finer: under {depth:.3} the pair fails. If they are pressed together by design, declare it: (relate A B KIND) with a zone, or (contact A B ZONE)"
                ));
            }
            (Found::Overlap(Some(None)), Status::Holds) => row["allowed_overlap"] = json!({"depth": 0.0}),
            (Found::Overlap(None), Status::Holds) => row["allowed_overlap"] = json!({"status": "unknown"}),
            (Found::Parted(Some((by, u))), _) => row["parted_by"] = json!({"move": p.items[1], "by": n(by), "along": turn(&frame, u).map(n), "checked": "between these two only"}),
            _ => {}
        }
    }
    used
}
