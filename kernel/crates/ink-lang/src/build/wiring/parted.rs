//! Where a cable's jacket ends short of its pins, and each core goes on alone: `(strip to 40mm)`, and cores that go to
//! different ports. The jacket is one wire to the solver, up to a place worked out here. Then come its cores, from where
//! they stand in it.
use super::*;
use crate::services::route::wired::{Ask, Settled, Step};
use ink_core::v3;

/// One end of a cable: each core that goes somewhere there, with its port and pin.
pub(super) type Side = Vec<(String, Terminal, At)>;

/// A core past the end of its jacket.
pub(super) struct Loose {
    /// The wire's end it is at: 0 FROM, 1 TO.
    pub(super) side: usize,
    pub(super) core: String,
    pub(super) made: CoreMake,
    /// Where it stands in the jacket's end, and where it goes.
    pub(super) ends: [(Xf, NodeId); 2],
    /// The pin it goes to, and where that is; and the very bodies it goes into there, by their paths.
    pub(super) to: End,
    pub(super) spot: V3,
    pub(super) into: Vec<Entry>,
    /// How what it goes to has moved since the model loaded: none where it stays.
    pub(super) on: Option<Xf>,
    /// What it is cut to, mm, where `(strip ...)` says a length, and that, the most it may be.
    pub(super) length: Option<f64>,
    pub(super) most: Option<f64>,
    /// How much longer than taut it is said to be.
    pub(super) spare: Option<f64>,
}

/// What `(strip from|to ...)` says of a jacket's end.
#[derive(Clone)]
pub(super) enum Strip {
    /// How long the longest core past it is, mm.
    Long(f64),
    /// Where it is, and as that is written.
    At(Xf, Sexp),
    /// Just past the hold next to that end, and as that is written.
    Held(Past, Sexp),
}

/// The end of a jacket that is stripped from a hold on, by the hold's frame.
#[derive(Clone)]
pub(super) struct Past {
    at: Xf,
    /// Which way along the hold's z it comes out to its pins.
    out: f64,
    /// Across the hold and along it, once it is known how its wires lie there.
    pub(super) place: Option<V3>,
}

/// A jacket that ends short of its pins. Where is worked out once those of its cores that share a contact with others lie
/// beside them there.
pub(super) struct Jacket {
    strip: Strip,
    /// The middle of the pins most of its cores go to, square to their port, and which way each such port faces.
    at: Xf,
    faces: Vec<Xf>,
    said: String,
    /// The ring its cores leave it in, and where in that each loose one is, a share of a turn.
    round: f64,
    places: Vec<f64>,
    /// How much nearer the pins than its cores reach by a rule of thumb it ends, mm: what one of them lacked to go round what is in its way.
    nearer: f64,
}

impl Jacket {
    pub(super) fn past(&self) -> Option<&Past> {
        if let Strip::Held(past, _) = &self.strip { Some(past) } else { None }
    }

    /// It lies at this place in the hold it is stripped from, and ends so far along from its middle.
    pub(super) fn placed(&mut self, [x, y]: [f64; 2], along: f64) {
        if let Strip::Held(past, _) = &mut self.strip {
            past.place = Some([x, y, past.out * along]);
        }
    }
}

/// Where a wire ends to the solver, how that is said, and what comes loose there.
pub(super) struct Ended {
    pub(super) at: (Xf, NodeId),
    pub(super) said: String,
    /// What it is on: of several, one of those most of its cores go to.
    pub(super) on: End,
    /// The part placed here that it rides.
    pub(super) rides: End,
    pub(super) loose: Vec<Loose>,
    pub(super) jacket: Option<Jacket>,
    /// The pins it is on, jacket and all.
    pub(super) pins: Vec<Pinned>,
}

/// An S that goes `a` aside in `d` ahead is 0.6 a^2/d longer than `d`: four times that, and a quarter for how tight it may bend.
const S: f64 = 3.0;

/// Ports whose cores a jacket comes to straight face no farther than this, a cosine, from the middle of them.
const ALIKE: f64 = 0.9;

