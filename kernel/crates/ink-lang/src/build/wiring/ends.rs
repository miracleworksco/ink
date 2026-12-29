//! What a wire ends on: the one body its port is of, and how far from that it ends, in mm.
use super::*;
use ink_core::eval::eval_interval;
use ink_core::interval::{I, add_o, mul_o};
use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, HashSet};

/// How fine a wire's end is told from what it is on, mm.
const FINE: f64 = 0.005;

/// How far the wall of a hole may be from a wire that ends in it, mm: in the catalog that is 2.9 at most, a contactor's well with
/// a thin wire in it, whose clamp is not drawn.
const ROOM: f64 = 3.0;

/// How near a part is drawn, mm, where it states no `tolerance`: 0.2, as ISO 2768-1 has it in its class m for a size of 6 to
/// 30 mm, a connector's or a terminal's.
const DRAWN: f64 = 0.2;

/// How many boxes are looked at before it is left at that.
const MOST: usize = 200_000;

/// What each kind of end touches, found once: most are the same crimp again.
pub(super) type Kinds = HashMap<EndOn, Result<Option<Vec<V3>>, ()>>;

/// A body, where a wire's end stands in it, to a millionth of a mm, how thick that is and how far off a wall is looked for, and
/// whether it is of metal.
type EndOn = (NodeId, [[i64; 3]; 4], [u64; 2], bool);

/// What a wiring's claim names already: a wire that may end on no metal, and how far the farthest is off. It names one of each,
/// and what is near that wire is asked for no other.
#[derive(Clone, Copy, Default)]
pub(super) struct Told {
    doubt: bool,
    off: f64,
}

/// A body seen from a pin: where that stands in the body's own coordinates, its middle and its axes. So what is measured is
/// the same wherever the two are placed together.
struct Seen<'a> {
    body: &'a Tape,
    ctx: &'a Ctx,
    pin: [V3; 4],
}

/// How near a body comes to a wire's end: so many mm, and which point of it does, from the pin; or nothing of it is within the
/// distance asked, or that is not settled.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
enum Near {
    By(f64, V3),
    Beyond,
    Unsettled,
}

/// How a wire's end stands to what it is `on`: so many mm off it, none where that is not settled; and where what it touches
/// may move or vary, how surely it still touches that.
#[derive(Clone, Default)]
pub(super) struct Stood {
    pub(super) on: String,
    pub(super) off: Option<f64>,
    pub(super) stays: Option<NodeId>,
    /// So many mm off it, but no more than what is said here.
    pub(super) near: Option<(f64, &'static str)>,
    /// That it is on metal rests on how its body is drawn alone.
    pub(super) drawn: bool,
    /// It is found to leave that.
    pub(super) leaves: bool,
    /// How surely it stays on metal, where that may move or vary under it.
    pub(super) keeps: Option<NodeId>,
    /// Where it is off that, another body of the part that it touches instead.
    pub(super) instead: Option<String>,
    /// Why it may be on plastic, where nothing says that this is its contact; and the nearest body of the part that is metal, so
    /// many mm off.
    pub(super) doubt: Option<(String, Option<(String, f64)>)>,
}

struct Box3 {
    least: f64,
    wide: f64,
    b: [I; 3],
    /// What the body is in here, where that was shortened to a box round this, and how wide that was.
    tape: Option<Arc<(Tape, f64)>>,
}

impl Ord for Box3 {
    fn cmp(&self, o: &Self) -> Ordering {
        self.least.total_cmp(&o.least).then(self.wide.total_cmp(&o.wide))
    }
}
impl PartialOrd for Box3 {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl PartialEq for Box3 {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o).is_eq()
    }
}
impl Eq for Box3 {}

/// The least size of any number in here.
fn size(i: I) -> f64 {
    i.lo.max(-i.hi).max(0.0)
}

/// How far from the disc a wire of this radius ends in, over a box.
fn off_disc(radius: f64) -> impl Fn(&[I; 3]) -> f64 {
    move |b| (size(b[0]).hypot(size(b[1])) - radius).max(0.0).hypot(size(b[2]))
}

/// How far from the axis, in the sector this wide about one way.
fn off_axis(way: f64, half: f64) -> impl Fn(&[I; 3]) -> f64 {
    let sides = [way + half, way - half].map(f64::sin_cos);
    move |b| {
        let most = |x: f64, y: f64| (x * b[0].lo).max(x * b[0].hi) + (y * b[1].lo).max(y * b[1].hi);
        match most(sides[0].0, -sides[0].1) < 0.0 || most(-sides[1].0, sides[1].1) < 0.0 {
            true => f64::INFINITY,
            false => size(b[0]).hypot(size(b[1])),
        }
    }
}

