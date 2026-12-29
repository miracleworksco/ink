//! What would let a refused wire lie. A number is only given that was tried: the wire was changed by it, by itself, and lay.
use super::*;
use ink_route::Bunch;
use loose::{Cut, Loose, Trouble};

/// The changes that were tried and are enough, each by itself, mm.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Mend {
    /// Its two ends farther apart along the way they face, or brought into line: with nothing in its way.
    pub(super) apart: Option<f64>,
    pub(super) in_line: bool,
    /// How much longer it is to be: among all that is in its way.
    pub(super) more: Option<f64>,
    /// As `more`, of a length well past the few tried for that. It is only told: `more` moves the end of a jacket too.
    pub(super) far: Option<f64>,
    /// How long it was tried among all that, where it did not lie either and no length was found that does.
    pub(super) failed: Vec<f64>,
    /// How long it is straight from end to end, and no longer than that: with nothing in its way, or of one that is wedged among
    /// all that is.
    pub(super) taut: Option<f64>,
    /// Both its holds raised off their face, and a lead on the terminal it runs along: among all that is in its way.
    pub(super) lift: Option<f64>,
    pub(super) lead: Option<f64>,
    /// Its end moved out along the way it leaves, off a part right behind it: among all that is in its way.
    pub(super) off: Option<f64>,
}

/// Its free run: the way from lead to lead, how much of that is ahead of its first end, and how much aside.
pub(super) fn run(w: &Loose) -> (V3, f64, f64) {
    let free = |p: Port| add(p.point, scale(p.exit, p.lead));
    let way = sub(free(w.b), free(w.a));
    let along = dot(way, w.a.exit);
    (way, along, (dot(way, way) - along * along).max(0.).sqrt())
}

/// Two ends that face each other: a wire between them is an S of two arcs, or of two quarter turns. How far apart those
/// need them at the least.
pub(super) fn faces(w: &Loose) -> Option<f64> {
    let ((_, _, aside), bend) = (run(w), w.kind.bend);
    (w.stops.is_empty() && dot(w.a.exit, w.b.exit) < -0.99).then(|| if aside < 2. * bend { (aside * (4. * bend - aside)).sqrt() } else { 2. * bend })
}

/// How many changes of one kind are tried among all that is in the way, where one may take seconds.
const AMONG: usize = 3;

/// Whether a longer length is worth a try among all that is in the way, after those that `failed`: past the first few only one
/// well past the last, so that what needs far more is found too.
pub(crate) fn worth(failed: &[f64], length: f64) -> bool {
    failed.len() < AMONG || length >= 1.3 * failed[failed.len() - 1]
}

impl Mend {
    /// How much longer it is told to be.
    pub(super) fn longer(&self) -> Option<f64> {
        self.more.or(self.far)
    }

    /// Whether it says anything of what was tried.
    pub(super) fn tried(&self) -> bool {
        let told = [self.apart, self.longer(), self.taut, self.lift, self.lead, self.off];
        self.in_line || !self.failed.is_empty() || told.iter().any(Option::is_some)
    }
}