/// How often a jacket's end is brought nearer the pins for a core that is too short.
const NEARER: usize = 4;

/// How far a core leaves its jacket straight, mm.
fn leaves(core: &CoreMake) -> f64 {
    2.0 * core.0.radius
}

/// The steps a wire's core may turn by, to stand in its jacket as near its pin as the make's order lets it.
const TURNS: usize = 24;

impl Doc {
    pub(super) fn pin_middle(&mut self, pins: &[Xf]) -> Xf {
        // An affine placement carries the middle of the pins to the
        // middle of their images. Keep that shared motion explicit, so
        // the terminal cut can follow the same face as its socket.
        if pins.len() > 1
            && let Some(&(base, _)) = self.frame_steps.get(&pins[0])
        {
            let local: Option<Vec<_>> = pins
                .iter()
                .map(|pin| {
                    let offset = self.frame_offset(&base, pin)?;
                    (self.compose(&offset, &base) == *pin).then_some(offset)
                })
                .collect();
            if let Some(local) = local {
                let at = self.pin_mean(&local);
                return self.compose(&at, &base);
            }
        }
        self.pin_mean(pins)
    }

    fn pin_mean(&mut self, pins: &[Xf]) -> Xf {
        let mut at = pins[0];
        for i in 0..3 {
            let sum = pins[1..].iter().fold(at.t[i], |s, p| self.g.add(s, p.t[i]));
            let n = self.g.constant(pins.len() as f64);
            at.t[i] = self.g.bin(BinOp::Div, sum, n);
        }
        at
    }

    /// Takes `(strip from|to MM)`, `(strip from|to FRAME)` and `(strip from|to HOLD)` out of a wire's steps, and what those
    /// say there that is of its loose cores: a `(spare MM)` nearer the pins than that frame or hold.
    #[allow(clippy::type_complexity)]
    pub(super) fn strips(&mut self, steps: &mut Vec<Sexp>, loom: &mut Loom) -> R<([Option<Strip>; 2], [Option<f64>; 2])> {
        let mut out = [None, None];
        let written = std::mem::take(steps);
        let mut left = vec![true; written.len()];
        for (i, s) in written.iter().enumerate() {
            let Some(("strip", args)) = s.head_args() else { continue };
            left[i] = false;
            let side = args.first().and_then(|a| ["from", "to"].iter().position(|w| a.sym() == Some(w)));
            let (Some(side), [_, said]) = (side, args) else { return self.wire_err(s, format!("'{s}' is not (strip from MM) or (strip to MM), or either with a frame or a hold")) };
            let strip = if let Some(h) = self.hold_there(said, loom)? {
                Strip::At(loom.holds[h].at, said.clone())
            } else if said.sym().is_some_and(|n| !self.wired_walk(n).0.is_empty()) {
                Strip::At(self.terminal(said)?.at, said.clone())
            } else if let Value::Field(..) = self.eval(said, &mut self.arg_env())? {
                let f = self.field_of(said, Quantity::Length, "a strip", &mut self.arg_env())?;
                Strip::Long(self.const_of(said, f)?)
            } else {
                Strip::At(self.frame_value(said, &mut self.arg_env(), "where a jacket ends")?, said.clone())
            };
            if matches!(strip, Strip::Long(mm) if !(mm > 0.0 && mm.is_finite())) {
                return self.wire_err(s, format!("'{s}': a length over 0"));
            }
            if out[side].replace(strip).is_some() {
                return self.wire_err(s, format!("'{s}': this end of it is stripped already"));
            }
        }
        let mut spares = [None, None];
        for (k, strip) in out.iter().enumerate() {
            let Some(Strip::At(at, _)) = strip else { continue };
            // What is written from that end on to the first place the wire goes to.
            let from_end: Vec<usize> = if k == 0 { (0..written.len()).collect() } else { (0..written.len()).rev().collect() };
            let near: Vec<usize> = from_end.into_iter().take_while(|&i| ["strip", "spare", "length"].iter().any(|h| is(&written[i], h))).collect();
            let strip = near.iter().position(|&i| written[i].head_args().is_some_and(|(h, a)| h == "strip" && a[0].sym() == Some(["from", "to"][k])));
            // (Past a hold its jacket has no slack to take.)
            let nearer = if self.same_hold(loom, at).is_some() { near.len() } else { strip.unwrap_or(0) };
            for &i in near[..nearer].iter().filter(|&&i| is(&written[i], "spare")) {
                let Some((_, [mm])) = written[i].head_args() else { continue };
                let mm = self.millimetres(mm, "a spare", true)?;
                if spares[k].replace(mm).is_some() {
                    return self.wire_err(&written[i], format!("'{}': the loose cores there have their spare already", written[i]));
                }
                left[i] = false;
            }
        }
        *steps = written.into_iter().zip(left).filter_map(|(s, left)| left.then_some(s)).collect();
        Ok((out, spares))
    }