impl Seen<'_> {
    /// What the body is within this of the pin along each axis: a far shorter tape, right there and nowhere else.
    fn close(&self, reach: f64) -> Tape {
        self.within(self.body, &[I::new(-reach, reach); 3]).1
    }

    /// What the field is over this box, and the tape for that box alone.
    fn within(&self, tape: &Tape, b: &[I; 3]) -> (I, Tape) {
        let mut choices = vec![ink_core::tape::BOTH; tape.len()];
        let field = eval_interval(tape, self.ctx, self.box_of_body(b), Some(&mut choices));
        (field, tape.simplify(&choices))
    }

    fn box_of_body(&self, b: &[I; 3]) -> [I; 3] {
        std::array::from_fn(|i| (0..3).fold(I::point(self.pin[0][i]), |sum, k| add_o(sum, mul_o(I::point(self.pin[k + 1][i]), b[k]))))
    }

    fn at(&self, p: V3) -> f64 {
        eval_point(self.body, self.ctx, self.of_body(p))
    }

    /// This place, as the body itself has it.
    fn of_body(&self, p: V3) -> V3 {
        std::array::from_fn(|i| self.pin[0][i] + (0..3).map(|k| self.pin[k + 1][i] * p[k]).sum::<f64>())
    }

    /// Whether a wire this thick touches it, so far along the wire from its end, and where.
    fn by(&self, radius: f64, deep: I) -> Near {
        let about = I::new(-radius - ON, radius + ON);
        let from = 0f64.clamp(deep.lo, deep.hi);
        let off = off_disc(radius);
        // Use the full pin frame here. A small move can put the end on the other side of a face.
        let key = cache::ask(crate::code(), "wire end on body", |fp| {
            for x in self.pin.into_iter().flatten().chain([radius, deep.lo, deep.hi]) {
                fp.f64(x);
            }
            cache::question(fp, &[self.body], self.ctx).is_some()
        });
        cache::answer_if(
            key,
            || self.nearest([about, about, deep], |b| off(&[b[0], b[1], I::new(b[2].lo - from, b[2].hi - from)]), [ON, ON], FINE),
            |near| !matches!(near, Near::Unsettled),
        )
    }

    /// How far off the end of a wire this thick it is, where that may be within this; none where it is not settled.
    fn off(&self, radius: f64, within: f64) -> Option<f64> {
        let mut done = 0.0;
        // (No round numbers: a face that lies just where a search ends has nothing of its body in it.)
        for far in [2.17, 21.3, 207.0, 2011.0, 2.03e4, 2.01e5] {
            if done >= within {
                break;
            }
            done = far;
            let about = I::new(-radius - far, radius + far);
            let close = self.close(radius + far);
            let near = Seen { body: &close, ..*self };
            match near.nearest([about; 3], off_disc(radius), [0.0, f64::INFINITY], 0.02 * radius.max(1.0)) {
                Near::By(mm, p) if mm <= far => return Some(near.nearer(p, mm, off_disc(radius))),
                Near::By(..) | Near::Beyond => {}
                Near::Unsettled => return None,
            }
        }
        Some(f64::INFINITY)
    }

    /// The nearest point of the body in here, so `near` to the nearest there is and a twentieth of itself; one within `enough`
    /// will do. `off` says no more over a box than it is anywhere in it.
    fn nearest(&self, within: [I; 3], off: impl Fn(&[I; 3]) -> f64, [enough, most]: [f64; 2], near: f64) -> Near {
        let boxed = |b: [I; 3], tape| Reverse(Box3 { least: off(&b), wide: b.iter().map(|i| i.hi - i.lo).fold(0.0, f64::max), b, tape });
        let mut left = BinaryHeap::from([boxed(within, None)]);
        let whole = within.iter().map(|i| i.hi - i.lo).fold(0.0, f64::max);
        let mut best: Option<(f64, V3)> = None;
        for _ in 0..MOST {
            let to = best.map_or(most, |(mm, _)| mm - near.max(0.05 * mm));
            let Some(Reverse(Box3 { wide, b, mut tape, .. })) = left.pop().filter(|b| b.0.least <= to) else {
                return best.map_or(Near::Beyond, |(mm, p)| Near::By(mm, p));
            };
            let (of, was) = tape.as_deref().map_or((self.body, whole), |t| (&t.0, t.1));
            let field = if wide < 0.3 * was {
                let (field, short) = self.within(of, &b);
                tape = Some(Arc::new((short, wide)));
                field
            } else {
                eval_interval(of, self.ctx, self.box_of_body(&b), None)
            };
            if field.lo > 0.0 {
                continue;
            }
            let here = tape.as_deref().map_or(self.body, |t| &t.0);
            let middle = b.map(|i| i.mid());
            let there = off(&middle.map(I::point));
            if there <= best.map_or(most, |b| b.0) && (wide <= FINE || eval_point(here, self.ctx, self.of_body(middle)) <= 0.0) {
                best = Some((there, middle));
                if there <= enough {
                    return Near::By(there, middle);
                }
            }
            if wide > FINE {
                let k = (0..3).max_by(|&i, &j| (b[i].hi - b[i].lo).total_cmp(&(b[j].hi - b[j].lo))).unwrap();
                for half in [I::new(b[k].lo, middle[k]), I::new(middle[k], b[k].hi)] {
                    let mut b = b;
                    b[k] = half;
                    left.push(boxed(b, tape.clone()));
                }
            }
        }
        best.map_or(Near::Unsettled, |(mm, p)| Near::By(mm, p))
    }

    /// From one point of the body, so far `off`, as near as others beside it come.
    fn nearer(&self, mut p: V3, mut mm: f64, off: impl Fn(&[I; 3]) -> f64) -> f64 {
        let mut step = 0.25 * mm;
        while step > 0.1 * FINE {
            let beside = (0..6).map(|k| std::array::from_fn(|i| p[i] + if k / 2 == i { [step, -step][k % 2] } else { 0.0 }));
            let next = beside.map(|q: V3| (off(&q.map(I::point)), q)).filter(|(to, q)| *to < mm - 0.01 * step && self.at(*q) <= 0.0).min_by(|a, b| a.0.total_cmp(&b.0));
            match next {
                Some(next) => (mm, p) = next,
                None => step *= 0.5,
            }
        }
        mm
    }

    /// Whether the end of a wire this thick stands in a hole of the body: that is all round it, whichever way one looks from
    /// where it ends, no farther off its middle than this, but for a gap it cannot leave by. By the places it finds of the body
    /// there. (A gap is taken between the places found, and may come out a tenth of a mm too wide: one that the wire all but fits
    /// is taken for one it leaves by.)
    fn mouth(&self, radius: f64, most: f64) -> Option<Vec<V3>> {
        let ways = (std::f64::consts::TAU * most / radius).ceil() as usize;
        let about = I::new(-most, most);
        let half = std::f64::consts::PI / ways as f64;
        // (The nearest place of it that way, or one that is near enough.)
        let nearest = |w: usize, enough: f64| match self.nearest([about, about, I::new(-ON, ON)], off_axis(2.0 * half * w as f64, half), [enough, most], FINE) {
            Near::By(_, p) => Some(p),
            _ => None,
        };
        let wall = |w: usize| {
            // (Most often it is found along the middle of the way.)
            let (y, x) = (2.0 * half * w as f64).sin_cos();
            let along = (1..=8).map(|k| most * f64::from(k) / 8.0).map(|r| [r * x, r * y, 0.0]).map(|p| (self.at(p), p));
            let deepest = along.min_by(|a, b| a.0.total_cmp(&b.0)).filter(|d| d.0 <= 0.0);
            deepest.map(|d| d.1).or_else(|| nearest(w, most))
        };
        let first = (0..=ways / 2).find(|&w| wall(w).is_some())?;
        let (mut places, mut last, mut edge) = (Vec::new(), first, None);
        for w in first..=first + ways {
            let found = wall(w % ways);
            if found.is_none() || edge.is_some() {
                // A gap: from the wall last found, to this or to what is past it.
                let from: V3 = *edge.get_or_insert(nearest(last % ways, ON)?);
                let turned = 2.0 * half * (w - last) as f64;
                let wide = match found {
                    Some(_) => nearest(w % ways, ON).map(|to| (to[0] - from[0]).hypot(to[1] - from[1]))?,
                    None => from[0].hypot(from[1]) * turned.min(std::f64::consts::FRAC_PI_2).sin(),
                };
                if wide > 2.0 * radius || turned >= std::f64::consts::PI {
                    return None;
                }
            }
            if let Some(p) = found {
                places.push(p);
                (last, edge) = (w, None);
            }
        }
        places.pop();
        Some(places)
    }

    /// Whether these places all round a wire are on the wall of a hole in metal: past one piece of that alone, in one plane across
    /// its end, the wire cannot get out. A wire between a bar and the spring over it, two pieces there, is in no hole and may touch
    /// neither. (Looked at in squares of `ON`: a wall thinner than that may not be found, nor a gap so narrow.)
    fn one_wall(&self, places: &[V3], radius: f64, most: f64) -> bool {
        let square = |p: [f64; 2]| p.map(|v| (v / ON).round() as i32);
        let far = |[i, j]: [i32; 2]| ON * f64::from(i).hypot(f64::from(j));
        let round = |[i, j]: [i32; 2], by: i32| (-by..=by).flat_map(move |a| (-by..=by).map(move |b| [i + a, j + b]));
        // Where the wire's middle cannot be, about a square of the wall: the rim of that is enough to stop it.
        let rim: Vec<[i32; 2]> = round([0; 2], (radius / ON) as i32).filter(|&o| far(o) <= radius && far(o) > radius - 2.0 * ON).collect();
        [0.0, -ON, ON, places[0][2]].iter().any(|&z| {
            let mut known = HashMap::new();
            let mut of_it = |at: [i32; 2]| *known.entry(at).or_insert_with(|| far(at) <= most + ON && self.at([ON * f64::from(at[0]), ON * f64::from(at[1]), z]) <= 0.0);
            let mut walls: HashSet<[i32; 2]> = HashSet::new();
            places.iter().any(|p| {
                let out = (0..=(most / ON) as i32).map(|k| square([p[0], p[1]].map(|v| v * ON * f64::from(k) / p[0].hypot(p[1]))));
                let Some(from) = out.into_iter().find(|&at| of_it(at)).filter(|&at| walls.insert(at)) else { return false };
                let (mut wall, mut next) = (vec![from], 0);
                while let Some(&at) = wall.get(next) {
                    next += 1;
                    for to in round(at, 1) {
                        if !walls.contains(&to) && of_it(to) && round(to, 1).any(|by| !of_it(by)) {
                            walls.insert(to);
                            wall.push(to);
                        }
                    }
                }
                let mut shut: HashSet<[i32; 2]> = wall.iter().flat_map(|w| rim.iter().map(move |o| [w[0] + o[0], w[1] + o[1]])).collect();
                let mut left = vec![[0; 2]];
                while let Some([i, j]) = left.pop() {
                    if far([i, j]) >= most {
                        return false;
                    }
                    left.extend([[i + 1, j], [i - 1, j], [i, j + 1], [i, j - 1]].into_iter().filter(|&to| shut.insert(to)));
                }
                true
            })
        })
    }

    /// Where a wire this thick touches it at its end.
    fn on(&self, radius: f64) -> Option<V3> {
        if let Near::By(_, p) = self.by(radius, I::new(-ON, ON)) { Some(p) } else { None }
    }

    /// What kind of end this is, on what is of this shape.
    fn ends_on(&self, shape: NodeId, radius: f64, most: f64, metal: bool) -> EndOn {
        (shape, self.pin.map(|v| v.map(|x| (1e6 * x).round() as i64)), [radius, most].map(f64::to_bits), metal)
    }

    /// The places where a wire so thick is on it, or that are all round it: of metal, in one piece. An error where neither is settled.
    fn touched(&self, radius: f64, most: f64, metal: bool) -> Result<Option<Vec<V3>>, ()> {
        let near = self.by(radius, I::new(-ON, ON));
        let round = || self.mouth(radius, most).filter(|on| !metal || self.one_wall(on, radius, most));
        match near {
            Near::By(_, p) => Ok(Some(vec![p])),
            Near::Beyond => Ok(round()),
            Near::Unsettled => round().map(Some).ok_or(()),
        }
    }

    /// Whether the walls of that hole in `body` are of this: whichever way one looks, the first that is met of the body.
    fn lines(&self, body: &Seen, radius: f64, most: f64) -> bool {
        let ways = (std::f64::consts::TAU * most / radius).ceil();
        (0..ways as usize).map(|w| (std::f64::consts::TAU * w as f64 / ways).sin_cos()).all(|(y, x)| {
            let out = |k: i32| [f64::from(k) * ON * x, f64::from(k) * ON * y, 0.0];
            (0..(most / ON) as i32).find(|&k| body.at(out(k)) <= 0.0).is_none_or(|k| (0..3).any(|more| self.at(out(k + more)) <= 0.0))
        })
    }
}