#[cfg(test)]
thread_local! {
    static EXPLAINED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Doc {
    /// What would let the wire of `t` lie, kept. A picture is not kept waiting for it: till the model found it, it guesses.
    /// `up`: which way the holds at its ends are raised, where it is between two. `clear`: whether its straight, so changed,
    /// is clear of the parts.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_mended(&mut self, bunch: &Bunch, t: Trouble, up: Option<V3>, around: &[NodeId], ctx: &Ctx, clear: &mut dyn FnMut(&mut Doc, &Loose) -> bool) -> Mend {
        let (Trouble::Short(i, ..) | Trouble::Wedged(i, _) | Trouble::Bend(i, ..) | Trouble::Shape(i, _) | Trouble::Turn(i, _) | Trouble::Faced { wire: i, .. }) = t else {
            return Mend::default();
        };
        #[cfg(test)]
        if !self.may_guess() {
            EXPLAINED.set(EXPLAINED.get() + 1);
        }
        let (key, stop) = (self.route_key("what lets a loose wire lie", &(bunch, up), around, ctx), self.nobody_waits());
        let found = kept_route(crate::code(), key, || {
            if self.may_guess() {
                self.guessed_wires(1);
                return Err(Mend::default());
            }
            let mend = self.route_mend(bunch, (t, i), up, around, ctx, clear);
            if stop() { Err(mend) } else { Ok(mend) }
        });
        found.unwrap_or_else(|mend| mend)
    }

    #[allow(clippy::too_many_arguments)]
    fn route_mend(&mut self, bunch: &Bunch, (t, i): (Trouble, usize), up: Option<V3>, around: &[NodeId], ctx: &Ctx, clear: &mut dyn FnMut(&mut Doc, &Loose) -> bool) -> Mend {
        let mut out = Mend::default();
        let w = &bunch.wires[i];
        let lies = |me: &mut Doc, w: Loose, among: bool| {
            let only = |of: &[usize]| if of.contains(&i) { vec![0] } else { Vec::new() };
            let mut one = Bunch { wires: vec![w], ends: vec![bunch.ends[i]], unsaid: only(&bunch.unsaid), eased: only(&bunch.eased), ties: Vec::new(), ..*bunch };
            let nodes = if among { around } else { &[] };
            if !among {
                one.wires[0].enters.clear();
            }
            let (key, fields, stop) = (me.route_key("loose wires", &one, nodes, ctx), me.route_fields(nodes), me.nobody_waits());
            ahead::kept_rest(key, || Ok::<_, ()>(one.settle(fields, ctx, &stop))).is_ok_and(|laid| laid.is_ok())
        };
        let raised = |up: V3, mm: f64| {
            let mut w = w.clone();
            (w.a.point, w.b.point) = (add(w.a.point, scale(up, mm)), add(w.b.point, scale(up, mm)));
            w
        };
        if let Some(up) = up {
            let heights: Vec<f64> = (1..=24).map(|k| 0.5 * k as f64).filter(|&mm| clear(self, &raised(up, mm))).take(AMONG).collect();
            out.lift = heights.into_iter().find(|&mm| lies(self, raised(up, mm), true));
        }
        if let Trouble::Faced { end, lead: Some(least), .. } = t {
            let by = |lead: f64| {
                let mut w = w.clone();
                let port = if end == 0 { &mut w.a } else { &mut w.b };
                let more = lead - port.lead;
                port.lead = lead;
                let sign = if end == 0 { 1. } else { -1. };
                w.enters.iter_mut().filter(|e| e.1 * sign > 0.).for_each(|e| e.1 += sign * more);
                w
            };
            out.lead = [0., 2., 5.].into_iter().map(|more| least + more).find(|&lead| lies(self, by(lead), true));
        }
        if let Trouble::Faced { end, at, .. } = t {
            let port = if end == 0 { w.a } else { w.b };
            // How far ahead of it what is there begins. (Farther than its own radius is no part it starts against, and to be put
            // past that would be through it.)
            let ahead = dot(sub(at, port.point), port.exit);
            let near = w.kind.radius + bunch.gap + ahead;
            if bunch.ends[i][end] && out.lead.is_none() && ahead < w.kind.radius && near > 0. {
                let by = |mm: f64| {
                    let mut w = w.clone();
                    let port = if end == 0 { &mut w.a } else { &mut w.b };
                    port.point = add(port.point, scale(port.exit, mm));
                    w
                };
                let least = (near * 10. - 1e-6).ceil() / 10.;
                out.off = [0., 0.1].into_iter().map(|more| least + more).find(|&mm| lies(self, by(mm), true));
            }
            return out;
        }
        let (way, along, aside) = run(w);
        let reach = w.a.lead + norm(way) + w.b.lead;
        let to = |long: f64| Loose { length: Cut::To(long), ..w.clone() };
        // (In as few decimals as lie.)
        let straight = |me: &mut Doc, among: bool| [10., 100., 1e3, 1e4].map(|by| (reach * by - 1e-9).ceil() / by).into_iter().find(|&l| lies(me, to(l), among));
        if let Trouble::Wedged(..) = t {
            out.taut = straight(self, true);
        }
        if let Cut::To(has) = w.length
            && out.taut.is_none()
        {
            let most = has.max(reach);
            let first = (has < reach).then_some(((reach - has) * 10. - 1e-9).ceil() / 10.);
            let longer = [1.01, 1.02, 1.03, 1.04, 1.06, 1.08, 1.1, 1.15, 1.2, 1.3, 1.4, 1.5, 1.7, 2., 2.5, 3.].map(|by| (by * most - has).ceil());
            for more in first.into_iter().chain(longer).filter(|&more| more > 0.) {
                if !worth(&out.failed, has + more) || !lies(self, to(has + more), false) {
                    continue;
                }
                if lies(self, to(has + more), true) {
                    *(if out.failed.len() < AMONG { &mut out.more } else { &mut out.far }) = Some(more);
                    out.failed.clear();
                    break;
                }
                out.failed.push(has + more);
            }
        }
        if let Some(least) = faces(w)
            && along < 1.5 * least.max(w.kind.bend)
        {
            let from = (least - along).max(0.05 * w.kind.bend);
            let apart = |mm: f64| Loose { b: Port { point: add(w.b.point, scale(w.a.exit, mm)), ..w.b }, ..w.clone() };
            let steps = [1., 1.1, 1.2, 1.35, 1.5, 1.75, 2., 2.5, 3., 4., 6., 9., 14., 20.].map(|by| (2. * by * from).ceil() / 2.);
            out.apart = steps.into_iter().find(|&mm| lies(self, apart(mm), false));
            let off = sub(way, scale(w.a.exit, along));
            if aside > 1e-6 && along > 0. {
                out.in_line = lies(self, Loose { b: Port { point: sub(w.b.point, off), ..w.b }, ..w.clone() }, false);
            } else if along > 0. && bunch.ends[i] == [true; 2] && out.taut.is_none() {
                out.taut = straight(self, false);
            }
        }
        out
    }
}

/// Each short wire goes to the front in turn. The first is already refused on
/// an order that will be discarded when the next goes to the front.
#[test]
fn only_the_final_order_tries_longer_wires() {
    let src = r#"(import "std")
        (body plug (shape (box-bounds -3 3 -5 5 -4 0)) (port p (at) (pins r s t) (pitch 3) (lead 3)))
        (assembly root (instance a plug (at (rot-y 90))) (instance b plug (at (rot-y -90) (move 60 0 0)))
          (wiring loom (wire r a/p/r b/p/t (fep-wire 24) (length 58))
                       (wire s a/p/s b/p/s (fep-wire 24) (length 57))
                       (wire t a/p/t b/p/r (fep-wire 24) (length 56))))"#;
    EXPLAINED.set(0);
    let doc = Doc::load_str_in(&crate::tests::CORE, src, "wires", std::path::Path::new("."), &[]).unwrap();
    let reports: Vec<_> = doc.asserts.iter().filter(|a| a.name.contains("/laid/")).collect();
    assert_eq!(reports.len(), 3);
    for (wire, extra) in [("r", 2), ("s", 3), ("t", 4)] {
        let report = reports.iter().find(|r| r.name.ends_with(&format!("/laid/{wire}"))).unwrap();
        assert!(report.text.contains(&format!("{extra}.0 mm more than it has")), "{}", report.text);
    }
    assert_eq!(EXPLAINED.get(), 3);
}
