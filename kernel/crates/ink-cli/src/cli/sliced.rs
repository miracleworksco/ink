//! `ink interfere` over a motion: a moving pair whose search ran out of budget over the whole span, asked again over
//! slices of it. A slice is a smaller question, so its search more often settles: a rack against a pinion over 2 s runs
//! out of boxes, and over 0.125 s is proven. The slices cover the span, so the pair holds if every slice holds and
//! overlaps if any one does (its witness, at its moment).
//!
//! Slices run in-process on the already-loaded `Session`, one slice at a time across all cores (so `ink::stop` stays
//! sound and the model is never re-parsed per slice).

use crate::*;
use ink::claims::Status;
use ink::lang::interfere::{Answer, Pair};

/// Slices asked first; one still undecided, or held only at sampled moments, is halved, at most `HALVINGS` times (8,
/// then 16, then 32 across the span).
const FIRST: usize = 8;
const HALVINGS: usize = 2;

/// Undecided over a motion for the search's own budget: not the call's time limit, an unbounded pair or one unsolved.
fn sliceable(p: &Pair) -> bool {
    match &p.answer {
        Answer::Moving { check } => {
            check.status == Status::Unknown
                && p.whole
                && !check.unbounded
                && !check.evidence.stopped()
                && check.motion.as_ref().is_none_or(|m| m.motion.stopped == 0 && !(m.ranged && m.motion.undecided.is_empty() && check.ranged.is_empty()))
        }
        _ => false,
    }
}

/// What became of one pair's slices.
#[derive(Default)]
struct Slices {
    held: Vec<((f64, f64), J)>,
    undecided: Vec<(f64, f64)>,
    overlaps: Option<((f64, f64), J)>,
}

/// Asks each undecided moving pair of `pairs` again over slices of the motion in-process, and puts what they settle
/// in its row of `rows` (with `sliced`, what slicing found). Returns how many pairs it sliced.
pub(crate) fn slice_undecided(s: &mut Session, pairs: &[Pair], rows: &mut [J], ask: &mut dyn FnMut(&mut Session, (f64, f64), &[String; 2]) -> Option<J>) -> usize {
    let Some(span) = s.motion.filter(|(t0, t1)| t1 > t0) else { return 0 };
    let todo: Vec<usize> = (0..pairs.len()).filter(|&k| sliceable(&pairs[k])).collect();
    if todo.is_empty() || ink::stop::reached() {
        return 0;
    }
    let start = Instant::now();
    let (prev_motion, prev_t, prev_boxes) = (s.motion, s.ctx.t, s.search_boxes);
    ink::claims::progress(json!({"running": "undecided moving pairs over slices of t", "pairs": todo.len()}));
    // Each slice ends where the next begins, and the last at t1 itself, so together they cover the span exactly.
    let cut = |(t0, t1): (f64, f64), k: usize| -> Vec<(f64, f64)> {
        let at = |i: usize| if i == k { t1 } else { t0 + (t1 - t0) * i as f64 / k as f64 };
        (0..k).map(|i| (at(i), at(i + 1))).collect()
    };
    let mut got: Vec<Slices> = pairs.iter().map(|_| Slices::default()).collect();
    for &k in &todo {
        if ink::stop::reached() {
            break;
        }
        let pair_names = &pairs[k].items;
        let g = &mut got[k];
        let mut work: Vec<(f64, f64)> = cut(span, FIRST);
        // Probe start and midpoint first at depth 0 (`[0, 4, 2, 6, 1, 3, 5, 7]`) so a pair that cannot settle at this
        // slice width moves to finer slices (or stops) instead of burning all remaining slices.
        if work.len() == FIRST {
            work = [0, 4, 2, 6, 1, 3, 5, 7].into_iter().map(|i| work[i]).collect();
        }
        for depth in 0..=HALVINGS {
            if work.is_empty() || g.overlaps.is_some() || ink::stop::reached() {
                break;
            }
            let probe_limit = if depth == 0 { 2 } else { 1 };
            s.search_boxes = (ink::query::BOXES / (FIRST << (2 * depth))).max(1 << 14);
            let deeper = depth < HALVINGS && !ink::stop::reached();
            let mut next_work: Vec<(f64, f64)> = Vec::new();
            let mut held_here = 0usize;
            let mut tried = 0usize;
            let mut iter = work.into_iter();
            while let Some(sl) = iter.next() {
                if ink::stop::reached() {
                    g.undecided.push(sl);
                    g.undecided.extend(iter);
                    break;
                }
                tried += 1;
                let row = ask(s, sl, pair_names);
                let stopped = ink::stop::reached();
                match row {
                    Some(r) if r["status"] == "fails" => {
                        if g.overlaps.as_ref().is_none_or(|(o, _)| sl.0 < o.0) {
                            g.overlaps = Some((sl, r));
                        }
                        break;
                    }
                    // Held only at sampled moments: a shorter slice may prove it.
                    Some(r) if r["status"] == "holds" && !(r["accuracy"].is_null() && deeper) => {
                        held_here += 1;
                        g.held.push((sl, r));
                    }
                    Some(r) if deeper && !stopped && (r["status"] == "holds" || r.get("motion").is_some() && r.get("unbounded").is_none() && r.get("unavailable").is_none()) => {
                        next_work.extend(cut(sl, 2));
                    }
                    _ => g.undecided.push(sl),
                }
                if tried == probe_limit && held_here == 0 && g.held.is_empty() {
                    if deeper {
                        for rem in iter {
                            next_work.extend(cut(rem, 2));
                        }
                    } else {
                        g.undecided.extend(iter);
                    }
                    break;
                }
            }
            work = next_work;
        }
    }
    s.search_boxes = prev_boxes;
    _ = s.set_moment(prev_t);
    s.motion = prev_motion;
    let ms = start.elapsed().as_secs_f64() * 1e3;
    for &k in &todo {
        let g = std::mem::take(&mut got[k]);
        let mut held: Vec<(f64, f64)> = g.held.iter().map(|h| h.0).collect();
        held.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut info = json!({"span": [n(span.0), n(span.1)], "slices_held": held.len()});
        let was = rows[k].clone();
        let merged = if let Some((sl, r)) = g.overlaps {
            info["overlaps_in"] = json!([n(sl.0), n(sl.1)]);
            Some(r)
        } else if g.undecided.is_empty() && gaps(span, &held).is_empty() {
            all_held(span, g.held)
        } else {
            // What no slice proved: those left undecided, and any not asked.
            info["undecided"] = J::Array(gaps(span, &held).iter().map(|&(a, b)| json!([n(a), n(b)])).collect());
            None
        };
        let row = &mut rows[k];
        if let Some(mut r) = merged {
            for key in ["pair", "relations", "contact_zones", "contact_set_aside"] {
                match was.get(key) {
                    Some(v) => r[key] = v.clone(),
                    None => _ = r.as_object_mut().map(|o| o.remove(key)),
                }
            }
            r["cached"] = json!(false);
            *row = r;
        }
        row["ms"] = n(was["ms"].as_f64().unwrap_or(0.0) + ms);
        row["sliced"] = info;
    }
    todo.len()
}

