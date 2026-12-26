//! Two-wire mains. Only a marked source identifies neutral. An AC load can work either way even when its terminals are marked.
use crate::flow::{Edge, Flows};
use crate::world::World;
use crate::{How, NOT_SAID, Pin, Wiring, change, fact};
use ink_claims::{Fact, Verdict, Whose, lack};

fn marked(w: &Wiring, l: Pin, n: Pin) -> bool {
    let end = |p| w.name(p).rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
    matches!(end(l).as_str(), "l" | "l1" | "hot" | "line" | "live") && matches!(end(n).as_str(), "n" | "neutral")
}

pub fn check(world: &World, flows: &Flows) -> Vec<Fact> {
    let (w, net) = (world.w, &world.copper);
    let mut out = vec![];
    let mut checked = std::collections::BTreeSet::new();
    'feed: for f in &flows.feeds {
        let (Some(i), [(s, _)]) = (f.load(), f.by.as_slice()) else { continue };
        let (load, source) = (&w.loads[i], world.source(*s));
        let (&[l, n], &[a, b]) = (&source.pins[..], &load.pins[..]) else { continue };
        if !source.ac || !load.ac || world.fights(*s) || net.same(l, n) || source.volts.is_none_or(|v| crate::insulated::is_low(v.1, true)) {
            continue;
        }
        let (hot, back) = if net.same(l, a) && net.same(n, b) {
            (a, b)
        } else if net.same(l, b) && net.same(n, a) {
            (b, a)
        } else {
            continue;
        };
        let name = w.names(&load.pins);
        if !marked(w, l, n) {
            if load.known && !load.either_way && marked(w, a, b) {
                let (x, y) = if hot == a { (l, n) } else { (n, l) };
                let why = format!("{} goes to {} and {} to {}. Which source pin, if either, is neutral?", w.name(x), w.name(a), w.name(y), w.name(b));
                let mut answer = fact("polarity", &name, NOT_SAID, why);
                answer.lacks.push(lack(Whose::Design, "which pin, if either, is neutral on {}", &w.names(&source.pins)));
                out.push(change(answer, "if the supply has a neutral, identify the source pins as L and N and give the AC supply in that order"));
            }
            continue;
        }
        let reversed = load.known && !load.either_way && marked(w, back, hot);
        // A linked pole on line may open with the neutral contact. A parallel return
        // past this contact also means we cannot say it disconnects neutral.
        let single = w.joins.iter().enumerate().find(|(j, c)| {
            if !world.closed[*j] || !net.same(c.a, n) || w.part(c.a) != w.part(c.b) || (c.when.is_empty() && !matches!(c.how, How::Opens { .. })) {
                return false;
            }
            if world.plan.ever.without(&|e| e == Edge::Join(*j), &|_| false).same(back, n) {
                return false;
            }
            // Remove all poles operated together. Only line to this very load matters.
            let stays_live = |opens: &dyn Fn(&crate::Join) -> bool| net.without(&|e| matches!(e, Edge::Join(k) if opens(&w.joins[k])), &|_| false).same(l, hot);
            if matches!(c.how, How::Opens { .. }) {
                let part = w.part(c.a);
                return stays_live(&|other| w.part(other.a) == part && w.part(other.b) == part);
            }
            c.when.iter().any(|cond| stays_live(&|other| other.when.contains(cond)))
        });
        if let Some((_, c)) = single {
            let kind = if matches!(c.how, How::Opens { .. }) { "fuse or breaker" } else { "switch" };
            let why = format!("The {kind} {} opens neutral alone and leaves {} live from {}", w.part(c.a), w.name(hot), w.name(l));
            let edit =
                format!("run neutral directly from {2} to {3} and protect line from {0} to {1}, or use a linked two-pole device", w.name(l), w.name(a), w.name(n), w.name(b));
            out.push(change(fact("polarity", &name, Verdict::No, why), edit));
        } else if reversed {
            let crossed = format!("{} is on neutral {}, and {} is live from {}", w.name(back), w.name(n), w.name(hot), w.name(l));
            let mut answer = fact("polarity", &name, NOT_SAID, format!("{crossed}. May this input take line on N? Check for a single-pole switch or fuse inside it."));
            answer.lacks.push(lack(Whose::Maker, "whether {} accepts line on N", &name));
            out.push(answer);
        }
        for part in &w.rcds {
            let poles: Vec<_> = w.joins.iter().enumerate().filter(|(_, j)| w.part(j.a) == part && w.part(j.b) == part).collect();
            let [(x, _), (y, _)] = poles.as_slice() else { continue };
            // The return pole can be entirely bare. Only line must depend on this device.
            let cut = net.without(&|e| e == Edge::Join(*x) || e == Edge::Join(*y), &|_| false);
            if cut.same(l, hot) {
                continue;
            }
            if cut.same(n, back) {
                out.push(fact("rcd", &name, Verdict::No, format!("line to {} goes through {part}, but {} can return to {} outside it", w.name(hot), w.name(back), w.name(n))));
                continue 'feed;
            } else if let Some(e) = w.earths.iter().filter(|e| cut.same(back, e.pin)).min_by_key(|e| w.part(e.pin) != w.part(back)) {
                out.push(fact("rcd", &name, Verdict::No, format!("neutral {} joins earth {} after {part}", w.name(back), w.name(e.pin))));
                continue 'feed;
            }
        }
        if checked.insert(n) && w.earths.iter().any(|e| net.same(n, e.pin)) {
            out.extend(bond(world, n));
        }
    }
    out
}

