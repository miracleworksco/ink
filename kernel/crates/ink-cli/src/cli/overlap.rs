//! What `ink interfere` says of the bare solids behind a row that rests or moves with neither: how deep an overlap a
//! contact zone hides, or one too close to the accuracy to call, and a move that parts two that overlap.

use super::fastener::inverse;
use crate::*;
use ink::claims::{Check, ClaimOptions, Status, check};
use ink::lang::Claim;
use ink::lang::answer::check_json;
use ink::lang::interfere::{Answer, Pair};
use std::cell::Cell;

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
        Status::Fails => Some(Some(deepest(&check_json(&found, &super::claims::param_names(s)))?)),
        Status::Unknown => None,
    }
}

fn deepest(row: &J) -> Option<Deepest> {
    let w = row.get("depth_at").unwrap_or(&row["witness"]).as_array()?;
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

/// Says in `row` when a pair that clashes at `seen` first does and where it is deepest, to accuracy `tol`.
fn over_the_motion(s: &mut Session, (a, b): (&Item, &Item), zone: Option<u32>, (seen, tol): (f64, f64), row: &mut J, looks: &Cell<usize>, stopped: &dyn Fn() -> bool) {
    use ink::motion::{Clash, clash};
    let (fa, fb) = (s.doc.placed_field(a), s.doc.placed_field(b));
    let claim = ink::claims::pair_claim(&mut s.doc.g, (fa, fb), zone);
    let Ok(Some(Clash { first, clear_to, deepest, cut })) = clash(s, &claim, seen, ClaimOptions { accuracy: Some(tol), ..Default::default() }, looks, stopped) else { return };
    let names = param_names(s);
    let of = |c: &Check, t: f64| {
        let mut r = check_json(c, &names);
        r["t"] = n(t);
        r
    };
    let (at_first, at_deepest) = (of(&first.check, first.t), of(&deepest.check, deepest.t));
    for k in ["t", "witness", "value", "depth", "depth_is", "depth_at", "params"] {
        match at_deepest.get(k) {
            Some(x) => row[k] = x.clone(),
            None => _ = row.as_object_mut().expect("a row").remove(k),
        }
    }
    row["first_clash"] =
        json!({"t": at_first["t"], "depth": at_first["depth"], "witness": at_first.get("depth_at").unwrap_or(&at_first["witness"]), "proven_clear_until": clear_to.map(n)});
    if cut {
        let clear = clear_to.map_or("Nothing before it is proven clear".to_string(), |t| format!("They are proven clear up to {} s", ink::claims::sig_down(t)));
        row["first_clash"]["cut_short"] = json!(format!("not every moment was looked at. {clear}, and they may be deeper than this at another. A shorter --t-span looks closer"));
    }
    // Where they are deepest, at that moment.
    let (span, t0) = (s.motion.take(), s.ctx.t);
    if zone.is_none()
        && !stopped()
        && s.set_moment(deepest.t).is_ok()
        && let Some((at, _)) = super::overlap::deepest(&at_deepest)
        && let Some((by, u)) = parted_by(s, fa, fb, at, tol)
    {
        row["parted_by"] = json!({"move": b.label, "by": n(by), "along": u.map(n), "checked": "between these two only, at t"});
    }
    s.motion = span;
    let _ = s.set_moment(t0);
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

fn alike(a: &Item, b: &Item, [pa, pb]: [Rigid; 2], tol: f64, fails: bool) -> Alike {
    let home = inverse(&pa);
    let turned = (0..9).map(|k| (0..3).map(|m| home.r[k / 3][m] * pb.r[m][k % 3]).sum::<f64>() * 1e9);
    let of: Vec<i64> = turned.chain(home.apply(pb.t).map(|x| x * 1e7)).map(|x| x.round() as i64).collect();
    (a.shape, b.shape, of.try_into().expect("twelve entries"), tol.to_bits(), fails)
}

/// When explaining begins no other question: after this much of the time the pairs took, or [`LEAST`] seconds. Those begun
/// may go on until it has taken as long as the pairs did, or [`LAST`] seconds. Before the call's own limit it takes at
/// most half of what is left.
const SHARE: f64 = 0.5;
const LEAST: f64 = 0.5;
const LAST: f64 = 4.0;
/// Of clashes in motion: the moments looked at for one (35 settle most), and for all of them together, in the order of
/// their rows. What they say must not depend on how busy the machine is: they are counted, as is what each reads, and
/// never timed.
const LOOKS: usize = 64;
const ALL_LOOKS: usize = 512;
/// How many clashes are looked into beside each other, by as many looks each.
const WAVE: usize = 16;

/// [`describe`] on its own allowance: running out leaves rows not settled, and never marks the answer stopped.
/// Without `settled`, only what stays open is explained.
#[allow(clippy::too_many_arguments)]
pub(super) fn explain(
    s: &mut Session,
    items: &[Item],
    pairs: &[Pair],
    zones: &[Option<u32>],
    rows: &mut [J],
    accuracy: f64,
    took: f64,
    settled: bool,
) -> std::collections::HashSet<usize> {
    ink::stop::within(0.5, || first_clashes(s, items, pairs, zones, rows, accuracy));
    let until = std::time::Instant::now() + std::time::Duration::from_secs_f64((SHARE * took).max(LEAST));
    ink::stop::within_seconds(0.5, took.max(LAST), || describe(s, items, pairs, rows, accuracy, until, settled)).0
}

/// Adds to each moving row that fails when the two first clash (`first_clash`), makes its witness and depth the deepest's,
/// and says the straight move that parts them there. `zones`: what each contact lets the two share.
/// One it could not say this of says why.
fn first_clashes(s: &mut Session, items: &[Item], pairs: &[Pair], zones: &[Option<u32>], rows: &mut [J], accuracy: f64) {
    let mut left = ALL_LOOKS;
    let fails = |p: &Pair| matches!(&p.answer, Answer::Moving { check } if check.status == Status::Fails);
    let clashes: Vec<usize> = (0..pairs.len()).filter(|&k| fails(&pairs[k])).collect();
    if clashes.is_empty() {
        return;
    }
    let named: std::collections::HashSet<&str> = clashes.iter().flat_map(|&k| &pairs[k].items).map(String::as_str).collect();
    let met: Vec<Item> = items.iter().filter(|it| named.contains(it.label.as_str())).cloned().collect();
    ink::lang::interfere::knowing(s, &met, |s| {
        // Some beside each other, as many on any machine: what is said must not depend on it.
        for now in clashes.chunks(WAVE) {
            let each = (left / now.len()).min(LOOKS);
            let looked = s.on_copies(now, |s, &k| first_clash(s, items, &pairs[k], zones, &rows[k], accuracy, each));
            for (&k, (row, looks)) in now.iter().zip(looked) {
                rows[k] = row;
                left = left.saturating_sub(looks);
            }
        }
    });
}

/// `row` of a pair that clashes in motion with what [`first_clashes`] adds, and how many of the `most` moments it may look
/// at it did.
fn first_clash(s: &mut Session, items: &[Item], p: &Pair, zones: &[Option<u32>], row: &J, accuracy: f64, most: usize) -> (J, usize) {
    let (mut row, looks) = (row.clone(), Cell::new(most));
    let Answer::Moving { check } = &p.answer else { return (row, 0) };
    let named = |k: usize| items.iter().find(|it| it.label == p.items[k]);
    let alone = format!("ask this one alone: --target {},{}", p.items[0], p.items[1]);
    let not_looked_for = if ink::stop::reached() {
        format!("the time limit passed first. Give a larger --timeout, or {alone}")
    } else if most == 0 {
        format!("the clashes listed before this one were looked into first. Mend those, or {alone}")
    } else if let (Some(a), Some(b), Some(t), false) = (named(0), named(1), check.motion.as_ref().and_then(|m| m.motion.t), p.set_aside) {
        let zone = p.zones.iter().filter_map(|&k| zones[k]).reduce(|x, y| s.doc.g.min(x, y));
        over_the_motion(s, (a, b), zone, (t, check.asked.unwrap_or(accuracy)), &mut row, &looks, &ink::stop::reached);
        match ink::stop::reached() {
            true => format!("the time limit passed on the way. Give a larger --timeout, or {alone}"),
            false => "the clash was not found again where it was found: its own row says all that is known of it".to_string(),
        }
    } else {
        "it is no plain overlap at a moment of the motion: its own row says what it is".to_string()
    };
    if row["first_clash"].is_null() {
        row["first_clash"] = json!({ "not_looked_for": not_looked_for });
    }
    (row, most - looks.get())
}

/// Adds to the still rows of `rows`: `allowed_overlap` where a declared contact holds an overlap, `overlap` and a hint
/// where one is as deep as the accuracy, `parted_by` where one fails. A contact's overlap not settled says so. Returns
/// which contacts hold something, by index.
#[allow(clippy::too_many_arguments)]
fn describe(s: &mut Session, items: &[Item], pairs: &[Pair], rows: &mut [J], accuracy: f64, until: std::time::Instant, settled: bool) -> std::collections::HashSet<usize> {
    let mut used = std::collections::HashSet::new();
    let by_label: std::collections::HashMap<&str, &Item> = items.iter().map(|it| (it.label.as_str(), it)).collect();
    let moment = s.ctx.clone();
    // Each row told of, by how its parts stand, and each way they stand asked once.
    let mut at: std::collections::HashMap<Alike, usize> = std::collections::HashMap::new();
    let (mut asks, mut tell) = (Vec::new(), Vec::new());
    for (k, p) in pairs.iter().enumerate() {
        let Answer::Still { check, .. } = &p.answer else {
            used.extend(&p.zones);
            continue;
        };
        let (declared, tol) = (!p.zones.is_empty(), check.asked.unwrap_or(accuracy));
        let told = match check.status {
            Status::Holds => declared && settled,
            Status::Unknown => !declared && !check.stopped(),
            Status::Fails => check.ranged.is_empty() && settled,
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
        let ask = key.and_then(|key| at.get(&key).copied()).unwrap_or_else(|| {
            let clash = (check.status == Status::Fails).then(|| deepest(&rows[k]));
            asks.push((a, b, frame, tol, clash));
            asks.len() - 1
        });
        at.extend(key.map(|key| (key, ask)));
        tell.push((k, check.status, frame, tol, ask));
    }
    let turn = |r: &Rigid, v: V3| std::array::from_fn(|i| (0..3).map(|k| r.r[i][k] * v[k]).sum());
    // They stand to each other at every moment as at this one: asked at it alone, over no motion they ride together.
    let motion = s.motion.take();
    let found = s.side_by_side(&asks, |s, (a, b, frame, tol, clash)| {
        if ink::stop::reached() || std::time::Instant::now() >= until {
            return Found::Overlap(None);
        }
        let (fa, fb, home) = (s.doc.placed_field(a), s.doc.placed_field(b), inverse(frame));
        match clash {
            Some(clash) => Found::Parted(clash.and_then(|(at, _)| parted_by(s, fa, fb, at, *tol)).map(|(by, u)| (by, turn(&home, u)))),
            // One stopped on the way to its deepest point has no depth to tell.
            None => Found::Overlap(bare(s, fa, fb, *tol).filter(|o| o.is_none() || !ink::stop::reached()).map(|o| o.map(|(at, depth)| (home.apply(at), depth)))),
        }
    });
    s.motion = motion;
    for (k, status, frame, tol, ask) in tell {
        let (p, row, found) = (&pairs[k], &mut rows[k], found[ask]);
        // Proven clear without its contacts, they hold nothing here.
        if !matches!(found, Found::Overlap(Some(None))) {
            used.extend(&p.zones);
        }
        match (found, status) {
            (Found::Overlap(Some(Some((at, depth)))), status) => {
                let overlap = json!({"witness": frame.apply(at).map(n), "depth": n(depth), "depth_is": "at least"});
                if status == Status::Holds {
                    row["allowed_overlap"] = overlap;
                    continue;
                }
                row["overlap"] = overlap;
                let depth = ink::claims::sig_down(depth);
                row["hint"] = json!(format!(
                    "The parts overlap by at least {depth} mm, about as deep as the accuracy asked ({tol} mm), so they are proven neither clear nor deeper than it. \
                     A smaller --accuracy looks finer: under {depth} the pair fails. If they are pressed together by design, declare it: (relate A B KIND) with a zone, or (contact A B ZONE)"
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
