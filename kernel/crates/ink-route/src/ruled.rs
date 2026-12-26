//! What a wire of its make is not laid for, whatever way is tried: found in milliseconds, before one is. All here says
//! that there is no rest, by what every finished wire is held to (`Loom::faults`); what is not ruled out may still find none.
use super::loose::{Cut, Kind, Loose, Stop, Trouble, across, surfaces};
use super::*;

/// Where a wire goes, ahead of an end of it: it is straight along its lead, and goes on ahead by a bend's radius at least
/// before it can have turned aside. So it passes each plane square to its lead that is nearer than that, no farther off its
/// line than one turn of its tightest bend takes it: each such plane, as how far ahead it is and how far aside that is.
fn ahead(port: Port, Kind { radius, bend, .. }: Kind, long: f64) -> Option<Vec<(f64, f64)>> {
    let step = 0.25 * radius;
    let lead = (0..=(port.lead / step) as usize).map(|k| (k as f64 * step, 0.));
    let turn = (1..=(0.98 * bend / step) as usize).map(|k| k as f64 * step).map(|d| (port.lead + d, bend - ((bend - d) * (bend + d)).sqrt()));
    // A bend can be much longer than the wire. Only sample up to the other
    // end, and leave the decision to the full lay if even that is too much.
    let limit = loose::POINTS as usize;
    let planes: Vec<_> = lead.chain(turn).take_while(|(d, _)| *d < long).take(limit + 1).collect();
    (planes.len() <= limit).then_some(planes)
}

/// The first part that stops a wire before an end of it: there is material within its reach all over where it has to pass.
fn faced(router: &Router, w: &Loose, end: usize) -> Option<(usize, V3)> {
    let Kind { radius, bend, .. } = w.kind;
    let reach = radius + router.gap;
    let port = [w.a, w.b][end];
    let long = norm(sub(w.b.point, w.a.point));
    let planes = ahead(port, w.kind, long)?;
    let on = |d: f64| add(port.point, scale(port.exit, d));
    // (By then it is as long as the turn there at most.)
    let by = |d: f64| if d <= port.lead { d } else { port.lead + bend * libm::asin((d - port.lead) / bend) };
    let counts = |k: usize, d: f64| {
        let socket = w.socket(k);
        d > socket[end] && by(d) < long - socket[1 - end]
    };
    let mut slots = Vec::new();
    let about = Piece { a: port.point, b: on(planes.last()?.0), arc: None }.bounds(reach + bend);
    let near: Vec<usize> = (0..router.fields.len()).filter(|&k| !(eval::eval_interval_plain_in(&router.fields[k], &router.ctx, about, None, &mut slots).lo > 0.)).collect();
    // Material within `reach` of these points, by each, and how far off.
    let met = |k: usize, points: &[V3], reach: f64| -> Vec<Option<(V3, f64)>> {
        let field = &router.fields[k];
        let seen = surfaces(field, &router.ctx, points, reach, radius).0;
        let by = |(p, face): (&V3, Option<(V3, f64)>)| {
            let (n, c) = face?;
            let d = dot(n, *p) - c;
            let by = sub(*p, scale(n, d));
            // (Material, and not only a field that reads 0.)
            (d < reach && eval_point(field, &router.ctx, sub(by, scale(n, 0.05 * radius))) < 0.).then_some((by, d))
        };
        points.iter().zip(seen).map(by).collect()
    };
    let [u, v] = across(port.exit);
    // Its own line first, which is clear all along but where something is the matter.
    let line: Vec<V3> = planes.iter().map(|p| on(p.0)).collect();
    let mut first: Vec<Option<(usize, V3, f64)>> = vec![None; planes.len()];
    for &k in &near {
        for ((f, by), (d, _)) in first.iter_mut().zip(met(k, &line, reach - 1e-3 * radius)).zip(&planes) {
            if let Some((by, off)) = by.filter(|m| counts(k, *d) && f.is_none_or(|f| m.1 < f.2)) {
                *f = Some((k, by, off));
            }
        }
    }
    planes.iter().zip(first).find_map(|(&(d, aside), first)| {
        let (k, by, off) = first?;
        if !aside.is_finite() {
            return None;
        }
        let first = (k, by);
        // As near to one piece of it, as far aside as the wire may be; or all over. (Within a part its field may say it is
        // deeper than it is: no more is taken from that than that there is material.)
        if off.max(0.) + aside < reach - 1e-3 * radius {
            return Some(first);
        }
        // Points so near each other that what is within reach of them all, less that, is in reach of all between.
        let step = (0.35 * aside).clamp(0.1 * radius, 0.5 * radius);
        let between = 0.5 * std::f64::consts::SQRT_2 * step;
        let far = (aside / step).ceil() as i32;
        if (2. * far as f64 + 1.).powi(2) > loose::POINTS {
            return None;
        }
        let spots = (-far..=far).flat_map(|i| (-far..=far).map(move |j| [i as f64 * step, j as f64 * step])).filter(|[x, y]| libm::hypot(*x, *y) <= aside + between);
        let mut open: Vec<V3> = spots.map(|[x, y]| add(on(d), add(scale(u, x), scale(v, y)))).collect();
        for &k in near.iter().filter(|&&k| counts(k, d)) {
            let met = met(k, &open, reach - between - 1e-3 * radius);
            open = open.into_iter().zip(met).filter(|(_, by)| by.is_none()).map(|(p, _)| p).collect();
            if open.is_empty() {
                return Some(first);
            }
        }
        None
    })
}

