//! Loose wires that settle together, as they are asked for: which part each end's terminal is, and, for a wire that says
//! no spare, how tight it comes to rest.
use super::loose::{Cut, Loose, Settled, StopAsked, Tie, Trouble, settle};
use super::*;

/// How much farther apart than touching wires stand in a hold: pressed ones find no rest beside it.
const OPEN: f64 = 1.025;
/// And no less than this, mm: a layer of 21 wires in a frame settled in 8 s with it, and not in 60 s without.
const AIR: f64 = 0.05;
/// How much longer than its way a wire is between two holds, mm, where nothing is said: the least it comes to rest in.
/// A builder pulls it through, and the slack goes to its ends. One mm in 55 already sags 4.5.
pub const DRAWN: [f64; 7] = [0.02, 0.1, 0.3, 1., 2., 4., 8.];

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
    pub ties: Vec<Tie>,
    /// How many of the obstacles, the first, are parts: what an end can be the terminal of.
    pub parts: usize,
    pub down: V3,
    pub gap: f64,
}

impl Bunch {
    /// Let them go among these obstacles, in their own order, as `enters` counts them, until they rest or `stop` says so.
    pub fn settle(&self, fields: Vec<Arc<Tape>>, ctx: &Ctx, stop: StopAsked) -> Result<Settled, Trouble> {
        let mut wires = self.wires.clone();
        for (l, ends) in wires.iter_mut().zip(&self.ends) {
            touching(l, *ends, &fields[..self.parts], ctx);
        }
        let router = Router { fields, ctx: ctx.clone(), radius: 0.0, gap: self.gap, bend: 0.0, by_solid: true };
        let mut settled = settle(&router, &wires, &self.ties, self.down, self.gap, stop);
        for more in &DRAWN[1..] {
            if settled.is_ok() || self.unsaid.is_empty() || matches!(settled, Err(Trouble::Stopped)) {
                break;
            }
            self.unsaid.iter().for_each(|&k| wires[k].length = Cut::Drawn(*more));
            settled = settle(&router, &wires, &self.ties, self.down, self.gap, stop);
        }
        settled
    }
}

/// How near a terminal's own point a part has to be for the terminal to be that part's, mm.
const ON: f64 = 0.05;

/// Whether a point is in or on a part: a point of the part is found this near it. Only where the part is counts, so
/// neither the scale of its field nor any clearance asked makes another part the terminal's.
fn is_on(part: &Tape, ctx: &Ctx, p: V3) -> bool {
    let steps = || [0.0, -1.0, 1.0].into_iter();
    let near = steps().flat_map(|x| steps().flat_map(move |y| steps().map(move |z| [x, y, z])));
    near.map(|d| add(p, scale(d, ON / norm(d).max(1.0)))).any(|q| eval::eval_point(part, ctx, q) <= 0.0)
}

/// The part a wire's own end is on is its terminal: it may touch it, for as long as it is held straight. So may what
/// `out-of` names. What a hold grips of it is no end, and stands clear (`route_stands`).
fn touching(l: &mut Loose, ends: [bool; 2], parts: &[Arc<Tape>], ctx: &Ctx) {
    for (at, sign, _) in [(l.a, 1.0, ends[0]), (l.b, -1.0, ends[1])].into_iter().filter(|e| e.2) {
        for (n, part) in parts.iter().enumerate() {
            let said = l.enters.iter().any(|&(m, mm)| m == n && mm * sign > 0.0);
            if !said && is_on(part, ctx, at.point) {
                l.enters.push((n, sign * (at.lead + 1.5 * l.kind.radius)));
            }
        }
    }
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
        let bunch = Bunch { wires: (0..4).map(wire).collect(), ends: vec![[true; 2]; 4], unsaid: vec![], ties, parts: 1, down: [0., 0., -1.], gap: 0.1 };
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
}
