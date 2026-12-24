//! `ink interfere`'s automatic contact for catalog fasteners: a pair that overlaps or is too close to call, has no
//! `(contact ...)`, and has a catalog screw, nut or flat washer in it gets the strictly bounded zone of
//! [`ink::fastener`] (the rules shared with the verify plugin), and holds if its overlap is proven to lie inside
//! it. Only a pair still relative to each other gets one: the zone rides on the fastener, placed as it is. Over a
//! motion that means a pair riding one rigid carrier, asked once in that carrier's frame
//! (`ink::lang::motion::carried`).

mod threads;

use crate::*;
use ink::claims::{Check, ClaimOptions, Status};
use ink::eval::Ctx;
use ink::fastener::{FastenerPart, FastenerSpec, Meeting, contact_zone, extract_fastener_spec, has_nylon_insert_tag, other_nut, other_thread};
use ink::graph::Fingerprint;
use ink::lang::interfere::{Answer, Excuse, Pair, Plan};
use ink::lang::motion::Carried;

/// The catalog fastener spec of an instance: its body's record, file, own box, nylon-insert tag and seat frame.
fn spec_of(s: &mut Session, it: &Item) -> Option<FastenerSpec> {
    let (name, _) = it.instance.as_ref()?;
    let body = s.doc.body(name)?;
    let (file, seat) = (body.file.to_string(), body.frames.iter().any(|(f, _)| f == "seat"));
    let nylon = has_nylon_insert_tag(&s.doc.g, body.shape);
    let attr = |a: &ink::lang::Attrs| {
        a.iter().find(|(k, _)| k == "spec").and_then(|(_, v)| match v {
            Value::Data(d) => Some(d.clone()),
            _ => None,
        })
    };
    let own = s.doc.is_own_file(&file);
    let rec = (!own).then(|| s.doc.record_of(body.scope()).cloned().map(ink::lang::Data::new)).flatten().or_else(|| attr(&body.attrs)).or_else(|| attr(&it.attrs))?;
    let (lo, hi, _) = s.bounds(it.shape)?;
    extract_fastener_spec(&rec, Some(&file), (lo, hi), nylon, seat)
}

/// [`ink::lang::interfere::plan`] with the one rule of what a declared contact may not excuse: a catalog screw inside a thread
/// it does not turn into. It stands where the part has no thread the screw can reach, or none but its own ([`threads`]): where
/// one is there and could not be read, an overlap leaves the pair undecided. Where the contact is set aside whole, [`exempt`]
/// may still allow the screw's seat.
pub(crate) fn plan(s: &mut Session, items: Vec<Item>, target: Option<&ink::lang::Target>, res: Option<f64>, accuracy: Option<f64>) -> Result<Plan, InkError> {
    let moment = moment_of(s);
    ink::lang::interfere::plan_where(s, items, target, res, accuracy, &mut |s, a, b, still| {
        let (sa, sb) = (spec_of(s, a), spec_of(s, b));
        let screw = |s: &Option<FastenerSpec>| s.as_ref().is_some_and(|s| ink::fastener::thread_of(s).is_some());
        let ((spec, screw), (nut, mate)) = match (screw(&sa), screw(&sb)) {
            (true, false) => ((sa, a), (sb, b)),
            (false, true) => ((sb, b), (sa, a)),
            _ => return Excuse::Stands,
        };
        let Some(spec) = spec else { return Excuse::Stands };
        let places = isometry_of(s, screw, &moment).zip(isometry_of(s, mate, &moment));
        if let Some((at, stands)) = places {
            if nut.is_some_and(|nut| other_nut(&spec, &nut, at.det() * stands.det() < 0.0)) {
                return Excuse::SetAside;
            }
            let tapes = [screw, mate].map(|it| Tape::new(&s.doc.g, it.shape));
            let field = |k: usize, x: V3| ink::eval::eval_point(&tapes[k], &moment, x);
            let meeting = Meeting { spec: &spec, screw: &|x| field(0, x), mate: &|x| field(1, x) };
            if still && other_thread(meeting, &compose(&inverse(&stands), &at)) {
                return Excuse::SetAside;
            }
        }
        let found = places.and_then(|_| threads::reached(s, &spec, [screw, mate], still, &moment));
        let found = found.unwrap_or_else(|| threads::Reached { other: vec![], unread: vec![s.doc.g.constant(-1.0)] });
        let unread = (!found.unread.is_empty()).then_some(UNREAD_THREAD);
        let Some(not) = found.other.into_iter().chain(found.unread).reduce(|a, b| s.doc.g.min(a, b)) else { return Excuse::Stands };
        let not = match &mate.instance {
            Some((_, xf)) => s.doc.warped(not, xf),
            None => not,
        };
        Excuse::But { not, unread }
    })
}