    /// A jacket stripped at a hold that its wire goes through ends just past that: on which side of it, the wire's way on from
    /// there says.
    pub(super) fn strips_held(&mut self, r: &mut Run, loom: &Loom) -> R<()> {
        for (k, end) in ["from", "to"].into_iter().enumerate() {
            let Some(Strip::At(at, said)) = r.jackets[k].as_ref().map(|j| j.strip.clone()) else { continue };
            let Some(h) = self.same_hold(loom, &at) else { continue };
            let next = if k == 0 { r.steps.first() } else { r.steps.last() };
            if !matches!(next, Some(Way::Held(n)) if *n == h) {
                let which = ["first", "last"][k];
                return Err(self.err_hint(
                    &said,
                    format!("wire '{}' is stripped at {}, which is not the {which} place on its way", r.name, loom.holds[h].name),
                    Some(format!("(strip {end} HOLD) is for the hold its loose cores begin at: name that {which} in its way, or strip it by length, (strip {end} 40mm)")),
                ));
            }
            let [middle, _, _, z] = loom.holds[h].stood;
            let on = self.stops(r, loom, k).get(1).copied().unwrap_or(r.spots[1 - k]);
            let along = |p: V3| v3::direction(v3::sub(p, middle)).map_or(0.0, |d| v3::dot(d, z));
            // (Where it goes on square to the hold, its pins say it.)
            let out = if along(on).abs() > 0.05 { -along(on) } else { along(r.spots[k]) };
            r.jackets[k].as_mut().expect("it is stripped").strip = Strip::Held(Past { at, out: out.signum(), place: None }, said);
        }
        Ok(())
    }

