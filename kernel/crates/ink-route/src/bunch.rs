//! Loose wires that settle together, as they are asked for: which part each end's terminal is, and, for a wire that says
//! no spare, how tight it comes to rest.
use super::loose::{Cut, Loose, Refusal, Settled, StopAsked, Tie, Trouble, in_line, settle};
use super::*;

/// How much farther apart than touching wires stand in a hold: pressed ones find no rest beside it.
const OPEN: f64 = 1.025;
/// And no less than this, mm: a layer of 21 wires in a frame settled in 8 s with it, and not in 60 s without.
const AIR: f64 = 0.05;
/// How much longer than its way a wire is between two holds, mm, where nothing is said: the least it comes to rest in.
/// A builder pulls it through, and the slack goes to its ends. One mm in 55 already sags 4.5.
pub const DRAWN: [f64; 7] = [0.02, 0.1, 0.3, 1., 2., 4., 8.];

/// How much spare a wire has from its own end to its first hold, mm, where nothing is said: the least it comes to rest
/// with. 4 mm is a neat one; one that turns on its way takes more.
pub const EASED: [f64; 5] = [4., 8., 16., 32., 64.];

/// The way of a wire from port to port between its leads.
fn way(a: Port, b: Port) -> V3 {
    let [a, b] = [a, b].map(|p| add(p.point, scale(p.exit, p.lead)));
    sub(b, a)
}

/// A wire drawn straight: as long as it is from end to end where those are in line, else as tight as it comes to rest.
pub fn straight(a: Port, b: Port) -> Cut {
    if in_line(a, b) { Cut::To(a.lead + norm(way(a, b)) + b.lead) } else { Cut::Drawn(DRAWN[0]) }
}

/// The spare to begin with from an end of a wire's own: the least of those, or none where its way is too short to bow by
/// that within its bend. Clamped at both ends `s` longer than its way `l`, it bows in one whole wave, which bends to
/// l^2 / (4 pi sqrt(s l)) at the tightest.
pub fn neat(a: Port, b: Port, bend: f64) -> Cut {
    let most = norm(way(a, b)).powi(3) / (4. * std::f64::consts::PI * bend).powi(2);
    if most >= EASED[0] { Cut::Spare(EASED[0]) } else { straight(a, b) }
}

/// The room a wire of this radius has round its middle where something holds it.
pub fn stands(radius: f64) -> f64 {
    (OPEN * radius).max(radius + 0.5 * AIR)
}

/// All that is asked of them but what is in their way.
#[derive(Clone, Debug)]
pub struct Bunch {
    pub wires: Vec<Loose>,
    /// Which ends of each are its own, and not in a hold.
    pub ends: Vec<[bool; 2]>,
    /// Those that say no spare, by their place in the list: drawn as tight as they come to rest.
    pub unsaid: Vec<usize>,
    /// Those that say no spare from an end of their own: with as little as they come to rest with. One that is `unsaid`
    /// too, from an end on nothing, takes this much where it finds no rest drawn.
    pub eased: Vec<usize>,
    pub ties: Vec<Tie>,
    pub down: V3,
    pub gap: f64,
}

impl Bunch {
    /// Let them go among these obstacles, in their own order, as `enters` counts them, until they rest or `stop` says so.
    /// By then only part may have been tried: that is no rest, and no refusal.
    pub fn settle(&self, fields: Vec<Arc<Tape>>, ctx: &Ctx, stop: StopAsked) -> Result<Settled, Refusal> {
        let settled = self.rest(fields, ctx, stop);
        if stop() { Err(Trouble::Stopped.into()) } else { settled }
    }