/// Why a pair is undecided whose contact would excuse a thread nobody could read.
const UNREAD_THREAD: &str = "The part has a thread here that could not be read, or where the screw can stand is not known. Whether the thread is the screw's own cannot be told, \
     and the contact declared here does not excuse another's. ink verify fastener-fit reads the joint as it is placed";

/// What a pair whose declared contact [`plan`] set aside says of it.
pub(crate) const OTHER_THREAD: &str = "The contact declared here does not excuse the thread: the part has one of another pitch or hand than the screw's";

/// The moment a pose is read at: the start of a motion.
fn moment_of(s: &Session) -> Ctx {
    Ctx { t: s.motion.map_or(s.ctx.t, |m| m.0), t_span: None, ..s.ctx.clone() }
}

/// The placement of an instance at `at` (a moment, the params at their values), if a proper rigid one.
pub(super) fn pose_of(s: &Session, it: &Item, at: &Ctx) -> Option<Rigid> {
    isometry_of(s, it, at).filter(|r| r.det() > 0.0)
}

/// [`pose_of`], mirrored or not.
fn isometry_of(s: &Session, it: &Item, at: &Ctx) -> Option<Rigid> {
    let Some((_, xf)) = &it.instance else { return Some(Rigid::IDENTITY) };
    let v: Vec<f64> = xf.r.iter().flatten().chain(&xf.t).map(|&n| s.doc.scalar(n, at)).collect();
    let r = Rigid::from_entries(v.try_into().ok()?);
    rigid(&r).then_some(r)
}

/// Whether `r` is finite, with no stretch.
fn rigid(r: &Rigid) -> bool {
    let ortho = (0..3).all(|i| (0..3).all(|j| ((0..3).map(|k| r.r[k][i] * r.r[k][j]).sum::<f64>() - f64::from(u8::from(i == j))).abs() < 1e-6));
    r.t.iter().all(|x| x.is_finite()) && ortho
}

/// Whether `r` is a finite turn and move, with no mirror and no stretch.
fn proper(r: &Rigid) -> bool {
    rigid(r) && r.det() > 0.0
}

pub(super) fn inverse(p: &Rigid) -> Rigid {
    let r: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| p.r[j][i]));
    Rigid { r, t: std::array::from_fn(|i| -(0..3).map(|k| r[i][k] * p.t[k]).sum::<f64>()) }
}

/// `a` after `b`.
fn compose(a: &Rigid, b: &Rigid) -> Rigid {
    Rigid { r: std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a.r[i][k] * b.r[k][j]).sum())), t: a.apply(b.t) }
}

/// Where a proof found the overlap, and when.
fn witness(check: &Check) -> Option<(V3, f64)> {
    use ink::claims::Evidence;
    match &check.evidence {
        Evidence::Empty(proof) | Evidence::Overlaps(proof, _) => match &proof.verdict {
            ink::query::Verdict::Disproven { witness, t, .. } => Some((*witness, *t)),
            _ => None,
        },
        _ => None,
    }
}

/// A pair an automatic fastener zone holds.
pub(crate) struct Allowed {
    /// Its index in the pairs given.
    pub(crate) pair: usize,
    /// Its answer before the allowance: the proof that the bare solids overlap, or a search that could not tell.
    /// The pair's own answer is now the proof that any overlap lies inside the zone, which says nothing of where
    /// the solids meet.
    pub(crate) raw: Check,
    /// Set where the proof was made once in the frame of the rigid carrier both parts ride: what that proof
    /// depends on, and this pair, as one number (`ink::lang::motion::Carried::key`).
    pub(crate) certificate: Option<u128>,
    /// When a motion span is active and `raw` was proved once in the riding carrier (`Answer::Still`),
    /// the time at which `raw`'s world witness was evaluated (`s.ctx.t`).
    pub(crate) at_t: Option<f64>,
}