/// Look from neutral to the nearest earth once per supply, not from each appliance on the bus.
/// Leave a supply's own bond out of that search, including a second supply on a common neutral.
fn bond(world: &World, n: Pin) -> Option<Fact> {
    let (w, net) = (world.w, &world.copper);
    // Cut the bond itself. Other joins can carry neutral and earth on to a second socket.
    let mut bonds = Vec::new();
    for s in &w.sources {
        let &[_, back] = s.pins.as_slice() else { continue };
        if !s.ac || !net.same(n, back) {
            continue;
        }
        let own = net.without(&|_| false, &|p| w.part(p) != w.part(back));
        for e in &w.earths {
            if let Some(edge) = own.way(back, e.pin).and_then(|path| path.last().copied()) {
                bonds.push(edge);
            }
        }
    }
    let outside = net.without(&|edge| bonds.contains(&edge), &|_| false);
    let (pin, path) = w.earths.iter().filter(|e| e.pin != n).filter_map(|e| Some((e.pin, outside.way(n, e.pin)?))).min_by_key(|(_, path)| path.len())?;
    let off_source = |p| w.part(p) != w.part(n);
    if !off_source(pin) && outside.without(&|_| false, &off_source).same(n, pin) {
        return None;
    }
    let own = net.without(&|_| false, &off_source);
    let other = w.earths.iter().map(|e| e.pin).find(|&p| p != n && own.same(n, p) && outside.same(n, p));
    let (v, why) = if let Some(p) = other {
        (Verdict::No, format!("{} and {} are already bonded at the supply", w.name(n), w.name(p)))
    } else if w.earths.iter().any(|e| e.pin != n && own.same(n, e.pin)) && !w.earths.iter().any(|e| e.origin && outside.same(n, e.pin)) {
        // A frame on neutral alone is a power fault. A separate earth origin still needs checking.
        return None;
    } else {
        (NOT_SAID, format!("Is this the only neutral bond for {}?", w.name(n)))
    };
    let via = match path.last()? {
        Edge::Join(j) => w.join_name(*j),
        Edge::Core(i) => format!("wire {}", w.core_name(*i)),
        Edge::Source(..) => return None,
    };
    let mut answer = fact("neutral", w.name(n), v, format!("neutral {} reaches earth {} through {via}. {why}", w.name(n), w.name(pin)));
    if v == NOT_SAID {
        answer.lacks.push(lack(Whose::Design, "whether this is the only neutral bond for {}", w.name(n)));
    }
    Some(answer)
}