    /// The end `k` of a cable whose cores go to `side`. Where they go to one port and nothing is stripped, it is the cable's
    /// own. Else the jacket ends where `strip` says: at a frame, or so long before the port most of them go to.
    pub(super) fn ended(&mut self, c: &Sexp, name: &str, made: &Read, k: usize, side: &Side, strip: Option<Strip>) -> R<Ended> {
        // Each port with what goes there.
        let mut ports: Vec<Vec<&(String, Terminal, At)>> = Vec::new();
        for s in side {
            match ports.iter_mut().find(|p| (&p[0].1.part, &p[0].1.on) == (&s.1.part, &s.1.on)) {
                Some(p) => p.push(s),
                None => ports.push(vec![s]),
            }
        }
        let called = |p: &Vec<&(String, Terminal, At)>| if side.len() > 1 { format!("{}/{}", p[0].1.part, p[0].1.on) } else { p[0].2.end.to_string() };
        let rides = match &ports[0][..] {
            [one] if side.len() == 1 => self.ridden(&one.1, &one.2.end),
            several => several[0].1.behind(),
        };
        let said = ports.iter().map(called).collect::<Vec<_>>().join(" and ");
        // Those most go to: in the middle of their pins, square to the port.
        let most = ports.iter().map(Vec::len).max().unwrap_or(0);
        ports.retain(|p| p.len() == most);
        let there: Vec<&At> = ports.iter().flatten().map(|s| &s.2).collect();
        if there.is_empty() {
            return self.wire_err(c, format!("wire '{name}' has an end where no core goes anywhere"));
        }
        let at = self.pin_middle(&there.iter().map(|p| p.at).collect::<Vec<_>>());
        let zero = self.g.constant(0.0);
        let lead = |t: &Terminal| t.port.as_ref().and_then(|p| p.lead).unwrap_or(zero);
        let end = ["from", "to"][k];
        let Some(strip) = strip else {
            if most == side.len() {
                let pins = side
                    .iter()
                    .map(|(core, _, pin)| match made.core(core) {
                        Some(own) => Pinned::of(&own.0, pin.end.clone(), pin.at),
                        None => {
                            let radius = made.make.flat.map_or(made.make.radius, |[_, thick]| 0.5 * thick);
                            let copper = made.make.size.map_or(0.5 * radius, Size::radius);
                            Pinned { end: pin.end.clone(), at: pin.at, radius, copper: (!made.make.cores.is_empty()).then(|| copper.min(radius)) }
                        }
                    })
                    .collect();
                return Ok(Ended { at: (at, lead(&ports[0][0].1)), said, on: ports[0][0].1.end(), rides, loose: Vec::new(), jacket: None, pins });
            }
            return Err(self.err_hint(
                c,
                format!("the cores of wire '{name}' part to different ports, and nothing says where its jacket ends"),
                Some(format!("(strip {end} 40mm): that much of each core is loose, straight out from the ports; or (strip {end} FRAME), where the jacket ends")),
            ));
        };
        if made.make.cores.len() < 2 {
            return self.wire_err(c, format!("wire '{name}' is one core: it has no jacket to strip off others"));
        }
        // Worked out where the model loads, and carried from there as the ports go.
        let first = side[0].2.at;
        if side.iter().any(|s| !self.together(&first, &s.2.at)) {
            return Err(self.err_hint(
                c,
                format!("the cores of wire '{name}' go to ports that move apart ({said}), and past their jacket they lie on one part"),
                Some("bring each to a port on what the others ride, and wire on from there through a cable chain".into()),
            ));
        }
        if let Strip::At(at, said) | Strip::Held(Past { at, .. }, said) = &strip
            && !self.together(&first, at)
        {
            return Err(self.err(said, format!("the jacket of wire '{name}' ends at '{said}', which moves against the ports its cores go to")));
        }
        let on = (self.moves(&first) || self.slider_moves(&first)).then(|| self.carried(&first));
        // Round the jacket's middle in the make's order.
        let order = &made.make.cores;
        let widest = order.iter().filter_map(|n| made.core(n)).map(|m| ink_route::stands(m.0.radius)).fold(0.0, f64::max);
        let round = widest / (std::f64::consts::PI / order.len() as f64).sin();
        let (mut loose, mut places) = (Vec::new(), Vec::new());
        for (core, t, pin) in side {
            let Some(own) = made.core(core) else {
                return Err(self.err_hint(
                    c,
                    format!("the make of wire '{name}' says nothing of its core '{core}' alone, which is loose past the jacket"),
                    Some("(vec \"core\" MAKE) in the make, for every core, or (vec \"core\" \"2\" MAKE) for that one".into()),
                ));
            };
            places.push(order.iter().position(|n| n == core).expect("the make has it") as f64 / order.len() as f64);
            let there = self.at_start(&pin.at);
            let spot = self.numbers(c, there.t)?;
            loose.push(Loose {
                side: k,
                core: core.clone(),
                made: own.clone(),
                ends: [(at, zero), (pin.at, lead(t))],
                to: pin.end.clone(),
                spot,
                into: Vec::new(),
                on,
                length: None,
                most: None,
                spare: None,
            });
        }
        let faces = ports.iter().map(|p| p[0].1.at).collect();
        Ok(Ended {
            at: (at, zero),
            said: said.clone(),
            on: ports[0][0].1.end(),
            rides,
            loose,
            jacket: Some(Jacket { strip, at, faces, said, round, places, nearer: 0.0 }),
            pins: Vec::new(),
        })
    }