impl Allowed {
    /// The overlap the zone allows, as a failing row gives it: a point inside both solids and how deep. None
    /// where the bare solids were too close to call: no overlap was found to allow.
    pub(crate) fn overlap_json(&self, names: &[String]) -> Option<J> {
        let row = ink::lang::answer::check_json(&self.raw, names);
        let mut out = json!({});
        for key in ["witness", "depth", "depth_at", "params", "t"] {
            if let Some(v) = row.get(key) {
                out[key] = v.clone();
            }
        }
        out.get("witness")?;
        if out.get("t").is_none()
            && let Some(t) = self.at_t
        {
            out["t"] = ink::lang::command::n(t);
        }
        Some(out)
    }
}

/// What a count of [`Allowed`] pairs means, and how to ask of the bare solids.
pub(crate) const NOTE: &str = "Pairs marked auto_fastener_contact hold only because an automatic fastener zone allows their overlap. \
     To check the full shapes, add (require fit (disjoint (shape-of A) (shape-of B)) (accuracy X)) with the pair's paths and desired accuracy, \
     then run ink require FILE --name fit.";

/// The seat band's half-thickness for a pair asked to `tol`.
fn seat_band(tol: f64) -> f64 {
    (0.2 * tol).clamp(1e-4, 0.010)
}

/// The pair's two solids met and the zone that may hold their overlap, in the world as placed at `moment`: the
/// zone rides the fastener's own placement.
fn in_world(s: &mut Session, [a, b]: [&Item; 2], specs: [Option<&FastenerSpec>; 2], poses: [Rigid; 2], moment: &Ctx, hint: Option<V3>, tol: f64) -> Option<(u32, u32)> {
    let (ba, bb) = (s.item_bounds(a)?, s.item_bounds(b)?);
    let region: (V3, V3) = (std::array::from_fn(|i| ba.0[i].max(bb.0[i])), std::array::from_fn(|i| ba.1[i].min(bb.1[i])));
    let (fa, fb) = (s.doc.placed_field(a), s.doc.placed_field(b));
    let tapes = [Tape::new(&s.doc.g, fa), Tape::new(&s.doc.g, fb)];
    let mate = |i: usize, x: V3| ink::eval::eval_point(&tapes[i], moment, x);
    let parts = [FastenerPart { index: 0, name: &a.label, pose: poses[0], spec: specs[0] }, FastenerPart { index: 1, name: &b.label, pose: poses[1], spec: specs[1] }];
    let zone = contact_zone(&parts[0], &parts[1], &mate, region, hint, seat_band(tol))?;
    let local = zone.build_local_sdf(&mut s.doc.g)?;
    let world = match &[a, b][zone.anchor_part].instance {
        Some((_, xf)) => s.doc.warped(local, xf),
        None => local,
    };
    Some((s.doc.g.max(fa, fb), world))
}