/// The lead that takes this end clear of the part it stands on, to half a mm: past there its line is clear of it as far on
/// as it may take to turn. None where that part stands across it.
fn cleared(router: &Router, w: &Loose, end: usize, part: usize) -> Option<f64> {
    if w.socket(part)[end] == 0. {
        return None;
    }
    let (port, field) = ([w.a, w.b][end], &router.fields[part]);
    let reach = w.kind.radius + router.gap;
    let most = norm(sub(w.b.point, w.a.point)) - [w.b, w.a][end].lead;
    let on = |d: f64| add(port.point, scale(port.exit, d));
    // (Along the part, and never through it.)
    let open = |l: &f64| eval_point(field, &router.ctx, on(*l)) >= 0.;
    (1..=100).map(|k| (2. * port.lead).ceil() * 0.5 + 0.5 * k as f64).take_while(|l| *l < most && open(l)).find(|&lead| {
        let past: Vec<V3> = (0..=16).map(|k| on(lead + w.kind.bend * k as f64 / 16.)).collect();
        surfaces(field, &router.ctx, &past, reach, w.kind.radius).0.iter().zip(&past).all(|(face, p)| face.is_none_or(|(n, c)| dot(n, *p) - c >= reach))
    })
}

/// Whether any curve this long that never bends tighter than the wire may goes from the way it leaves one lead to the
/// way it comes into the other. Along any direction it goes no farther than one that turns to it as soon as it may and
/// away from it as late: farther than that is out of reach, and so is an end that lies too near for so much wire.
pub(super) fn turns(w: &Loose, length: f64) -> bool {
    let [from, to] = w.ends();
    // (One as long as it is far is straight, and judged as that.)
    let straight = length - w.a.lead - w.b.lead <= norm(sub(to, from)) + 1e-9 * length;
    straight || w.stops.iter().any(|s| matches!(s, Stop::Clip(..))) || bends(w, length)
}

/// The same of one that goes through no clip, as long as its ends are apart or longer. (It gives way by a thousandth of the radius.)
fn bends(w: &Loose, length: f64) -> bool {
    let free = (length - w.a.lead - w.b.lead).max(0.);
    let [from, to] = w.ends();
    let (way, out, into, r) = (sub(to, from), w.a.exit, scale(w.b.exit, -1.), w.kind.bend);
    let most = |d: V3| {
        let [a, b] = [out, into].map(|e| libm::acos(dot(e, d).clamp(-1., 1.)));
        if (a + b) * r <= free {
            return r * (libm::sin(a) + libm::sin(b)) + free - (a + b) * r;
        }
        let half = (0.5 * ((a - b) * r + free)).clamp(0., free);
        r * (libm::sin(a) - libm::sin(a - half / r) + libm::sin(b) - libm::sin(b - (free - half) / r))
    };
    // Spread evenly, and those the ends themselves give.
    let golden = std::f64::consts::PI * (3. - 5f64.sqrt());
    let spread = (0..400).map(|k| {
        let z = 1. - (2 * k + 1) as f64 / 400.;
        let (s, c) = libm::sincos(golden * k as f64);
        let flat = (1. - z * z).sqrt();
        [flat * c, flat * s, z]
    });
    let straight = direction(way).unwrap_or(out);
    let square = direction(sub(straight, scale(out, dot(straight, out)))).unwrap_or(w.a.row);
    // (Where the ends face each other, `square` is rounding and may point along `out`: so each is made 1 long, or it would prove too much.)
    let round = (0..48).map(|k| libm::sincos(k as f64 * std::f64::consts::PI / 24.)).filter_map(|(s, c)| direction(add(scale(out, c), scale(square, s))));
    spread.chain(round).chain([straight, into, scale(into, -1.)]).all(|d| dot(way, d) <= most(d) + 1e-3 * w.kind.radius)
}