    /// Ends each jacket of `r` that is stripped, and cuts the cores past it, for where those stand on their contacts now.
    pub(super) fn jackets_end(&mut self, r: &mut Run) -> R<()> {
        for k in 0..2 {
            let Some(jacket) = &r.jackets[k] else { continue };
            let mut loose: Vec<&mut Loose> = r.loose.iter_mut().filter(|l| l.side == k).collect();
            r.ends[k].0 = self.jacket_ends(&r.c, &r.name, ["from", "to"][k], jacket, &mut loose)?;
        }
        Ok(())
    }

    fn jacket_ends(&mut self, c: &Sexp, name: &str, end: &str, jacket: &Jacket, loose: &mut [&mut Loose]) -> R<Xf> {
        let on = loose.first().and_then(|l| l.on);
        let mut pins = Vec::new();
        for l in loose.iter() {
            let there = self.at_start(&l.ends[1].0);
            pins.push((self.numbers(c, there.t)?, self.const_of(c, l.ends[1].1)? + leaves(&l.made)));
        }
        let (middle, axes) = match &jacket.strip {
            // Whichever way it is turned, the wire comes from the side its cores do not go to.
            Strip::At(at, said) => {
                let at = self.at_start(at);
                let (from, axes) = self.hold_at(said, &at)?;
                let on = pins.iter().map(|(p, _)| v3::dot(v3::sub(*p, from), axes[2])).sum::<f64>();
                (from, if on > 0.0 { [axes[0], v3::scale(axes[1], -1.0), v3::scale(axes[2], -1.0)] } else { axes })
            }
            // Where in the hold is not known at first: then toward its pins.
            Strip::Held(past, said) => {
                let at = self.at_start(&past.at);
                let (from, axes) = self.hold_at(said, &at)?;
                let [x, y, z] = past.place.unwrap_or_else(|| {
                    let pins = v3::scale(pins.iter().fold([0.0; 3], |sum, (p, _)| v3::add(sum, *p)), 1.0 / pins.len() as f64);
                    let [x, y, z] = axes.map(|a| v3::dot(v3::sub(pins, from), a));
                    [x, y, past.out * z.abs().max(x.hypot(y)).max(1.0)]
                });
                let end = v3::add(from, v3::add(v3::scale(axes[0], x), v3::add(v3::scale(axes[1], y), v3::scale(axes[2], z))));
                (end, if past.out > 0.0 { [axes[0], v3::scale(axes[1], -1.0), v3::scale(axes[2], -1.0)] } else { axes })
            }
            Strip::Long(_) => {
                let at = self.at_start(&jacket.at);
                let (middle, mut axes) = self.hold_at(c, &at)?;
                if jacket.faces.len() > 1 {
                    // Out from between them, where they face much the same way.
                    let mut faces = Vec::new();
                    for f in &jacket.faces {
                        let port = self.at_start(f);
                        faces.push(self.hold_at(c, &port)?.1[2]);
                    }
                    let out = v3::direction(faces.iter().fold([0.0; 3], |s, f| v3::add(s, *f)));
                    let Some(out) = out.filter(|out| faces.iter().all(|f| v3::dot(*f, *out) > ALIKE)) else {
                        return Err(self.err_hint(
                            c,
                            format!("the cores of wire '{name}' go to ports that face different ways, as many to one as to another ({}): how long they are does not say which way its jacket comes", jacket.said),
                            Some(format!("(strip {end} FRAME): where the jacket ends")),
                        ));
                    };
                    let across = v3::sub(axes[0], v3::scale(out, v3::dot(axes[0], out)));
                    let across = v3::direction(across).unwrap_or(axes[1]);
                    axes = [across, v3::cross(out, across), out];
                }
                (middle, axes)
            }
        };
        // Turned as one to where they go.
        let stands = |place: f64, turn: usize| {
            let a = std::f64::consts::TAU * (place + turn as f64 / TURNS as f64);
            v3::add(middle, v3::add(v3::scale(axes[0], jacket.round * a.cos()), v3::scale(axes[1], jacket.round * a.sin())))
        };
        let far = |turn: usize| jacket.places.iter().zip(&pins).map(|(i, (p, _))| v3::norm(v3::sub(stands(*i, turn), *p)).powi(2)).sum::<f64>();
        let turn = (0..TURNS).min_by(|&a, &b| far(a).total_cmp(&far(b)).then(a.cmp(&b))).expect("a turn");
        // Each core cut to its own way: straight as it leaves the jacket and at its pin, and between those over in an S. The
        // jacket ends as far out as the one with the longest way reaches.
        let ways: Vec<(f64, f64, f64)> = jacket
            .places
            .iter()
            .zip(&pins)
            .map(|(i, (pin, straight))| {
                let to = v3::sub(*pin, stands(*i, turn));
                let up = v3::dot(to, axes[2]);
                (up, v3::norm(v3::sub(to, v3::scale(axes[2], up))), *straight)
            })
            .collect();
        let mut ahead = 0.0;
        if let &Strip::Long(mm) = &jacket.strip {
            let least = ways.iter().map(|(_, aside, straight)| straight + S.sqrt() * aside).fold(0.0, f64::max);
            if least >= mm {
                return Err(self.err(
                    c,
                    format!("wire '{name}' has {mm} mm of loose core, and its cores need {:.0} mm to reach aside: strip that or more, or say where its jacket ends, (strip {end} FRAME)", least.floor() + 1.0),
                ));
            }
            let reach = |(up, aside, straight): &(f64, f64, f64)| up + straight + 0.5 * ((mm - straight) + ((mm - straight).powi(2) - S * aside * aside).sqrt());
            ahead = ways.iter().map(reach).fold(f64::INFINITY, f64::min) - jacket.nearer;
            for ((up, aside, straight), l) in ways.iter().zip(loose.iter_mut()) {
                let free = ahead - up - straight;
                if free <= 0.0 {
                    return Err(self.err(
                        c,
                        format!(
                            "the pins of wire '{name}' stand too far one behind another for {mm} mm of loose core: strip more, or say where its jacket ends, (strip {end} FRAME)"
                        ),
                    ));
                }
                // (Where that comes out longer it is a short way far aside, and all of it is needed.)
                l.length = Some((straight + free + 0.25 * S * aside * aside / free).min(mm));
                l.most = Some(mm);
            }
        }
        let out = |p: V3| v3::add(p, v3::scale(axes[2], ahead));
        for (place, l) in jacket.places.iter().zip(loose.iter_mut()) {
            // It leaves the jacket the other way than the wire.
            let start = self.placed_at(out(stands(*place, turn)), [axes[0], v3::scale(axes[1], -1.0), v3::scale(axes[2], -1.0)]);
            let start = on.map_or(start, |on| self.compose(&start, &on));
            l.ends[0] = (start, self.g.constant(leaves(&l.made)));
        }
        let at = self.placed_at(out(middle), axes);
        Ok(on.map_or(at, |on| self.compose(&at, &on)))
    }