/// [`in_world`] in the frame of the carrier both parts ride (`ink::lang::motion::carried`): the same rules read
/// the same solids where neither moves, so the zone, its anchor and every shape it is made of are fixed there.
/// With them, what the answer depends on beyond the carrier: the rules, the zone they gave and the accuracy.
fn in_carrier(
    s: &mut Session,
    c: &Carried,
    [a, b]: [&Item; 2],
    specs: [Option<&FastenerSpec>; 2],
    moment: &Ctx,
    hint: Option<(V3, f64)>,
    tol: f64,
) -> Option<(u32, u32, Fingerprint)> {
    let (ba, bb) = (s.bounds(c.fields[0])?, s.bounds(c.fields[1])?);
    let region: (V3, V3) = (std::array::from_fn(|i| ba.0[i].max(bb.0[i])), std::array::from_fn(|i| ba.1[i].min(bb.1[i])));
    let tapes = [Tape::new(&s.doc.g, c.fields[0]), Tape::new(&s.doc.g, c.fields[1])];
    let mate = |i: usize, x: V3| ink::eval::eval_point(&tapes[i], moment, x);
    // The overlap was found in the world at some moment. Any moment's carrier that lands it inside both solids
    // gives a point of their overlap in the carrier, and nothing else is used.
    let inside = |x: &V3| mate(0, *x) < 0.0 && mate(1, *x) < 0.0;
    let hint = hint.and_then(|(w, t)| [t, moment.t, s.ctx.t].into_iter().filter_map(|t| c.local(s, w, t)).find(inside));
    if !c.poses.iter().all(proper) {
        return None;
    }
    let parts = [FastenerPart { index: 0, name: &a.label, pose: c.poses[0], spec: specs[0] }, FastenerPart { index: 1, name: &b.label, pose: c.poses[1], spec: specs[1] }];
    let band = seat_band(tol);
    let zone = contact_zone(&parts[0], &parts[1], &mate, region, hint, band)?;
    let local = zone.build_local_sdf(&mut s.doc.g)?;
    let placed = s.doc.warped(local, &c.at[zone.anchor_part]);
    let mut asked = Fingerprint::default();
    asked.str("automatic fastener contact 1").str(&format!("{zone:?}")).f64(tol).f64(band);
    s.doc.g.fingerprint(&[placed], &s.ctx.params, false, &mut asked);
    Some((s.doc.g.max(c.fields[0], c.fields[1]), placed, asked))
}

pub(super) const PENDING: &str = "Time limit reached before automatic fastener contact was decided. The witness is for the bare solids.";

fn pending(check: &mut Check) {
    check.status = Status::Unknown;
    check.note = Some(PENDING);
}

/// Upgrades each overlapping or undecided pair of `pairs` that a catalog fastener's automatic zone (module doc)
/// proves clear outside of to holding, with that proof as its answer. Returns the pairs upgraded, each with the
/// answer it had.
/// The one place a fastener's contact is allowed: `ink interfere` and `ink require`'s placement both ask it.
///
/// Over a motion, a pair riding one rigid carrier is asked once in that carrier's frame, where nothing it reads
/// moves: the proof there is the proof at every moment. A pair that moves and rides no such carrier keeps the
/// answer its motion gave: one pose's zone allows nothing at another.
pub(crate) fn exempt(s: &mut Session, items: &[Item], pairs: &mut [Pair], accuracy: f64) -> Vec<Allowed> {
    exempt_until(s, items, pairs, accuracy, ink::stop::reached)
}

fn exempt_until(s: &mut Session, items: &[Item], pairs: &mut [Pair], accuracy: f64, stopped: impl Fn() -> bool) -> Vec<Allowed> {
    let mut done = Vec::new();
    let moment = moment_of(s);
    for (k, p) in pairs.iter_mut().enumerate() {
        // A pair too close to call is asked as an overlapping one is: whatever the two share lies inside the zone
        // or it does not, wherever along the thread the mate sits. One the time limit left undecided stays so.
        let undecided = p.status() == Status::Unknown;
        if !(p.overlaps() || undecided) || !p.zones.is_empty() {
            continue;
        }
        let (check, moving) = match &mut p.answer {
            Answer::Still { check, .. } => (check, false),
            Answer::Moving { check } => (check, true),
            _ => continue,
        };
        if undecided && check.stopped() {
            continue;
        }
        let decision = if stopped() { None } else { allowance(s, items, &p.items, &moment, check, moving, accuracy) };
        let Some((c, certificate)) = decision else {
            if stopped() && !undecided {
                pending(check);
            }
            continue;
        };
        if c.stopped() || (c.status == Status::Unknown && stopped()) {
            if !undecided {
                pending(check);
            }
        } else if c.status == Status::Holds
            && let Answer::Still { check: raw, .. } | Answer::Moving { check: raw } = std::mem::replace(&mut p.answer, Answer::Still { check: c, volume: None })
        {
            done.push(Allowed { pair: k, raw, certificate, at_t: s.motion.map(|_| s.ctx.t) });
        }
    }
    done
}