    fn rest(&self, fields: Vec<Arc<Tape>>, ctx: &Ctx, stop: StopAsked) -> Result<Settled, Refusal> {
        let wires = &self.wires;
        let router = Router { fields, ctx: ctx.clone(), radius: 0.0, gap: self.gap, bend: 0.0, by_solid: true };
        if let Some(no) = ruled::ruled_out(&router, wires) {
            return Err(no.into());
        }
        // One that can lie straight by itself does, whatever the others need: only where nothing settles so is it bent.
        let can = |k: &usize| {
            let alone = |wire: &Loose| settle(&router, std::slice::from_ref(wire), &[], self.down, self.gap, stop, 1, |_, _| {}, |_| false, false).is_ok();
            matches!(wires[*k].length, Cut::To(_)) && wires.len() > 1 && !self.ties.iter().any(|t| t.wires.contains(k)) && alone(&wires[*k])
        };
        let straight: Vec<usize> = self.unsaid.iter().chain(&self.eased).filter(|k| can(k)).copied().collect();
        let settled = self.tried(&router, wires, &straight, stop);
        if straight.is_empty() || !settled.as_ref().is_err_and(|no| !matches!(no.trouble, Trouble::Stopped)) {
            return settled;
        }
        self.tried(&router, wires, &[], stop).or(settled)
    }

    /// Settles them with one spare after another where none is said, but for those that are to stay `straight`.
    fn tried(&self, router: &Router, wires: &[Loose], straight: &[usize], stop: StopAsked) -> Result<Settled, Refusal> {
        let drawn = |k: &usize| self.unsaid.contains(k);
        let eased = |k: &usize| if drawn(k) { &EASED[2..] } else { &EASED[..] };
        // (One with less than the least of those tries that first.)
        let first = |k: &usize| if drawn(k) { DRAWN.len() } else { !matches!(self.wires[*k].length, Cut::Spare(_)) as usize };
        let tried = |k: &usize| first(k) + if self.eased.contains(k) { eased(k).len() } else { 0 };
        let open: Vec<usize> = self.unsaid.iter().chain(self.eased.iter().filter(|k| !drawn(k))).filter(|k| !straight.contains(k)).copied().collect();
        let rounds = open.iter().map(tried).max().unwrap_or(1);
        let more = |round: usize, wires: &mut [Loose]| {
            for k in &open {
                let round = round.min(tried(k) - 1);
                wires[*k].length = round.checked_sub(first(k)).map_or_else(|| Cut::Drawn(DRAWN[round]), |n| Cut::Spare(eased(k)[n]));
            }
        };
        let between_holds = self.unsaid.iter().any(|k| !self.eased.contains(k));
        settle(router, wires, &self.ties, self.down, self.gap, stop, rounds, more, |k| open.contains(&k), between_holds)
    }
}

/// How near a terminal's own point a part has to be for the terminal to be that part's, mm.
pub const ON: f64 = 0.05;

/// Whether a point is in or on a part: a point of the part is found this near it. Only where the part is counts, so
/// neither the scale of its field nor any clearance asked makes another part the terminal's.
pub fn is_on(part: &Tape, ctx: &Ctx, p: V3) -> bool {
    let steps = || [0.0, -1.0, 1.0].into_iter();
    let near = steps().flat_map(|x| steps().flat_map(move |y| steps().map(move |z| [x, y, z])));
    near.map(|d| add(p, scale(d, ON / norm(d).max(1.0)))).any(|q| eval::eval_point(part, ctx, q) <= 0.0)
}

/// How far past where it is held straight a wire may touch what its end is in: one that fills its hole is not clear of the rim
/// at once.
pub fn rim(radius: f64) -> f64 {
    1.5 * radius
}

/// How far past its straight a moving wire's own socket is cut away for the proof of it, where the two may touch: a few of
/// the smallest cells that looks at. An exit flush with a face drawn any other way than by one cut is not shown clear of it.
/// Whether the wire and the socket as they are overlap is asked on its own.
pub fn mouth(radius: f64) -> f64 {
    radius / 16.0
}

#[cfg(test)]
mod tests {
    use super::super::loose::{Kind, Stop};
    use super::super::moving::{Drive, End};
    use super::*;