impl Doc {
    /// The plug that this path is of or in, and what is left of the path there. (It is not placed yet, so no walk finds it.)
    fn plug_at<'a>(&self, loom: &'a Loom, path: &'a str) -> Option<(&'a Part, &'a str)> {
        let asm = &self.building.as_ref()?.asm.name;
        loom.plugs.iter().find_map(|p| {
            let rest = path.strip_prefix(p.part.path.strip_prefix(asm)?.strip_prefix('/')?)?;
            (rest.is_empty() || rest.starts_with('/')).then_some((&p.part, rest.trim_start_matches('/')))
        })
    }

    /// What is placed at this path, by its own name: a plug's too.
    fn child_at(&self, loom: &Loom, path: &str) -> String {
        let Some((plug, rest)) = self.plug_at(loom, path) else { return self.wired_walk(path).1 };
        rest.split('/')
            .filter(|s| !s.is_empty())
            .fold(plug.child.clone(), |child, step| self.assembly(&child).and_then(|a| a.instances.iter().find(|i| i.name == step)).map_or(child.clone(), |i| i.child.clone()))
    }

    /// What is at this path of the assembly being built, by its bodies.
    fn bodies_at(&mut self, loom: &Loom, path: &str) -> Vec<Item> {
        let whole = format!("{}/{path}", self.building.as_ref().unwrap().asm.name);
        let plug = self.plug_at(loom, path).map(|p| p.0.clone());
        let part = plug.or_else(|| Some(Part { path: whole.clone(), child: self.wired_walk(path).1, at: self.frame_of(path, None).ok()?.0, rides: None }));
        let mut items = part.and_then(|p| self.bodies_of(&p.path, &p.child, &p.at).ok()).unwrap_or_default();
        items.retain(|i| i.label.strip_prefix(&whole).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')));
        items
    }

    /// The part that a pin's port is written on, or all of the part it is of.
    fn named_by(&self, loom: &Loom, end: &End) -> String {
        let child = self.child_at(loom, &end.part);
        let port = end.at.split_once('/').and_then(|(port, pin)| Some((self.part_places(&child)?.1.port(port)?, pin)));
        let on = port.and_then(|(port, pin)| port.pins.iter().find(|p| p.name == pin)?.on.clone());
        on.map_or(end.part.clone(), |on| format!("{}/{on}", end.part))
    }

    /// The port a pin is of, and what is wired there, as each part that passes it on has it: the outermost first.
    fn ports_of(&self, loom: &Loom, end: &End) -> Vec<(String, &crate::ports::Port, &crate::ports::PortPin)> {
        let (mut child, mut at, mut all) = (self.child_at(loom, &end.part), end.at.clone(), Vec::new());
        while let Some((port, pin)) = at.split_once('/').and_then(|(port, pin)| {
            let port = self.part_places(&child)?.1.port(port)?;
            Some((port, port.pins.iter().find(|p| p.name == pin)?))
        }) {
            all.push((child.clone(), port, pin));
            let Some((within, its)) = pin.of.as_ref().and_then(|(of, its)| Some((self.inside(&child, of)?.to_string(), its.clone()))) else { break };
            (child, at) = (within, its);
        }
        all
    }

    /// What is placed at this path in it.
    fn inside<'a>(&'a self, child: &'a str, path: &str) -> Option<&'a str> {
        path.split('/').try_fold(child, |c, step| Some(self.assembly(c)?.instances.iter().find(|i| i.name == step)?.child.as_str()))
    }

    /// Whether the pin's port says what its wire is joined to: it is written on a place of its contact, the one body, through
    /// every part that passes it on; or its wire is the part's own lead (`true`). A port of a body itself says no more than that
    /// it is somewhere on it.
    fn names_contact(&self, loom: &Loom, end: &End) -> Option<bool> {
        let ports = self.ports_of(loom, end);
        if ports.iter().any(|p| p.1.leads.is_some()) {
            return Some(true);
        }
        let (child, _, pin) = ports.last().filter(|p| p.2.of.is_none())?;
        self.body(self.inside(child, pin.on.as_ref()?)?).map(|_| false)
    }

    /// The radius of the thickest conductor the pin's port says it takes: a clamp is drawn open for that, and closes on any it takes.
    fn takes_up_to(&self, loom: &Loom, end: &End) -> Option<f64> {
        let ports = self.ports_of(loom, end);
        let takes = ports.iter().find_map(|p| p.1.takes_wire.as_ref())?;
        let sizes = takes.iter().flat_map(|t| t.mm2.iter().map(|r| Size::Mm2(r[1])).chain(t.awg.iter().map(|r| Size::Awg(r[1]))));
        sizes.map(Size::radius).reduce(f64::max)
    }

    /// The part that a pin is of, as its author wires it: the outermost that passes this pin on.
    fn whole_path(&self, loom: &Loom, end: &End) -> String {
        let (mut part, mut on) = (end.part.clone(), end.at.clone());
        while let Some((outer, name)) = part.rsplit_once('/') {
            let passes = |p: &crate::ports::PortPin| p.of.as_ref().is_some_and(|(of, its)| of == name && *its == on);
            let outside = self
                .assembly(&self.child_at(loom, outer))
                .and_then(|a| a.ports.ports.iter().find_map(|port| Some(format!("{}/{}", port.name, port.pins.iter().find(|p| passes(p))?.name))));
            let Some(outside) = outside else { break };
            (part, on) = (outer.to_string(), outside);
        }
        part
    }

    fn whole_part(&mut self, loom: &Loom, end: &End) -> Vec<Item> {
        self.bodies_at(loom, &self.whole_path(loom, end))
    }

    /// The placed part that a bare wire ends on there, whole: none where something is put on that end, which it is in.
    pub(super) fn bare_on(&self, loom: &Loom, end: &End) -> Option<String> {
        (!self.wired_walk(&end.part).0.is_empty()).then(|| self.whole_path(loom, end))
    }

    /// How far a body as it is may be from how it is drawn, mm.
    fn drawn_to(&self, body: &Item) -> f64 {
        self.tolerance(&body.attrs).unwrap_or(DRAWN).max(ON)
    }

    /// Where a body is of metal, as a shape: all of it or nothing where it says what it is made of, else where it looks it.
    fn metal_of(&mut self, body: &Item) -> Option<NodeId> {
        match crate::materials::is_metal(&body.attrs) {
            Some(metal) => metal.then_some(body.shape),
            None if crate::materials::stated(&body.attrs).is_some() => None,
            None => {
                let Value::Field(look, _) = body.attrs.iter().find(|a| a.0 == "metallic")?.1 else { return None };
                let half = self.g.constant(0.5);
                let rest = self.g.sub(half, look);
                Some(self.g.bin(BinOp::Max, body.shape, rest))
            }
        }
    }

    /// The nearest of these to a wire's end, each a shape in the coordinates of a body, and how far off it is, mm.
    fn nearest_of(&mut self, shapes: &[(&Item, NodeId)], at: &Xf, radius: f64) -> Option<(String, f64)> {
        let ctx = self.ctx_for(&shapes.iter().map(|s| s.1).collect::<Vec<_>>());
        let mut best: Option<(String, f64)> = None;
        for (item, shape) in shapes {
            let pin = self.pin_in(item, at);
            let body = &self.route_fields(&[*shape])[0];
            let within = best.as_ref().map_or(f64::INFINITY, |b| b.1);
            let off = Seen { body, ctx: &ctx, pin: self.stood_at(&pin) }.off(radius, within);
            if let Some(mm) = off.filter(|mm| *mm < within) {
                best = Some((self.said_here(&item.label), mm));
            }
        }
        best
    }

    /// What is called this, as the assembly being built calls it.
    fn said_here(&self, label: &str) -> String {
        label.strip_prefix(&format!("{}/", self.building.as_ref().unwrap().asm.name)).unwrap_or(label).to_string()
    }

    /// The contact that this pin of a plug goes on, where that is of one body: a wire joined to it by what it is crimped in may
    /// meet it, at its end alone.
    pub(super) fn mated_on(&self, loom: &Loom, pin: &End) -> Option<Entry> {
        let [on, _] = loom.own.iter().flat_map(|own| &own.solved.mates).find(|[_, plug]| plug == pin)?;
        let body = self.named_by(loom, on);
        self.body(&self.child_at(loom, &body)).is_some().then_some(Entry { body, face: true })
    }

    /// What a wire is crimped in at this pin, by its bodies.
    fn crimp_at(&mut self, loom: &Loom, pin: &End) -> Vec<Item> {
        let Some((.., path, _)) = loom.crimps.iter().find(|c| c.0 == *pin) else {
            return placed_crimp(loom, pin).map(|c| self.bodies_at(loom, &c.body)).unwrap_or_default();
        };
        let made = loom.own.iter().flat_map(|own| own.placed.iter().filter(|i| path.strip_prefix(&own.name) == Some(&format!("/{}", i.name)))).next();
        made.and_then(|i| self.bodies_of(path, &i.child, &i.at).ok()).unwrap_or_default()
    }

    /// Where the pin stands in the body's own coordinates: a still place wherever the two go together.
    fn pin_in(&mut self, body: &Item, pin: &Xf) -> Xf {
        let Some((_, own)) = body.instance else { return *pin };
        let steps = self.common_drive(&own, pin).and_then(|base| Some((base, self.frame_offset(&base, &own)?, self.frame_offset(&base, pin)?)));
        let steps = steps.filter(|(base, a, b)| self.compose(a, base) == own && self.compose(b, base) == *pin);
        let (own, pin) = match steps {
            Some((_, own, pin)) => (own, pin),
            None if self.moves(pin) && self.together(&own, pin) => (self.as_loaded(&own), self.as_loaded(pin)),
            None => (own, *pin),
        };
        let back = self.inverse(&own);
        let there = self.compose(&pin, &back);
        self.settled(&there)
    }

    /// Whether this may be another number than it was as the model loaded.
    fn varies(&self, n: NodeId) -> bool {
        self.g.depends_on_t(n) || self.params_read(&[n]).iter().any(|&k| self.params[k].tol.is_some() || self.slider_range(k).is_some() || self.solved_params.contains(&k))
    }

    /// The one body a wire ends on at this pin: it may touch that, and go into it, for as long as it is held
    /// straight, and no other. It is what the port is written on; else what the middle of the wire's end is in or on. Else it
    /// is what the rest of that end touches, as the back of a housing whose hole is narrower than the wire, and it may touch
    /// that at its face alone.
    pub(super) fn stands_on(&mut self, loom: &Loom, pin: &Pinned, kinds: &mut Kinds, told: &mut Told) -> Result<(Option<Entry>, Stood), (String, String)> {
        let Pinned { end, at, radius, copper } = pin;
        // (What connects it is its copper. It may enter with its insulation on.)
        let (radius, bare, most) = (*radius, copper.unwrap_or(*radius), *radius + ROOM);
        let by_name = self.named_by(loom, end);
        let named = self.body(&self.child_at(loom, &by_name)).is_some();
        let mut bodies = self.bodies_at(loom, &by_name);
        let own = bodies.len();
        bodies.extend(self.crimp_at(loom, end));
        let mut seen: Vec<(Xf, [V3; 4])> = Vec::new();
        for b in &bodies {
            let pin = self.pin_in(b, at);
            seen.push((pin, self.stood_at(&pin)));
        }
        let shapes: Vec<NodeId> = bodies.iter().map(|b| b.shape).collect();
        let (ctx, tapes) = (self.ctx_for(&shapes), self.route_fields(&shapes));
        let all = |k: usize| Seen { body: &tapes[k], ctx: &ctx, pin: seen[k].1 };
        let close: Vec<Tape> = (0..bodies.len()).map(|k| all(k).close(most)).collect();
        let see = |k: usize| Seen { body: &close[k], ctx: &ctx, pin: seen[k].1 };

        let names: Vec<String> = bodies.iter().map(|b| self.said_here(&b.label)).collect();
        let said = |k: usize| names[k].clone();
        let one = match own {
            0 => None,
            1 => Some((0, false)),
            _ => {
                let touched = |radius: f64, deep: I| (0..own).filter(|&k| matches!(see(k).by(radius, deep), Near::By(..))).collect::<Vec<_>>();
                // (Behind it, where what a port is of is: a part flush with that beside it is not.)
                let behind = I::new(-ON, -FINE);
                let mut found = touched(0.0, behind);
                let face = found.is_empty();
                if face {
                    found = touched(bare, behind);
                }
                // (Its copper may lie along one.)
                if found.is_empty() {
                    found = touched(bare, I::new(-ON, ON));
                    found.truncate(if found.len() == 1 { 1 } else { 0 });
                }
                if found.is_empty() {
                    found = touched((radius - 2.0 * ON).max(0.0), behind);
                }
                // (By its rim alone it is on a face, not on a wall that goes on beside it.)
                if found.is_empty() {
                    let beside = touched(radius, I::new(2.0 * ON, 3.0 * ON));
                    found = touched(radius, I::new(-ON, ON));
                    found.retain(|k| !beside.contains(k));
                }
                if let [a, b, ..] = found[..] {
                    return Err((
                        format!("ends at {end}, on two bodies of '{}', '{}' and '{}': a port is of one", end.part, said(a), said(b)),
                        "in that part, write the port from the one it is of, (port NAME (frame-of INSTANCE PLACE) ...)".to_string(),
                    ));
                }
                found.pop().map(|k| (k, face))
            }
        };
        let entry = one.map(|(k, face)| Entry { body: said(k), face });
        // A crimped wire is on its crimp, which is in the plug.
        let judged: Vec<usize> = match one {
            _ if bodies.len() > own => (own..bodies.len()).collect(),
            Some((k, _)) => vec![k],
            None => (0..own).collect(),
        };
        // (Its copper may brush several, and then it is on no one of them.)
        let none = one.is_none() && judged.len() > 1 && bodies.len() == own;
        let names = self.names_contact(loom, end);
        // (A part's own lead and a tube are asked no metal; a crimp, and a contact named, is taken for it if it states no other.)
        let any = copper.is_none() || names == Some(true);
        let metal: Vec<bool> = (0..bodies.len())
            .map(|k| crate::materials::is_metal(&bodies[k].attrs) == Some(true) || crate::materials::stated(&bodies[k].attrs).is_none() && (k >= own || names.is_some()))
            .collect();
        let (mut sure, mut touched) = (true, None);
        for &k in &judged {
            let of_metal = metal[k] && !any;
            let on = if none {
                Ok(see(k).mouth(bare, most).filter(|on| !of_metal || see(k).one_wall(on, bare, most)))
            } else {
                kinds.entry(see(k).ends_on(bodies[k].shape, bare, most, of_metal)).or_insert_with(|| see(k).touched(bare, most, of_metal)).clone()
            };
            sure &= on.is_ok();
            if let Ok(Some(on)) = on {
                touched = Some((k, on));
                break;
            }
        }
        let stood = match touched {
            Some((k, places)) => {
                let on = said(k);
                let stated = crate::materials::is_metal(&bodies[k].attrs);
                let made_of = crate::materials::stated(&bodies[k].attrs);
                let known = any || metal[k];
                // (It is on metal as it is on the body, by touch or in a hole of it, and for as long.)
                let (mut keeps, mut goes) = (None, false);
                let metal = if known { None } else { self.metal_of(&bodies[k]) };
                let sure = known
                    || metal.is_some_and(|m| {
                        let (ctx, look) = (self.ctx_for(&[m]), self.route_fields(&[m]));
                        let seen_as = Seen { body: &look[0], ctx: &ctx, pin: seen[k].1 };
                        let looks = kinds.entry(seen_as.ends_on(m, bare, most, true)).or_insert_with(|| {
                            let close = seen_as.close(most);
                            let seen_as = Seen { body: &close, ..seen_as };
                            Ok(match places.len() {
                                1 => seen_as.on(bare).map(|p| vec![p]),
                                _ => seen_as.mouth(bare, most).filter(|on| seen_as.lines(&see(k), bare, most) && seen_as.one_wall(on, bare, most)),
                            })
                        });
                        let looks = looks.clone().ok().flatten();
                        let metal = Item { shape: m, ..bodies[k].clone() };
                        let Some(looks) = looks else { return false };
                        match self.stays_on(&metal, &seen[k].0, &looks, [bare, most], &ctx) {
                            Ok(None) => {}
                            Ok(Some((surely, false))) => keeps = Some(surely),
                            _ => goes = true,
                        }
                        !goes
                    });
                // (On the metal of it, it is on it.)
                let stays = if sure && !known { Ok(None) } else { self.stays_on(&bodies[k], &seen[k].0, &places, [bare, most], &ctx) };
                let why = || match &made_of {
                    _ if goes => "which does not look like metal all through what moves or varies".to_string(),
                    None => "which is not said to be metal there, and that port does not say which body is its contact".to_string(),
                    Some(of) if stated.is_none() => format!("which states {of}, which Ink does not know"),
                    Some(of) => format!("which states that it is of {of}"),
                };
                let why = || match loom.own.iter().flat_map(|own| &own.solved.unpicked).find(|u| u.on == *end) {
                    Some(Unpicked { loose: Some(path), .. }) => {
                        format!("{}; '{path}' stands in that way and not on its pin: place it there, (frame-of {} {}), or leave it out", why(), end.part, end.at)
                    }
                    Some(u) => {
                        format!("{}; which contact is on it the wire does not settle, so name the contact, (end from|to PART), one of {}", why(), u.from.parts.join(", "))
                    }
                    None => why(),
                };
                let nearest = (!sure).then(|| {
                    if goes || std::mem::replace(&mut told.doubt, true) {
                        return None;
                    }
                    let part = self.whole_part(loom, end);
                    let metal: Vec<(&Item, NodeId)> = part.iter().filter_map(|b| Some((b, self.metal_of(b)?))).collect();
                    self.nearest_of(&metal, at, bare)
                });
                let doubt = nearest.map(|metal| (why(), metal));
                Stood {
                    on,
                    off: stays.is_ok().then_some(0.0),
                    stays: stays.ok().flatten().map(|s| s.0),
                    leaves: stays.is_ok_and(|s| s.is_some_and(|s| s.1)),
                    doubt,
                    drawn: !known,
                    keeps,
                    ..Default::default()
                }
            }
            None => {
                let off: Option<Vec<(f64, usize)>> = judged.iter().map(|&k| Some((all(k).off(bare, f64::INFINITY)?, k))).collect();
                let off = off.filter(|_| sure).map(|off| off.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)));
                match off {
                    // Nothing is drawn of it.
                    _ if judged.is_empty() => Stood { on: end.part.clone(), off: Some(f64::INFINITY), ..Default::default() },
                    Some(Some((mm, _))) if none && mm <= ON => Stood { on: end.part.clone(), ..Default::default() },
                    Some(Some((mm, k))) if mm <= self.drawn_to(&bodies[k]) => Stood { on: said(k), near: Some((mm, "that is drawn to")), ..Default::default() },
                    Some(Some((mm, k))) if self.takes_up_to(loom, end).is_some_and(|most| mm <= most - bare + self.drawn_to(&bodies[k])) => {
                        Stood { on: said(k), near: Some((mm, "that stands open for the thickest wire it takes")), ..Default::default() }
                    }
                    Some(Some((mm, k))) => {
                        let on = said(k);
                        let instead = (mm > told.off).then(|| {
                            told.off = mm;
                            let part = self.whole_part(loom, end);
                            let others: Vec<(&Item, NodeId)> = part.iter().filter(|b| b.label != bodies[k].label).map(|b| (b, b.shape)).collect();
                            self.nearest_of(&others, at, bare)
                        });
                        let instead = instead.flatten().filter(|o| o.1 <= ON).map(|o| o.0);
                        Stood { on, off: Some(mm), instead, ..Default::default() }
                    }
                    _ => Stood { on: end.part.clone(), ..Default::default() },
                }
            }
        };
        // (One that no port is written on is known by touch: not touched, it is in the way there as anything is.)
        let off = !named && bodies.len() == own && stood.off.or(stood.near.map(|n| n.0)).is_some_and(|mm| mm > 0.0);
        let unknown = off && one.is_none_or(|(k, _)| !matches!(see(k).by(radius, I::new(-ON, ON)), Near::By(..)) && see(k).mouth(radius, most).is_none());
        Ok((entry.filter(|_| !unknown), stood))
    }

    /// Whether a wire's end stays on its body, over all that moves or varies: more than nothing where it surely does. It does
    /// while any place of that end is in the body, or any place of the body, as loaded, is still at that end; in a hole, while
    /// the places it found of the wall are in the body. With whether it is found off it somewhere. None where nothing varies; and
    /// an error where it may leave its body, but is not found off it.
    fn stays_on(&mut self, body: &Item, pin: &Xf, touched: &[V3], [radius, most]: [f64; 2], ctx: &Ctx) -> Result<Option<(NodeId, bool)>, ()> {
        let reads: Vec<NodeId> = pin.r.iter().flatten().chain(&pin.t).chain([&body.shape]).copied().collect();
        if !reads.iter().any(|&n| self.varies(n)) {
            return Ok(None);
        }
        let shape = &self.route_fields(&[body.shape])[0];
        let seen = Seen { body: shape, ctx, pin: self.stood_at(pin) };
        let sure = match touched {
            [one] => {
                let round = (0..8).map(|k| (f64::from(k) * std::f64::consts::FRAC_PI_4).sin_cos());
                let end: Vec<[f64; 2]> = round.flat_map(|(y, x)| [0.5 * radius, radius].map(|r| [r * x, r * y])).chain([[0.0, 0.0], [one[0], one[1]]]).collect();
                let mut ways: Vec<NodeId> = end.iter().map(|&[x, y]| self.deep_in(body, pin, [x, y, -ON])).collect();
                for p in end.iter().map(|&[x, y]| [x, y, -0.5 * ON]).chain([*one]).filter(|p| seen.at(*p) <= 0.0) {
                    ways.push(self.still_at(body, pin, seen.of_body(p), radius));
                }
                self.reduce(BinOp::Max, &ways)
            }
            round => {
                // (The deepest place near by each time, so that a hair's change does not lose it.)
                let deepest = |p: &V3| (0..=10).map(|k| 1.0 + 0.05 * f64::from(k)).map(|by| [by * p[0], by * p[1], p[2]]).min_by(|a, b| seen.at(*a).total_cmp(&seen.at(*b)));
                let deep: Vec<NodeId> = round.iter().filter_map(deepest).map(|p| self.deep_in(body, pin, p)).collect();
                self.reduce(BinOp::Min, &deep)
            }
        };
        let tape = Tape::new(&self.g, sure);
        let mut doubt = false;
        let at = [pin.t, [0, 1, 2].map(|i| pin.r[i][0]), [0, 1, 2].map(|i| pin.r[i][1]), [0, 1, 2].map(|i| pin.r[i][2])].map(|v| v.map(|n| Tape::new(&self.g, n)));
        for ctx in self.elsewhere(&reads) {
            if eval_point(&tape, &ctx, [0.0; 3]) >= 0.0 {
                continue;
            }
            let pin = std::array::from_fn(|k| std::array::from_fn(|i| eval_point(&at[k][i], &ctx, [0.0; 3])));
            let there = Seen { body: shape, ctx: &ctx, pin };
            let close = there.close(most);
            let there = Seen { body: &close, ..there };
            let drawn = self.drawn_to(body);
            if there.off(radius, drawn).is_some_and(|mm| mm > drawn) && there.mouth(radius, most).is_none() {
                return Ok(Some((sure, true)));
            }
            doubt = true;
        }
        if doubt { Err(()) } else { Ok(Some((sure, false))) }
    }

    /// This number, where `keeps` says that a wire stays on what looks like metal, and none elsewhere.
    pub(super) fn kept_on_metal(&mut self, c: &Sexp, value: NodeId, keeps: &[NodeId]) -> R<NodeId> {
        if keeps.is_empty() {
            return Ok(value);
        }
        let surely = self.reduce(BinOp::Min, keeps);
        let only = crate::estimate::marker(self, c, surely, "the metal that a wire ends on, as it is drawn, may go from under it: it may end on no metal there".into())?;
        Ok(self.g.add(value, only))
    }

    /// How deep a place of the wire's end is in the body, in the body's own field, whose sign alone says yes or no.
    fn deep_in(&mut self, body: &Item, pin: &Xf, p: V3) -> NodeId {
        let p = p.map(|v| self.g.constant(v));
        let at = [Var::X, Var::Y, Var::Z].into_iter().enumerate().map(|(i, v)| (v, crate::transform::frame_dot(&mut self.g, pin.t[i], pin.r[i], p))).collect::<Vec<_>>();
        let field = self.g.subst(body.shape, &at);
        self.g.neg(field)
    }

    /// How surely a place of the body is one of it, and at the end of the wire.
    fn still_at(&mut self, body: &Item, pin: &Xf, p: V3, radius: f64) -> NodeId {
        let p = p.map(|v| self.g.constant(v));
        let field = self.g.subst(body.shape, &[(Var::X, p[0]), (Var::Y, p[1]), (Var::Z, p[2])]);
        let deep = self.g.neg(field);
        let from: [NodeId; 3] = std::array::from_fn(|i| self.g.sub(p[i], pin.t[i]));
        let zero = self.g.constant(0.0);
        let [x, y, z] = [0, 1, 2].map(|k| crate::transform::frame_dot(&mut self.g, zero, [0, 1, 2].map(|i| pin.r[i][k]), from));
        let [xx, yy, zz] = [x, y, z].map(|v| self.g.mul(v, v));
        let (out, wide, on) = (self.g.add(xx, yy), self.g.constant(radius * radius), self.g.constant(ON * ON));
        let (across, along) = (self.g.sub(wide, out), self.g.sub(on, zz));
        self.reduce(BinOp::Min, &[deep, across, along])
    }

    /// Other moments of what these read, and its allowances at their ends, one by one and together.
    fn elsewhere(&self, reads: &[NodeId]) -> Vec<Ctx> {
        let ends: Vec<(usize, [f64; 2])> = self
            .params_read(reads)
            .into_iter()
            .filter_map(|k| {
                let p = &self.params[k];
                let tol = p.tol.map(|(lo, hi)| [p.default + lo, p.default + hi]);
                Some((k, tol.or(self.slider_range(k).map(|(lo, hi)| [lo, hi]))?))
            })
            .collect();
        let singly = ends.iter().flat_map(|&(k, ends)| ends.map(|v| vec![(k, v)]));
        let together = [0, 1].map(|end| ends.iter().map(|&(k, ends)| (k, ends[end])).collect::<Vec<_>>());
        let set: Vec<Vec<(usize, f64)>> = singly.chain(together).collect();
        let span = self.span_here().filter(|_| reads.iter().any(|&n| self.g.depends_on_t(n)));
        let times = span.into_iter().flat_map(|(a, b)| (0..=32).map(move |k| a + (b - a) * f64::from(k) / 32.0));
        times.map(|t| (t, Vec::new())).chain(set.into_iter().map(|set| (0.0, set))).map(|(t, set)| self.ctx_with(reads, t, &set)).collect()
    }
}

#[test]
fn a_wire_end_checks_the_field_where_the_pin_is_now() {
    let mut g = Graph::new();
    let z = g.var(Var::Z);
    let x = g.var(Var::X);
    let p = g.var(Var::Param(0));
    let f = g.sub(z, p);
    let [z, x, face] = [z, x, f].map(|n| Tape::new(&g, n));
    let here = I::new(-ON, ON);
    let on = |body: &Tape, height: f64, p: f64, radius: f64, deep: I| {
        let pin = [[0.25, 0., height], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let contact = Seen { body, ctx: &Ctx::new(0., vec![p]), pin }.by(radius, deep);
        matches!(contact, Near::By(..))
    };
    assert!(on(&z, 0., 0., 0.1, here));
    assert!(!on(&z, 1., 0., 0.1, here));
    assert!(!on(&z, 0., 0., 0.1, I::new(ON, 2. * ON)));
    assert!(!on(&x, 0., 0., 0.1, here));
    assert!(on(&x, 0., 0., 0.5, here));
    assert!(on(&face, 0., 0., 0.1, here));
    assert!(!on(&face, 0., -1., 0.1, here));
}