fn allowance(s: &mut Session, items: &[Item], labels: &[String; 2], moment: &Ctx, check: &Check, moving: bool, accuracy: f64) -> Option<(Check, Option<u128>)> {
    let tol = check.asked.unwrap_or(accuracy);
    let find = |label: &str| items.iter().find(|it| it.label == label);
    let (a, b) = (find(&labels[0])?, find(&labels[1])?);
    let (sa, sb) = (spec_of(s, a), spec_of(s, b));
    if sa.is_none() && sb.is_none() {
        return None;
    }
    let (pa, pb) = (pose_of(s, a, moment)?, pose_of(s, b, moment)?);
    let hint = witness(check);
    let carried = ink::lang::motion::carried(s, a, b);
    let specs = [sa.as_ref(), sb.as_ref()];
    let (asked, certificate) = match &carried {
        Some(c) => {
            let (both, zone, mut terms) = in_carrier(s, c, [a, b], specs, moment, hint, tol)?;
            // Neither side reads the clock, so this is one question for the whole span.
            let key = c.key(s, &mut terms);
            let found = ink::claims::check(s, ink::lang::Claim::Subset(both, zone), None, ClaimOptions { accuracy: Some(tol), ..Default::default() });
            // A point the proof came near is a point of the carrier's frame, not of the world.
            let found = found.map(|c| Check { held: c.held.map(unplaced), ..c });
            (found, Some(Carried::certificate(key, [&a.label, &b.label])))
        }
        // One pose's zone says nothing of a pair that moves outside any shared frame.
        None if moving => return None,
        None => {
            let (both, zone) = in_world(s, [a, b], specs, [pa, pb], moment, hint.map(|h| h.0), tol)?;
            (ink::claims::check(s, ink::lang::Claim::Subset(both, zone), None, ClaimOptions { accuracy: Some(tol), ..Default::default() }), None)
        }
    };
    Some((asked.ok()?, certificate))
}

fn unplaced(h: ink::claims::Held) -> ink::claims::Held {
    match h {
        ink::claims::Held::ToAccuracy { near: Some((d, _)) } => ink::claims::Held::ToAccuracy { near: Some((d, None)) },
        h => h,
    }
}

#[test]
fn stopped_before_fastener_policy_keeps_the_witness_pending() {
    let src = r#"(import "std")
        (body bolt (shape (min (extrude-z (circle-2d 3.5) 0 4) (extrude-z (circle-2d 2) -12 0.5)))
            (attr spec (data family "ISO4762" dimensions (data d 4 p 0.7 dk 7 b 12))))
        (body plate (shape (subtract (move (box 20 20 10) 0 0 -5) (extrude-z (circle-2d 1.65) -11 1))))
        (assembly root (instance plate plate) (instance bolt bolt))"#;
    let doc = ink::load_str(src, "joint.ink", std::path::Path::new(".")).unwrap();
    let ctx = doc.ctx(&[], 0.).unwrap();
    let mut s = Session::new(doc, ctx);
    let items = s.doc.items("root").unwrap();
    let plan = |s: &mut Session| ink::lang::interfere::plan(s, items.clone(), None, None, None).unwrap();
    let first = plan(&mut s);
    let accuracy = first.accuracy;
    let mut pairs = first.run(&mut s, None, &|_| None).unwrap();
    assert!(pairs[0].overlaps());
    exempt_until(&mut s, &items, &mut pairs, accuracy, || true);
    let Answer::Still { check, .. } = &pairs[0].answer else { panic!() };
    let row = ink::lang::answer::check_json(check, &[]);
    assert_eq!(row["note"], PENDING);
    assert!(row["witness"].is_array() && row["depth"].as_f64().unwrap() > 0.);
    let args = Args::parse(&["interfere".into()]);
    let mut out = json!({"ok":true,"stopped":true,"pairs":[row]});
    super::stage::Request::new(&args).reconcile(&args, &mut out);
    assert_eq!(out["verdict"], "incomplete");
    let mut pairs = plan(&mut s).run(&mut s, None, &|_| None).unwrap();
    assert_eq!(exempt(&mut s, &items, &mut pairs, accuracy).len(), 1);
    assert_eq!(pairs[0].status(), Status::Holds);
}