/// The proof that no wire as long as it may be lies between its two ends, wherever everything else is. Only `never` and
/// `too_short` make one, and what they compare gives way against the proof, never for it: all else that a wire is refused for was read at points, looked for, or is more than is settled here.
#[derive(Clone, Copy, Debug)]
pub struct Never(());

/// Leads that reach farther than what they lead to, two that overlap among them, are not gone straight for in full: they count for nothing.
fn within([a, b]: [f64; 2], far: f64) -> [f64; 2] {
    if a + b > far { [0.; 2] } else { [a, b] }
}

/// That proof for a wire of just this length: it is too short, or no curve that long keeps within its bend.
pub fn never(a: Port, b: Port, bend: f64, long: f64) -> Option<Never> {
    let leads = within([a.lead, b.lead], norm(sub(b.point, a.point)));
    let (a, b) = (Port { lead: leads[0], ..a }, Port { lead: leads[1], ..b });
    // (`bends` gives way by a share of the radius, for its rounding.)
    let wire = Loose { a, b, kind: Kind { radius: 0.01 * bend, bend, ei: 0., weight: 0. }, length: Cut::To(long), stops: vec![], enters: vec![] };
    too_short(a, &[], b, 0., long).or_else(|| (!bends(&wire, long)).then_some(Never(())))
}

/// That proof for a wire that is this long at most: the least way through what is fixed is longer. It goes through these points, each
/// with how much of it at least lies before that and after the one before, or its end; `rest` of it at least lies after the last.
pub fn too_short(a: Port, through: &[(V3, f64)], b: Port, rest: f64, long: f64) -> Option<Never> {
    let mut least = 0.;
    let ways = through.iter().map(|&(p, cut)| (p, 0., [0.; 3], cut)).chain([(b.point, b.lead, b.exit, rest)]);
    let (mut from, mut lead, mut exit) = (a.point, a.lead, a.exit);
    for (to, its, out, cut) in ways {
        let [near, last] = within([lead, its], norm(sub(to, from)));
        let way = sub(add(to, scale(out, last)), add(from, scale(exit, near)));
        least += (near + norm(way) + last).max(cut);
        (from, lead, exit) = (to, 0., [0.; 3]);
    }
    (long < least * (1. - 1e-9)).then_some(Never(()))
}