    /// What is kept is another machine's to find: the same to the bit on one thread and on many.
    #[test]
    fn threads_change_no_answer() {
        let mut g = Graph::new();
        let u = g.var(Var::T);
        let [x, z] = [Var::X, Var::Z].map(|v| g.var(v));
        // A post of 12 mm across the wires' way, 5 mm under them.
        let (six, forty) = (g.constant(6.), g.constant(40.));
        let (along, top) = (g.sub(x, forty), g.constant(-5.));
        let (along, up) = (g.un(UnOp::Abs, along), g.sub(z, top));
        let post = g.sub(along, six);
        let post = g.max(post, up);
        let post = Arc::new(Tape::new(&g, post));
        let fields = || vec![post.clone()];
        let port = |x: f64, y: f64, way: f64| Port { point: [x, y, 0.], exit: [way, 0., 0.], lead: 4., row: [0., 1., 0.] };
        let kind = Kind { radius: 0.63, bend: 3.8, ei: 238., weight: 3.97 };
        let wire = |i: usize| Loose {
            a: port(-4., 2. * i as f64, 1.),
            b: port(84., 2. * (3 - i) as f64, -1.),
            kind,
            length: Cut::Spare(6.),
            stops: vec![Stop::Via([20., 2. * i as f64, 3.])],
            enters: vec![],
        };
        let ties = vec![Tie { wires: vec![0, 1], at: Err(20.), wide: 2.5 }];
        let bunch = Bunch { wires: (0..4).map(wire).collect(), ends: vec![[true; 2]; 4], unsaid: vec![], eased: vec![], ties, down: [0., 0., -1.], gap: 0.1 };
        // And a loom whose far end moves 30 mm.
        let still = |g: &mut Graph, v: V3| v.map(|x| g.constant(x));
        let home = [still(&mut g, [0.; 3]), still(&mut g, [1., 0., 0.]), still(&mut g, [0., 1., 0.])];
        let mut there = [still(&mut g, [60., 0., 0.]), still(&mut g, [-1., 0., 0.]), home[2]];
        there[0][0] = g.add(there[0][0], u);
        let ends = [home, there].map(|n| End::new(&g, n, 4.));
        let cable = Cable { radius: 0.6, gap: 0.3, bend: 8., count: 3, pitch: 2., bias: [0., 0., 1.], length: Some(110.) };
        let drive = Drive { var: Var::T, lo: 0., hi: 30., at: 0., tol: (0., 0.) };
        let ctx = Ctx::new(0., vec![]);
        let on = |threads: usize| {
            rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
                let settled = bunch.settle(fields(), &ctx, &|| false).unwrap_or_else(|e| panic!("{e:?}"));
                let followed = cable.follow(&drive, [&ends[0], &ends[1]], fields(), &ctx).unwrap_or_else(|e| panic!("{e:?}"));
                format!("{:?} {:?} {followed:?}", settled.paths, settled.ties)
            })
        };
        let one = on(1);
        assert!([2, 5, 16].iter().all(|&n| on(n) == one));
    }

    /// One that lies straight by itself, across another, is first refused straight and then laid bent: stopped anywhere on
    /// the way there, it is not refused.
    #[test]
    fn stopped_part_way_they_are_neither_laid_nor_refused() {
        let kind = Kind { radius: 0.63, bend: 3.8, ei: 238., weight: 3.97 };
        let port = |point: V3, exit: V3| Port { point, exit, lead: 4., row: [0., 0., 1.] };
        let wire = |a: Port, b: Port| Loose { a, b, kind, length: Cut::To(80.), stops: vec![], enters: vec![] };
        let along = wire(port([0.; 3], [1., 0., 0.]), port([80., 0., 0.], [-1., 0., 0.]));
        let across = wire(port([40., -40., 0.], [0., 1., 0.]), port([40., 40., 0.], [0., -1., 0.]));
        let bunch = Bunch { wires: vec![along, across], ends: vec![[true; 2]; 2], unsaid: vec![0], eased: vec![], ties: vec![], down: [0., 0., -1.], gap: 0.1 };
        let ctx = Ctx::new(0., vec![]);
        // After it was asked this many times.
        let stopped = |after: usize| {
            let asked = std::sync::atomic::AtomicUsize::new(0);
            let settled = bunch.settle(vec![], &ctx, &|| asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= after);
            (settled.map(|s| format!("{:?}", s.paths)).map_err(|no| no.trouble), asked.into_inner())
        };
        let (laid, asks) = stopped(usize::MAX);
        let laid = laid.unwrap_or_else(|no| panic!("{no:?}"));
        let mut after = 0;
        while after < asks {
            match stopped(after).0 {
                Err(Trouble::Stopped) => {}
                Err(no) => panic!("stopped after {after} of {asks}: {no:?}"),
                Ok(other) => assert_eq!(other, laid),
            }
            after += 1 + after / 8;
        }
    }
}