    /// A placement as it stands where the model loads.
    fn at_start(&mut self, x: &Xf) -> Xf {
        if self.moves(x) || self.slider_moves(x) { self.as_loaded(x) } else { *x }
    }

    pub(super) fn hold_at(&mut self, e: &Sexp, f: &Xf) -> R<(V3, [V3; 3])> {
        let at = self.numbers(e, f.t)?;
        let mut axes = [[0.0; 3]; 3];
        for (k, axis) in axes.iter_mut().enumerate() {
            *axis = self.numbers(e, std::array::from_fn(|i| f.r[i][k]))?;
        }
        Ok((at, axes))
    }

    pub(super) fn placed_at(&mut self, at: V3, axes: [V3; 3]) -> Xf {
        let mut f = self.identity();
        for i in 0..3 {
            f.t[i] = self.g.constant(at[i]);
            for k in 0..3 {
                f.r[i][k] = self.g.constant(axes[k][i]);
            }
        }
        f
    }
}

impl Doc {
    /// Lays the loose cores of every wire among what is `near`, those past one end of a jacket together on what they ride:
    /// before any jacket, as where that ends is known. Each keeps what its wiring is kept clear by (`gaps`) from all but
    /// those beside it.
    pub(super) fn cores_laid(&mut self, loom: &mut Loom, near: &[Near], gaps: &[f64]) -> R<Vec<Vec<Laid>>> {
        let mut out: Vec<Vec<Laid>> = Vec::new();
        let mut before: Vec<(f64, Laid, Option<Carried>)> = Vec::new();
        // The parts, as each of what they ride sees them.
        let mut seen: Vec<(Option<Xf>, Vec<(String, NodeId, f64)>)> = Vec::new();
        for (k, &gap) in gaps.iter().enumerate() {
            let mut laid = Vec::new();
            for side in 0..2 {
                let Some(on) = loom.runs[k].loose.iter().find(|l| l.side == side).map(|l| l.on) else { continue };
                let (c, rider) = (loom.runs[k].c.clone(), self.rigid_in(&loom.runs[k].rides[side].to_string()));
                let parts = match seen.iter().position(|s| s.0 == on) {
                    Some(k) => k,
                    None => {
                        let parts = self.near_kept(&c, near, on, &rider)?;
                        seen.push((on, parts));
                        seen.len() - 1
                    }
                };
                let mut bigger = Vec::new();
                for (path, node, theirs) in &seen[parts].1 {
                    let mm = self.g.constant(theirs.max(gap));
                    let grown = self.g.sub(*node, mm);
                    self.placed_labels.entry(grown).or_insert_with(|| path.clone());
                    bigger.push((path.clone(), grown));
                }
                let mut cores = Vec::new();
                for (theirs, l, there) in &before {
                    cores.push(Near::Laid(String::new(), self.wire_grown(&c, l, theirs.max(gap))?, there.clone(), 0.0));
                }
                let mut all: Vec<NodeId> = bigger.iter().map(|b| b.1).collect();
                all.extend(self.near_seen(&c, &cores, on, &rider)?.into_iter().map(|s| s.1));
                let mut settled = self.cores_settled(loom, &loom.runs[k], side, &bigger, &all)?;
                // Where a length was said the jacket ends as near its pins as they need: what one lacks among all that is in
                // its way, it is to be nearer by.
                for _ in 0..NEARER {
                    let r = &mut loom.runs[k];
                    let lacks = settled.wires.iter().filter(|l| !l.refused.is_empty()).map(|l| l.lacks).try_fold(0.0, |most: f64, l| Some(most.max(l?)));
                    let Some(jacket) = r.jackets[side].as_mut().filter(|j| matches!(j.strip, Strip::Long(_))) else { break };
                    let Some(lacks) = lacks.filter(|mm| *mm > 0.0) else { break };
                    let was = jacket.nearer;
                    jacket.nearer += 1.2 * lacks;
                    let nearer = match self.jackets_end(r) {
                        Ok(()) => self.cores_settled(loom, &loom.runs[k], side, &bigger, &all).ok(),
                        Err(_) => None,
                    };
                    let lie = nearer.as_ref().is_some_and(lie);
                    settled = match nearer {
                        Some(nearer) if lie || nearer.wires.iter().any(|l| l.lacks.is_some()) => nearer,
                        // (It is no length that they lack: what was wrong is said of where it ended.)
                        _ => {
                            let r = &mut loom.runs[k];
                            r.jackets[side].as_mut().expect("it has one").nearer = was;
                            self.jackets_end(r)?;
                            break;
                        }
                    };
                }
                // What is said of a wire that would do for one that is loose past a jacket. (Where a length was said, nearer
                // its pins was tried.)
                let long = matches!(loom.runs[k].jackets[side], Some(Jacket { strip: Strip::Long(_), .. }));
                let end = ["from", "to"][side];
                for l in settled.wires.iter_mut().filter(|l| !l.faced) {
                    let hint = match l.lacks {
                        _ if long => "turn what it goes to so that its pins face the cable, or give its cores more room there".into(),
                        Some(mm) => {
                            let spare = loom.runs[k].loose.iter().find(|l| l.side == side).and_then(|l| l.spare).unwrap_or(0.0) + mm;
                            format!(
                                "it lies with {mm} mm more of it loose: (spare {spare}) between its strip and that end, or end its jacket that much farther from its pins, (strip {end} FRAME)"
                            )
                        }
                        None => format!("end its jacket elsewhere, (strip {end} FRAME), or say how much of the longest core is loose, (strip {end} MM)"),
                    };
                    l.refused.iter_mut().for_each(|no| no.why_mut().hint = Some(hint.clone()));
                }
                before.extend(settled.wires.iter().filter(|l| l.refused.is_empty()).map(|l| (gap, l.clone(), on.map(|x| (x, rider.clone())))));
                laid.extend(settled.wires);
            }
            out.push(laid);
        }
        Ok(out)
    }