/// Why one of them cannot lie as asked, whatever is tried.
pub(super) fn ruled_out(router: &Router, wires: &[Loose]) -> Option<Trouble> {
    wires.iter().enumerate().find_map(|(i, w)| {
        if let Cut::To(l) = w.length {
            let need = w.a.lead + norm(sub(w.ends()[1], w.ends()[0])) + w.b.lead;
            // (To the last digits: one just as long as its ends are apart is straight.)
            if l < need * (1. - 1e-9) {
                return Some(Trouble::Short(i, need, l));
            }
        }
        (0..2).find_map(|end| {
            let (part, at) = faced(router, w, end)?;
            Some(Trouble::Faced { wire: i, end, at, part, lead: cleared(router, w, end, part) })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(aside: f64, along: f64, bend: f64) -> Loose {
        let port = |point, exit| Port { point, exit, lead: 0., row: [0., 1., 0.] };
        Loose {
            a: port([0.; 3], [1., 0., 0.]),
            b: port([along, 0., aside], [-1., 0., 0.]),
            kind: Kind { radius: 1., bend, ei: 100., weight: 10. },
            length: Cut::Drawn(0.),
            stops: vec![],
            enters: vec![],
        }
    }

    #[test]
    fn a_bend_longer_than_the_wire_is_sampled_only_up_to_its_end() {
        let mut w = wire(0., 35., 1e25);
        w.kind.radius = 0.5;
        let planes = ahead(w.a, w.kind, 35.).unwrap();
        assert_eq!(planes.len(), 280);
        assert_eq!(planes.last().unwrap().0, 34.875);
        w.kind.radius = 1e-235;
        assert!(ahead(w.a, w.kind, 35.).is_none());
    }

    /// A wall nearer than a bend's radius stops a wire that heads for it, and one a little farther off does not; nor does
    /// one that ends beside its way, or that it only grazes as it turns.
    #[test]
    fn a_wall_too_near_ahead_is_ruled_out() {
        let block = |lo: V3, hi: V3| {
            let mut g = Graph::new();
            let sides: Vec<NodeId> = (0..3)
                .flat_map(|i| {
                    let v = g.var([Var::X, Var::Y, Var::Z][i]);
                    let (l, h) = (g.constant(lo[i]), g.constant(hi[i]));
                    [g.sub(l, v), g.sub(v, h)]
                })
                .collect();
            let node = sides[1..].iter().fold(sides[0], |m, &s| g.max(m, s));
            let router = Router { fields: vec![Arc::new(Tape::new(&g, node))], ctx: Ctx::new(0., vec![]), radius: 0., gap: 0., bend: 0., by_solid: true };
            faced(&router, &wire(40., 5., 12.), 0)
        };
        // The wire is 1 mm round, so its middle has 1 mm less than the wall is off.
        let (part, at) = block([11., -50., -50.], [20., 50., 50.]).expect("it cannot turn in 10 mm");
        assert!(part == 0 && (at[0] - 11.).abs() < 0.01, "{at:?}");
        assert!(block([13.5, -50., -50.], [20., 50., 50.]).is_none());
        assert!(block([6., -50., 3.], [20., 50., 50.]).is_none());
        assert!(block([6., -0.3, -0.3], [7., 0.3, 0.3]).is_none());
        // A ledge it runs along, half in it, from 1 mm on; and one it has 20 mm to rise from.
        assert!(block([1., -50., -9.], [20., 50., -0.5]).is_some());
        assert!(block([10., -50., -9.], [20., 50., -0.5]).is_none());
    }

    /// A plate with a round notch, as `r² - y² - z²` cuts it: just inside the notch's edge that field reads thirty times as
    /// deep as the edge is off. A wire that turns down through the notch lies, and that depth does not rule it out.
    #[test]
    fn a_field_that_reads_too_deep_rules_nothing_out() {
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let [near, far, r, low] = [20.291, 28.247, 18., -18.108].map(|c| g.constant(c));
        let (rr, yy) = (g.mul(r, r), g.mul(y, y));
        let dz = g.sub(z, low);
        let zz = g.mul(dz, dz);
        let notch = [yy, zz].into_iter().fold(rr, |n, q| g.sub(n, q));
        let node = [g.sub(near, x), g.sub(x, far)].into_iter().fold(notch, |m, s| g.max(m, s));
        let router = Router { fields: vec![Arc::new(Tape::new(&g, node))], ctx: Ctx::new(0., vec![]), radius: 0., gap: 0., bend: 0., by_solid: true };
        let w = Loose {
            a: Port { point: [0.; 3], exit: [1., 0., 0.], lead: 0., row: [0., 1., 0.] },
            b: Port { point: [43.4404, 0., -60.9634], exit: [0., 0., 1.], lead: 6.1457, row: [0., 1., 0.] },
            kind: Kind { radius: 4.5, bend: 40., ei: 60000., weight: 130. },
            length: Cut::To(85.9693),
            stops: vec![],
            enters: vec![],
        };
        assert_eq!(faced(&router, &w, 0), None);
        assert!(super::super::loose::settle(&router, &[w], &[], [0., 0., -1.], 0., &|| false, 1, |_, _| (), |_| false, false).is_ok());
    }

    /// An S of two arcs is the least that takes a wire aside, and a wire a little shorter, or ends a little nearer, are
    /// ruled out where that is.
    #[test]
    fn what_no_bend_reaches_is_ruled_out() {
        let (bend, aside) = (12., 12.);
        let turn = libm::acos(1. - aside / (2. * bend));
        let (along, long) = (2. * bend * libm::sin(turn), 2. * bend * turn);
        assert!(turns(&wire(aside, along, bend), long + 1e-3));
        assert!(!turns(&wire(aside, along, bend), long - 0.02));
        assert!(!turns(&wire(aside, along - 0.1, bend), long));
        // A gap too short for that, and 8 mm of slack in it: the slack only makes it worse. With enough to go right round, it may.
        assert!(!turns(&wire(aside, 16., bend), 28.));
        assert!(turns(&wire(aside, 16., bend), 90.));
    }

    /// Two ends that face each other, however the pair is turned: rounding leaves their way a hair off the line between them.
    #[test]
    fn ends_that_face_each_other_are_not_ruled_out() {
        for deg in 0..360 {
            let (s, c) = libm::sincos(f64::from(deg).to_radians());
            let mut w = wire(0., 100., 3.78);
            (w.a.exit, w.b.point, w.b.exit) = ([c, s, 0.], [100. * c, 100. * s, 0.], [-c, -s, 0.]);
            assert!([106., 130., 400.].iter().all(|l| turns(&w, *l)), "at {deg}");
        }
    }
}