/// The spans of `span` that sorted `held` leaves uncovered.
fn gaps(span: (f64, f64), held: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let (mut at, mut out) = (span.0, Vec::new());
    for &(a, b) in held {
        if a > at {
            out.push((at, a));
        }
        at = at.max(b);
    }
    if at < span.1 {
        out.push((at, span.1));
    }
    out
}

/// One row holding over `span`, from slices that each hold and together cover it: the least accurate slice's (an
/// estimate if any is one), its motion over the whole span with every slice's steps.
fn all_held(span: (f64, f64), held: Vec<((f64, f64), J)>) -> Option<J> {
    let worst = |r: &J| r["accuracy"].as_f64().unwrap_or(f64::INFINITY);
    let steps: Option<u64> = held.iter().map(|(_, r)| r["motion"]["steps"].as_u64()).sum();
    let mut r = held.into_iter().map(|h| h.1).max_by(|a, b| worst(a).total_cmp(&worst(b)))?;
    if let Some(o) = r.as_object_mut() {
        o.remove("t");
        o.remove("apart");
    }
    if let Some(t) = r.get_mut("param_spans").and_then(|p| p.get_mut("t")) {
        *t = json!([n(span.0), n(span.1)]);
    }
    if let Some(m) = r.get_mut("motion").and_then(J::as_object_mut) {
        m.insert("span".into(), json!([n(span.0), n(span.1)]));
        m.remove("undecided");
        match steps {
            Some(k) if m.contains_key("steps") => _ = m.insert("steps".into(), json!(k)),
            _ => _ = m.remove("steps"),
        }
        m.remove("step");
    }
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gaps_held_slices_leave() {
        assert_eq!(gaps((0.0, 2.0), &[(0.0, 0.5), (0.5, 1.0), (1.5, 2.0)]), [(1.0, 1.5)]);
        assert!(gaps((0.0, 2.0), &[(0.0, 1.0), (1.0, 2.0)]).is_empty());
        assert_eq!(gaps((0.0, 2.0), &[]), [(0.0, 2.0)]);
    }

    #[test]
    fn held_slices_make_one_row_over_the_span_as_accurate_as_the_least() {
        let row =
            |acc: J, steps: u64, from: f64| json!({"status": "holds", "accuracy": acc, "t": from, "motion": {"span": [from, from + 1.0], "steps": steps, "undecided": [[0, 1]]}});
        let held = vec![((0.0, 1.0), row(json!(0.05), 3, 0.0)), ((1.0, 2.0), row(json!(0.1), 4, 1.0))];
        let r = all_held((0.0, 2.0), held).unwrap();
        assert_eq!(r, json!({"status": "holds", "accuracy": 0.1, "motion": {"span": [0.0, 2.0], "steps": 7}}));
        let held = vec![((0.0, 1.0), row(json!(0.05), 3, 0.0)), ((1.0, 2.0), row(J::Null, 4, 1.0))];
        assert!(all_held((0.0, 2.0), held).unwrap()["accuracy"].is_null(), "an estimate in any slice makes the whole an estimate");
    }
}