    /// Lets the cores past one end of `r`'s jacket go among `all`, that end where it is now. What they go into is one of `parts`,
    /// which are among those.
    fn cores_settled(&mut self, loom: &Loom, r: &Run, side: usize, parts: &[(String, NodeId)], all: &[NodeId]) -> R<Settled> {
        let of: Vec<&Loose> = r.loose.iter().filter(|l| l.side == side).collect();
        let mut asks = Vec::new();
        for l in &of {
            let into = parts.iter().filter_map(|(path, node)| Some((*node, l.into.iter().find(|i| i.body == *path)?.face))).collect();
            let part = self.bare_on(loom, &l.to);
            let part = parts.iter().filter(|(path, _)| part.as_ref().is_some_and(|p| within(path, p))).map(|p| p.1).collect();
            let mut ends = l.ends;
            for end in &mut ends {
                end.0 = self.at_start(&end.0);
            }
            let make = &l.made.0;
            asks.push(Ask {
                barred: None,
                name: format!("{}' core '{}", r.name, l.core),
                ends,
                radius: make.radius,
                gap: 0.0,
                between: Default::default(),
                bend: make.bend,
                weight: make.weight,
                ei: make.ei,
                steps: l.spare.map(Step::Spare).into_iter().collect(),
                length: l.length,
                fixed: Fixed::default(),
                bare: [false; 2],
                into: [Vec::new(), into],
                part: [Vec::new(), part],
                deep: [0.0; 2],
                on: ["the end of its jacket".into(), l.to.to_string()],
            });
        }
        let mut all = all.to_vec();
        // (They ride one part and are laid on it once, as a guided stretch is.)
        if self.drawing.is_some() {
            self.sliders_held(&mut asks, &mut [], all.iter_mut());
        }
        let most: Vec<Ask> = asks.iter().zip(&of).map(|(a, l)| Ask { length: l.most, ..a.clone() }).collect();
        let shorter = of.iter().any(|l| l.length != l.most);
        // They lie on each other where they leave the jacket: none is held off those beside it.
        let settled = self.wires_settled(&r.c, asks, Vec::new(), Vec::new(), &all, &[]);
        // Each is cut to its own way by a rule of thumb. Where they find no rest so, as long as was said they may be.
        if shorter && !settled.as_ref().is_ok_and(lie) {
            let longer = self.wires_settled(&r.c, most, Vec::new(), Vec::new(), &all, &[]);
            if longer.as_ref().is_ok_and(|l| lie(l) || l.wires.iter().any(|l| l.lacks.is_some())) {
                return longer.map_err(said_anew);
            }
        }
        settled.map_err(said_anew)
    }
}

fn lie(s: &Settled) -> bool {
    s.wires.iter().all(|l| l.refused.is_empty())
}

impl Run {
    /// How much longer than its jacket the wire is, by the cores past each end of it: `laid`, in the order of `loose`.
    pub(super) fn past(&self, laid: &[Laid]) -> f64 {
        self.past_end(0, laid) + self.past_end(1, laid)
    }

    pub(super) fn past_end(&self, side: usize, laid: &[Laid]) -> f64 {
        self.loose.iter().zip(laid).filter(|(c, _)| c.side == side).map(|(_, l)| l.length).fold(0.0, f64::max)
    }

    /// A loose core's body, as an instance of its wiring.
    pub(super) fn core_said(&self, l: &Loose) -> String {
        format!("{}.{}-{}", self.name, l.core, ["from", "to"][l.side])
    }
}
