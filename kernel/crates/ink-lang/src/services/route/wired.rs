//! What `(wiring ...)` asks of the solver (build/wiring.rs), and what it is given back: wires by where they end, what
//! holds them on their way and how long they are, settled as the loose wires of `route_loose` are.
pub(crate) use super::holds::Place;
use super::holds::{Given, Hold, Lay, Leg, hull};
use super::solids::Solid;
use super::*;

#[derive(Clone)]
pub(crate) struct Ask {
    pub(crate) name: String,
    /// Each end as it is placed, z the way the wire leaves, and how far it is held straight.
    pub(crate) ends: [(Xf, NodeId); 2],
    pub(crate) radius: f64,
    /// How far it is kept from all else, mm.
    pub(crate) gap: f64,
    /// The parts it goes between: where nothing holds it, it settles with those that go there too, and goes round the others.
    pub(crate) between: [String; 2],
    pub(crate) bend: f64,
    /// Grams a metre, and N mm^2 at least and at most.
    pub(crate) weight: f64,
    pub(crate) ei: [f64; 2],
    pub(crate) steps: Vec<Step>,
    pub(crate) length: Option<f64>,
    /// What of it the model fixes.
    pub(crate) fixed: Fixed,
    /// Which of its ends is only where its jacket stops: on nothing, so no slack is left there as at a terminal.
    pub(crate) bare: [bool; 2],
    /// The very bodies each end goes into: it may touch them there for as long as it is held straight, or only at the face it
    /// stands on, and nothing else.
    pub(crate) into: [Vec<(NodeId, bool)>; 2],
    /// All of the part that a bare end is on.
    pub(crate) part: [Vec<NodeId>; 2],
    /// How far those reach along it, where that is more than it is held straight for.
    pub(crate) deep: [f64; 2],
    /// Why it is not to be laid, where that is known already: a hold of it is in its way.
    pub(crate) barred: Option<InkError>,
    /// What each end is on, in its author's words: nothing where the wire goes on there.
    pub(crate) on: [String; 2],
}

#[derive(Clone)]
pub(crate) enum Step {
    /// Laid through here, then let go.
    Through(V3),
    /// One of the holds.
    Held(usize),
    Spare(f64),
    Stretch(f64),
}

#[derive(Clone)]
pub(crate) struct AskHold {
    pub(crate) name: String,
    pub(crate) at: V3,
    /// Across the wires, off the face it stands on, and along them.
    pub(crate) axes: [V3; 3],
    pub(crate) grip: Option<f64>,
    pub(crate) face: Option<f64>,
    pub(crate) wide: Option<f64>,
    /// The wires whose places in it are known already.
    pub(crate) seats: Vec<(String, Place)>,
    /// What a tie round its wires goes round as well, where it has one.
    pub(crate) tie: Option<Vec<[f64; 2]>>,
    /// The part it is, placed: none for a place on a bigger one.
    pub(crate) parts: Vec<NodeId>,
}

impl AskHold {
    /// It as the solver has it, the one of this number of those these wires go through.
    fn of(self, h: usize, given: &[Given]) -> Hold {
        let widest = given.iter().filter(|w| w.through.contains(&h)).map(|w| w.kind.radius).fold(0., f64::max);
        Hold {
            name: self.name,
            drawn: if self.tie.is_some() { "tie".into() } else { String::new() },
            at: self.at,
            axes: self.axes,
            grip: self.grip.unwrap_or(GRIP * widest),
            grips: self.grip.is_some(),
            face: self.face,
            wide: self.wide.unwrap_or(f64::INFINITY),
            rows: Vec::new(),
            seats: self.seats,
            deck: self.tie.unwrap_or_default(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Laid {
    pub(crate) clamped: Vec<loose::Clamped>,
    pub(crate) node: NodeId,
    path: Vec<Piece>,
    radius: f64,
    /// The straight of it at each end, and in each hold it goes through.
    pub(crate) at: [crate::wiring::Straight; 2],
    pub(crate) held: Vec<[V3; 2]>,
    pub(crate) length: f64,
    /// The tightest it bends, where it does.
    pub(crate) tightest: f64,
    /// Why it does not lie, by its stretches. Then all else here is of a guess.
    pub(crate) refused: Vec<Unlaid>,
    /// How much longer it is to be, mm, where it was tried and lies so.
    pub(crate) lacks: Option<f64>,
    /// What stands at one of its ends leaves it no way out there.
    pub(crate) faced: bool,
    /// How far it came to rest from each place it was laid through, in order.
    pub(crate) strays: Vec<f64>,
    /// What it is painted, where its wires lie side by side.
    pub(crate) paint: Option<Value>,
}

impl Laid {
    pub(crate) fn clear_at_load(&self, field: &Tape, ctx: &Ctx) -> bool {
        !self.path.is_empty() && self.path.iter().all(|&p| ink_route::shown_clear(field, ctx, p, self.radius, CELLS))
    }

    /// A moving field has no single path to thicken. Its straight
    /// ends each follow their own port, even for a clearance claim.
    pub(crate) fn moving(node: NodeId, wire: &crate::wiring::FreeWire) -> Self {
        let at = wire.ends.map(|(x, lead)| ([[0.; 3], [0., 0., lead]], Some(x)));
        Self {
            node,
            at,
            clamped: Vec::new(),
            path: Vec::new(),
            radius: wire.kind.radius,
            length: wire.length,
            tightest: f64::INFINITY,
            held: Vec::new(),
            refused: Vec::new(),
            lacks: None,
            faced: false,
            strays: Vec::new(),
            paint: None,
        }
    }

    /// Does it hang between ends that move apart?
    pub(crate) fn is_loop(&self) -> bool {
        self.at.iter().any(|(_, moves)| moves.is_some())
    }

    /// How far it runs before the first of its holds that `counts`, from each to the next and after the last, along itself:
    /// nothing of a loop, which is to hang free.
    pub(crate) fn runs(&self, counts: &[bool]) -> Vec<f64> {
        if self.is_loop() {
            return Vec::new();
        }
        // (A ribbon goes through no hold.)
        if self.path.is_empty() {
            return vec![self.length];
        }
        // A grip is straight, so its ends are on straight pieces.
        let along = |p: V3| {
            let mut before = 0.;
            let mut nearest = (f64::INFINITY, 0.);
            for piece in &self.path {
                let (way, long) = (sub(piece.b, piece.a), piece.length());
                let on = if piece.arc.is_some() || long <= 0. { 0. } else { (dot(sub(p, piece.a), way) / (long * long)).clamp(0., 1.) };
                let off = norm(sub(p, ink_core::v3::add(piece.a, scale(way, on))));
                if off < nearest.0 {
                    nearest = (off, before + on * long);
                }
                before += long;
            }
            nearest.1
        };
        let grips = self.held.iter().zip(counts).filter(|(_, counts)| **counts).map(|(h, _)| h.map(along));
        let (starts, ends): (Vec<f64>, Vec<f64>) = grips.map(|[a, b]| (a.min(b), a.max(b))).unzip();
        starts.into_iter().chain([self.length]).zip([0.].into_iter().chain(ends)).map(|(to, from)| (to - from).max(0.)).collect()
    }

    /// This many of its radii aside, square to it as nearly as one way is all along.
    pub(crate) fn beside(&self, radii: f64) -> V3 {
        let ways: Vec<(V3, f64)> = self.path.iter().map(|p| sub(p.b, p.a)).filter(|d| norm(*d) > 0.).map(|d| (unit(d), norm(d))).collect();
        let along = |way: &V3| ways.iter().map(|(d, mm)| mm * dot(*d, *way).powi(2)).sum::<f64>();
        let sides = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [1., 1., 0.], [1., -1., 0.], [1., 0., 1.], [1., 0., -1.], [0., 1., 1.], [0., 1., -1.]].map(unit);
        let best = sides.into_iter().min_by(|a, b| along(a).total_cmp(&along(b))).expect("there are nine");
        scale(best, radii * self.radius)
    }

    /// How much room there is between it and another wire as both were laid, and where, if that is under `most`: 0 where they
    /// touch, less where one lies in the other. Of a wire that moves, or a flat cable, there is no line to tell it by.
    pub(crate) fn room(&self, other: &Laid, most: f64) -> Option<(f64, V3)> {
        let thick = self.radius + other.radius;
        let (apart, at) = ink_route::nearest(&self.path, &other.path, most + thick)?;
        let room = apart - thick;
        Some((if room > -solids::TOUCH { room.max(0.0) } else { room }, at))
    }

    /// A flat cable: its shape and what that is painted are all there is of it.
    pub(crate) fn flat(node: NodeId, paint: Value, length: f64, tightest: f64, radius: f64, at: [[V3; 2]; 2]) -> Laid {
        Laid {
            node,
            clamped: Vec::new(),
            path: Vec::new(),
            radius,
            at: at.map(|at| (at, None)),
            held: Vec::new(),
            length,
            tightest,
            refused: Vec::new(),
            lacks: None,
            faced: false,
            strays: Vec::new(),
            paint: Some(paint),
        }
    }
}

/// The wires as they lie, and each tie round them: its frame, by its rows, and its shape there.
pub(crate) struct Settled {
    pub(crate) wires: Vec<Laid>,
    pub(crate) ties: Vec<Tied>,
}

pub(crate) struct Tied {
    /// The hold it is of, or which of the ties asked for.
    pub(crate) of: Result<usize, usize>,
    pub(crate) frame: Value,
    pub(crate) shape: Value,
    /// It as it stands.
    pub(crate) node: NodeId,
}

/// How a moving body comes to where it is seen: the box it is in as it is made, and the placements that take it on from there,
/// each as it is or back out of it.
pub(crate) struct Goes {
    pub(crate) steps: Vec<([Tape; 12], bool)>,
    pub(crate) shape: [I; 3],
    /// The box over each stretch of the motion asked so far: the placements may be long to work out, and every wire asks.
    pub(crate) seen: std::sync::Mutex<FxMap<[u64; 2], [I; 3]>>,
}

impl Goes {
    /// The box it stays in over this stretch of the motion.
    pub(crate) fn over(&self, ctx: &Ctx) -> [I; 3] {
        let (from, to) = ctx.t_span.unwrap_or((ctx.t, ctx.t));
        let key = [from.to_bits(), to.to_bits()];
        if let Some(seen) = self.seen.lock().unwrap().get(&key) {
            return *seen;
        }
        let mut sides = self.shape;
        for (x, back) in &self.steps {
            let x: [I; 12] = std::array::from_fn(|k| ink_core::eval::eval_interval_scope_once(&x[k], ctx, [I::point(0.0); 3]));
            let (r, t) = (|i: usize, j: usize| x[3 * i + j], &x[9..]);
            if *back {
                sides = std::array::from_fn(|k| ink_core::interval::sub_o(sides[k], t[k]));
            }
            // Each as far as it may be from the frame's own origin, and all of them no farther than the corner is.
            sides = std::array::from_fn(|k| {
                let row: [I; 3] = std::array::from_fn(|j| if *back { r(j, k) } else { r(k, j) });
                let corner = (1.0 + 1e-15) * norm(std::array::from_fn(|j| if row[j].lo == 0.0 && row[j].hi == 0.0 { 0.0 } else { sides[j].lo.abs().max(sides[j].hi.abs()) }));
                let each = (0..3).fold(I::point(0.0), |sum, j| ink_core::interval::add_o(sum, ink_core::interval::mul_o(row[j], sides[j])));
                I::new(each.lo.max(-corner), each.hi.min(corner))
            });
            if !*back {
                sides = std::array::from_fn(|k| ink_core::interval::add_o(sides[k], t[k]));
            }
        }
        self.seen.lock().unwrap().insert(key, sides);
        sides
    }
}

/// How long a wire is held straight in a hold that does not say, by its own radius.
const GRIP: f64 = 2.0;

/// How many times a motion is halved at most to see when a moving part is near a wire, and how many stretches of it are looked at
/// for one part and one wire: what is still open then is taken as near.
const HALVED: u32 = 24;
const LOOKS: usize = 1 << 13;
/// As many times where it is near, till it is blurred no more: a wire is laid round it as it stands in each of the stretches.
const FINE: u32 = 10;
/// The moments of a piece of the motion that are looked at, by their share of it.
const MOMENTS: [f64; 4] = [0.125, 0.375, 0.625, 0.875];
/// How much nearer (mm) a part may seem over a piece of its motion than it is.
const BLUR: f64 = 0.25;
/// A wire is shown to keep clear in pieces of so many mm.
const NEAR: f64 = 5.0;
/// Cells of space the clearance of a piece of wire over a stretch of the motion may take.
const CELLS: usize = 1 << 10;
/// How often a wire is laid again for what it would have been hit by.
const PASSES: u32 = 12;

impl Doc {
    /// Whether one wire lies in another, by their solids: a wire's end is cut flat, which its line and radius do not tell.
    pub(crate) fn wires_meet(&mut self, nodes: [NodeId; 2], laid: [&Laid; 2], ctx: &Ctx) -> bool {
        let [a, b] = laid.map(|l| solids::round(&l.path, l.radius));
        let both: [(f64, f64); 3] = std::array::from_fn(|i| (a[i].lo.max(b[i].lo), a[i].hi.min(b[i].hi)));
        both.iter().all(|(lo, hi)| lo < hi) && self.route_within((nodes[0], both.map(|(lo, hi)| I::new(lo, hi))), nodes[1], ctx).is_some()
    }

    /// A wire as it lies, thicker by this much all round: what is laid after it keeps that much farther from it.
    pub(crate) fn wire_grown(&mut self, e: &Sexp, l: &Laid, by: f64) -> R<NodeId> {
        if by <= 0. {
            return Ok(l.node);
        }
        if l.path.is_empty() {
            // A moving field, or a flat cable's, has no single path to draw again at a larger radius.
            let extra = self.g.constant(by);
            return Ok(self.g.sub(l.node, extra));
        }
        self.route_drawn(e, &l.path, l.radius + by)
    }

    /// Settles the wires among the parts, each a solid as it is placed, as clear of them and of each other as each asks, and of what
    /// is `loose`, wires laid before, as each of those asks too. `ties` are of wires, so far along the first. What goes by is laid
    /// clear of only where, and while, it comes near the way they lie: the rest is shown to keep away from it.
    pub(crate) fn wires_settled(
        &mut self,
        e: &Sexp,
        asks: Vec<Ask>,
        mut holds: Vec<AskHold>,
        ties: Vec<(Vec<usize>, f64)>,
        parts: &[NodeId],
        loose: &[(NodeId, f64)],
    ) -> R<Settled> {
        for h in &mut holds {
            h.parts.retain(|&n| !self.g.depends_on_t(n));
        }
        let mut nodes: Vec<NodeId> =
            parts.iter().chain(loose.iter().map(|l| &l.0)).filter(|p| !holds.iter().any(|h| h.parts.contains(p))).flat_map(|&p| self.route_parts(p, None)).collect();
        let mut seen = HashSet::new();
        nodes.retain(|n| seen.insert(*n));
        // Identical fields can come from different wires or coincide only after
        // fixing a slider or time. Keep the largest clearance any of them asks for.
        let mut asked = HashMap::new();
        for &(node, gap) in loose {
            for n in self.route_parts(node, None) {
                asked.entry(n).and_modify(|by: &mut f64| *by = by.max(gap)).or_insert(gap);
            }
        }
        let what = "wires among moving parts";
        let (moving, mut still): (Vec<NodeId>, Vec<NodeId>) = nodes.iter().partition(|n| self.g.depends_on_t(**n) && self.g.value_depends_on(**n, |v| v == Var::T));
        let union = self.reduce(BinOp::Min, &still);
        let ctx = self.load_scope(e, union, what)?;
        if moving.is_empty() {
            return self.settled_among(e, &asks, &holds, &ties, still, &asked, ctx);
        }
        let all = self.reduce(BinOp::Min, &nodes);
        let over = self.load_scope(e, all, what)?;
        let Some(span) = over.t_span else { return self.settled_among(e, &asks, &holds, &ties, nodes, &asked, over) };
        // A drawing already fixed its sliders. Do the same here after recording their
        // ranges, before substituting time, so the same motion has the same route key.
        // Keep the originals for their gaps, placements and names.
        let mut held = moving.clone();
        self.hold_route(&over, held.iter_mut());
        self.route_known(&held, &over);
        let mut moving: Vec<_> = moving.into_iter().zip(held).collect();
        moving.sort_by(|(a, x), (b, y)| {
            self.route_fps.1[x]
                .cmp(&self.route_fps.1[y])
                .then_with(|| asked.get(b).map(|g| g.to_bits()).cmp(&asked.get(a).map(|g| g.to_bits())))
                .then_with(|| self.route_named(*a).cmp(&self.route_named(*b)))
        });
        // It lies among them as they stand at load, too: that is where it is let go.
        let now = self.g.constant(ctx.t);
        for &(n, held) in &moving {
            let stands = self.g.subst(held, &[(Var::T, now)]);
            if let Some(label) = self.route_named(n) {
                self.placed_labels.entry(held).or_insert_with(|| label.clone());
                self.placed_labels.entry(stands).or_insert(label);
            }
            if let Some(&gap) = asked.get(&n) {
                asked.entry(stands).and_modify(|by| *by = by.max(gap)).or_insert(gap);
            }
            still.push(stands);
        }
        let mut by: Vec<(usize, (f64, f64))> = Vec::new();
        for _ in 0..PASSES {
            let (mut among, mut ctx) = (still.clone(), ctx.clone());
            for &(i, part) in &by {
                let (n, held) = moving[i];
                let piece = self.going_by(held, part, span);
                if let Some(&gap) = asked.get(&n) {
                    asked.entry(piece).and_modify(|by| *by = by.max(gap)).or_insert(gap);
                }
                among.push(piece);
                ctx = over.clone();
            }
            let guessed = self.guessed();
            let mut made = self.settled_among(e, &asks, &holds, &ties, among, &asked, ctx)?;
            // What comes near a guess of a wire tells nothing of the wire.
            if self.may_guess() && (self.drawing.is_none() || self.guessed() > guessed) {
                return Ok(made);
            }
            let Some(near) = self.near_while(e, &made.wires, &asks, &moving, &asked, &over)? else {
                // What goes by is not known, so no wire is laid.
                self.guessed_wires(made.wires.len());
                let none = self.g.constant(holds::unlaid());
                made.wires.iter_mut().for_each(|w| w.node = none);
                made.ties.iter_mut().for_each(|t| (t.shape, t.node) = (Value::Field(none, None), none));
                return Ok(made);
            };
            let mut more = false;
            for (n, part) in near {
                let within = |a: (f64, f64), b: (f64, f64)| b.0 <= a.0 && a.1 <= b.1;
                if !by.iter().any(|&(m, of)| m == n && within(part, of)) {
                    by.retain(|&(m, of)| m != n || !within(of, part));
                    by.push((n, part));
                    more = true;
                }
            }
            if !more {
                return Ok(made);
            }
        }
        let names = asks.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
        Err(self.err_hint(
            e,
            format!("wire {names} finds no rest that all of what goes by keeps clear of"),
            Some("hold it nearer to where the parts pass, or lead it another way through a frame, as a step".into()),
        ))
    }

    /// The part as it goes by over one piece of the motion, which all of the motion's t runs through.
    fn going_by(&mut self, n: NodeId, part: (f64, f64), span: (f64, f64)) -> NodeId {
        if part == span {
            return n;
        }
        let share = (part.1 - part.0) / (span.1 - span.0);
        let (t, slope, start) = (self.g.var(Var::T), self.g.constant(share), self.g.constant(part.0 - span.0 * share));
        let along = self.g.mul(slope, t);
        let along = self.g.add(start, along);
        let piece = self.g.subst(n, &[(Var::T, along)]);
        if let Some(label) = self.route_named(n) {
            self.placed_labels.entry(piece).or_insert(label);
        }
        piece
    }

    #[allow(clippy::too_many_arguments)]
    fn settled_among(
        &mut self,
        e: &Sexp,
        asks: &[Ask],
        holds: &[AskHold],
        ties: &[(Vec<usize>, f64)],
        mut nodes: Vec<NodeId>,
        asked: &HashMap<NodeId, f64>,
        ctx: Ctx,
    ) -> R<Settled> {
        let down = self.down_here(e)?;
        let mut given = self.wires_given(e, asks, holds)?;
        let barred = asks.iter().enumerate().filter_map(|(w, ask)| Some((w, ask.barred.clone()?))).collect();
        let ended: Vec<[[V3; 2]; 2]> = given.iter().map(|w| w.ends.each_ref().map(|(p, _)| [p.point, ink_core::v3::add(p.point, scale(p.exit, p.lead))])).collect();
        self.distinct_obstacles(&mut nodes, asked, &ctx);
        for (wire, ask) in given.iter_mut().zip(asks) {
            for (side, sign) in [1.0, -1.0].into_iter().enumerate() {
                let part: Vec<NodeId> = ask.part[side].iter().flat_map(|&n| self.route_parts(n, None)).collect();
                wire.part[side] = (0..nodes.len()).filter(|&k| part.iter().any(|n| self.route_alike(*n, nodes[k], &ctx))).collect();
                for &(own, face) in &ask.into[side] {
                    let own = self.route_parts(own, None);
                    let is = |n: &NodeId| own.iter().any(|&o| self.route_alike(o, *n, &ctx));
                    let mm = if face { 0.0 } else { wire.ends[side].0.lead.max(ask.deep[side]) } + ink_route::rim(wire.kind.radius) + ask.gap;
                    wire.enters.extend(nodes.iter().enumerate().filter(|(_, n)| is(n)).map(|(k, _)| (k, sign * mm)));
                }
            }
        }
        let solids = self.holding(e, holds, &ctx)?;
        let held: Vec<Hold> = holds.iter().cloned().enumerate().map(|(h, hold)| hold.of(h, &given)).collect();
        let wide = self.std_field("tie-wide", Vec::new(), e)?;
        let wide = self.const_of(e, wide)?;
        let ties: Vec<loose::Tie> = ties.iter().cloned().map(|(wires, mm)| loose::Tie { wires, at: Err(mm), wide }).collect();
        let stood: Vec<(V3, [V3; 3], f64)> = held.iter().map(|h| (h.at, h.axes, h.grip)).collect();
        let via = |stop: &loose::Stop| if let loose::Stop::Via(p) = stop { Some(*p) } else { None };
        let led: Vec<Vec<V3>> = given.iter().map(|w| w.legs.iter().flat_map(|l| l.stops.iter().filter_map(via)).collect()).collect();
        let (paths, tied, given, held) = self.route_let_go(e, given, held, solids, &ties, nodes, asked.clone(), ctx, down, Some(barred))?;
        // Where in each hold a wire lies, as it was packed there.
        let straight = |w: &Given, h: usize| -> [V3; 2] {
            let (at, axes, grip) = stood[h];
            let Value::Vec(hold) = &held[h] else { unreachable!("a hold is a list") };
            let Value::Vec(through) = &hold[1] else { unreachable!("and so is what goes through it") };
            let place = through.iter().find_map(|v| match v {
                Value::Vec(v) => match v.as_slice() {
                    [Value::Field(x, _), Value::Field(y, _), _, Value::Str(n)] if *n == w.called => Some([*x, *y].map(|n| self.g.as_const(n).expect("a number"))),
                    _ => None,
                },
                _ => None,
            });
            // (One it has no place in was refused.)
            let [x, y] = place.unwrap_or([0.; 2]);
            let on = |z: f64| std::array::from_fn(|i| at[i] + x * axes[0][i] + y * axes[1][i] + z * axes[2][i]);
            [on(-0.5 * grip), on(0.5 * grip)]
        };
        let lie: Vec<(f64, Vec<[V3; 2]>)> = given.iter().map(|w| (w.kind.radius, w.through.iter().map(|&h| straight(w, h)).collect())).collect();
        let mut drawn = Vec::new();
        let loose: Vec<(usize, Value)> = tied.iter().enumerate().filter_map(|(k, t)| Some((k, self.route_tie(t.as_ref()?)))).collect();
        let all = held.into_iter().enumerate().map(|(h, v)| (Ok(h), "hold-solids", v)).chain(loose.into_iter().map(|(k, v)| (Err(k), "loose-tie-solids", v)));
        for (of, word, value) in all.collect::<Vec<_>>() {
            drawn.extend(self.tie_drawn(e, of, word, value)?);
        }
        let wires = paths.into_iter().zip(ended).zip(lie).zip(led).map(|(((Lay { clamped, path, node, refused, lacks, faced }, at), (radius, held)), led)| Laid {
            clamped,
            node,
            length: ink_route::path_length(&path),
            tightest: path.iter().filter_map(|p| p.arc).map(|a| a.2).fold(f64::INFINITY, f64::min),
            strays: led.into_iter().map(|p| path.iter().map(|piece| piece.away(p)).fold(f64::INFINITY, f64::min)).collect(),
            path,
            radius,
            at: at.map(|line| (line, None)),
            held,
            refused,
            lacks,
            faced,
            paint: None,
        });
        Ok(Settled { wires: wires.collect(), ties: drawn })
    }

    /// Equal fields can have different nodes and different clearances. Keep the
    /// stricter one unless a parameter band can separate them.
    fn distinct_obstacles(&mut self, nodes: &mut Vec<NodeId>, asked: &HashMap<NodeId, f64>, ctx: &Ctx) {
        if ctx.p_spans.is_empty() {
            self.route_known(nodes, ctx);
            let gap = |n: &NodeId| asked.get(n).copied().unwrap_or(0.);
            nodes.sort_by(|a, b| {
                self.route_fps.1[a].cmp(&self.route_fps.1[b]).then_with(|| gap(b).total_cmp(&gap(a))).then_with(|| self.route_named(*a).cmp(&self.route_named(*b)))
            });
            nodes.dedup_by_key(|n| self.route_fps.1[n]);
        }
    }

    /// Whether these are one shape, as far as is known here.
    fn route_alike(&self, a: NodeId, b: NodeId, ctx: &Ctx) -> bool {
        a == b || ctx.p_spans.is_empty() && self.route_fps.1.get(&a).is_some_and(|f| self.route_fps.1.get(&b) == Some(f))
    }

    /// The parts that these holds are, as solids: one that is several holds once, with all of them.
    fn holding(&mut self, e: &Sexp, holds: &[AskHold], ctx: &Ctx) -> R<Vec<Solid>> {
        let mut solids: Vec<Solid> = Vec::new();
        for (h, hold) in holds.iter().enumerate() {
            for &node in &hold.parts {
                if let Some(known) = solids.iter_mut().find(|s| s.node == node) {
                    known.holds.push(h);
                    continue;
                }
                let name = hold.name.clone();
                let Some((lo, hi, _)) = self.bounded_at_load(e, &name, node, ctx)?.found else { continue };
                solids.push(Solid { name, holds: vec![h], node, bounds: std::array::from_fn(|i| I::new(lo[i], hi[i])), placed: true });
            }
        }
        Ok(solids)
    }

    /// A tie as std's `word` for it draws what it is given, and as it stands.
    fn tie_drawn(&mut self, e: &Sexp, of: Result<usize, usize>, word: &str, given: Value) -> R<Vec<Tied>> {
        let made = self.std_call(word, vec![given], e)?;
        let (Value::Vec(made), Value::Vec(stood)) = (made.clone(), self.std_call("stand-solids", vec![made], e)?) else {
            return Err(self.err(e, format!("std's {word} gives a list")));
        };
        let mut drawn = Vec::new();
        for (solid, stood) in made.iter().zip(stood.iter()) {
            let (Value::Vec(solid), Value::Vec(stood)) = (solid, stood) else { continue };
            let ([_, frame, shape], [_, there]) = (solid.as_slice(), stood.as_slice()) else { return Err(self.err(e, format!("std's {word} gives (vec KIND FRAME SHAPE)"))) };
            drawn.push(Tied { of, frame: frame.clone(), shape: shape.clone(), node: self.as_field(there.clone(), e)? });
        }
        Ok(drawn)
    }

    /// These holds as their wires are packed in them, before any is laid: the ties round those, and of each hold where a wire or
    /// its tie would be in the part that holds, or in one of `nodes`, why. A wire with no place in one is told so when it is laid.
    pub(crate) fn holds_tried(&mut self, e: &Sexp, asks: &[Ask], holds: &[AskHold], nodes: &[NodeId]) -> R<(Vec<Tied>, Vec<(usize, InkError)>)> {
        let given = self.wires_given(e, asks, holds)?;
        let ctx = self.load_ctx_for(&holds.iter().flat_map(|h| h.parts.iter().copied()).chain(nodes.iter().copied()).collect::<Vec<_>>());
        let parts = self.holding(e, holds, &ctx)?;
        let held: Vec<Hold> = holds.iter().cloned().enumerate().map(|(h, hold)| hold.of(h, &given)).collect();
        let mut out = vec![false; given.len()];
        let (places, rooms) = loop {
            match self.route_places(e, &given, &held, &out) {
                Ok(placed) => break placed,
                Err((w, no)) if out[w] => return Err(no),
                Err((w, _)) => out[w] = true,
            }
        };
        let values = self.holds_valued(&given, &held, &places, &rooms);
        let mut all =
            holds::Loom { wires: given, holds: held, solids: Vec::new(), places, nodes: nodes.to_vec(), asked: HashMap::new(), ctx, down: [0.0, 0.0, -1.0], each: true, out };
        let (mut ties, mut no) = (Vec::new(), Vec::new());
        for (h, value) in values.into_iter().enumerate() {
            // By itself: whether it stands in another is for when all is known that is round it.
            all.solids = parts.iter().filter(|s| s.holds.contains(&h)).cloned().collect();
            if !all.holds[h].drawn.is_empty() {
                let (name, ctx) = (all.holds[h].name.clone(), all.ctx.clone());
                all.solids.extend(self.route_solids(e, "hold-solids", value.clone(), &name, Some(h), &ctx)?);
                ties.extend(self.tie_drawn(e, Ok(h), "hold-solids", value)?);
            }
            no.extend(self.route_stands(e, &all, h..h + 1)?.into_iter().flat_map(|(of, no)| of.into_iter().map(move |w| (w, no.clone()))));
        }
        Ok((ties, no))
    }

    fn wires_given(&mut self, e: &Sexp, asks: &[Ask], holds: &[AskHold]) -> R<Vec<Given>> {
        let mut given = asks.iter().map(|ask| self.wire_given(e, ask, holds)).collect::<R<Vec<_>>>()?;
        self.wires_abreast(e, &mut given, holds)?;
        Ok(given)
    }

    /// Each wire's place in each of the holds as they are packed, before any is laid, and how much of it that grips. One that has
    /// none is told so when it is laid.
    pub(crate) fn wires_placed(&mut self, e: &Sexp, asks: &[Ask], holds: Vec<AskHold>) -> R<Vec<(f64, Vec<(String, Place)>)>> {
        let given = self.wires_given(e, asks, &holds)?;
        let holds: Vec<Hold> = holds.into_iter().enumerate().map(|(h, hold)| hold.of(h, &given)).collect();
        let mut out = vec![false; given.len()];
        let places = loop {
            match self.route_places(e, &given, &holds, &out) {
                Ok((places, _)) => break places,
                Err((w, no)) if out[w] => return Err(no),
                Err((w, _)) => out[w] = true,
            }
        };
        let of = |h: usize| places.iter().filter(|(k, _)| k.0 == h).map(|(k, p)| (given[k.1].called.clone(), p.0)).collect();
        Ok(holds.iter().enumerate().map(|(h, hold)| (hold.grip, of(h))).collect())
    }

    /// One wire as `route_loose_wire` gives it.
    fn wire_given(&mut self, e: &Sexp, ask: &Ask, holds: &[AskHold]) -> R<Given> {
        let mut ends = Vec::new();
        for (at, lead) in &ask.ends {
            let axis = |k: usize| Value::list((0..3).map(|i| Value::Field(at.r[i][k], None)).collect());
            let point = Value::list(at.t.map(|n| Value::Field(n, None)).to_vec());
            let (mut port, live) = self.route_port_value(e, &Value::list(vec![point, axis(2), Value::Field(*lead, None), axis(0)]))?;
            if self.ports_read_t(&live) {
                return Err(self.err_hint(
                    e,
                    format!("wire '{}' has an end that moves with t: a wire that crosses a moving joint is not laid yet", ask.name),
                    Some("end it on the side that stays, and wire the rest beside it".into()),
                ));
            }
            // It bends no nearer its end than its radius.
            port.lead = port.lead.max(ask.radius);
            ends.push((port, live));
        }
        let (mut legs, mut through) = (vec![Leg::default()], Vec::new());
        for step in &ask.steps {
            let leg = legs.last_mut().expect("a wire has a stretch");
            match step {
                Step::Through(p) => leg.stops.push(loose::Stop::Via(*p)),
                Step::Stretch(_) | Step::Spare(_) if leg.stretch.is_some() || leg.cut.is_some() || leg.tight => {
                    return Err(self.err(e, format!("wire '{}' gives a stretch more than one length or spare", ask.name)));
                }
                Step::Stretch(mm) => leg.stretch = Some(*mm),
                Step::Spare(mm) => {
                    (leg.cut, leg.tight) = ((*mm > 0.0).then_some(loose::Cut::Spare(*mm)), *mm == 0.0);
                }
                Step::Held(h) => {
                    if through.contains(h) {
                        return Err(self.err(e, format!("wire '{}' goes through {} twice: one hold has one place for it", ask.name, holds[*h].name)));
                    }
                    through.push(*h);
                    legs.push(Leg::default());
                }
            }
        }
        let last = legs.len() - 1;
        if let Some(mm) = ask.length {
            // What the others leave of it lies at one of its ends, the one with the longer way, where a builder leaves it:
            // slack between two clamps has nowhere to go.
            let free = |k: &usize| legs[*k].cut.is_none() && legs[*k].stretch.is_none() && !legs[*k].tight;
            let longer = |a: &usize, b: &usize| self.stretch(&ends, holds, &through, *a).total_cmp(&self.stretch(&ends, holds, &through, *b)).then(b.cmp(a));
            if let Some(k) = [0, last].into_iter().filter(free).max_by(longer).or_else(|| (1..last).filter(free).max_by(longer)) {
                legs[k].cut = Some(loose::Cut::To(mm));
            } else if legs.iter().all(|l| l.stretch.is_none()) {
                return Err(self.err(e, format!("wire '{}' says its (length MM) and the spare of every stretch: one of them follows from the rest", ask.name)));
            }
        }
        // A wire cut to a length has only that to share out: the other end is drawn as tight as it comes to rest.
        let slack = |k: usize| ask.length.is_none() && !ask.bare[k];
        (legs[0].bare, legs[last].bare) = if last == 0 { (ask.bare.contains(&true), ask.bare.contains(&true)) } else { ask.bare.into() };
        (legs[0].eased, legs[last].eased) = if last == 0 { (slack(0) && slack(1), slack(0) && slack(1)) } else { (slack(0), slack(1)) };
        for leg in legs.iter_mut().filter(|l| l.tight) {
            leg.eased = false;
        }
        let ends = <[_; 2]>::try_from(ends).unwrap_or_else(|_| unreachable!("a wire has two ends"));
        let kind = loose::Kind { radius: ask.radius, bend: ask.bend, ei: (ask.ei[0] * ask.ei[1]).sqrt(), weight: ask.weight };
        Ok(Given {
            name: format!("'{}'", ask.name),
            called: ask.name.clone(),
            fixed: ask.fixed.clone(),
            stock: String::new(),
            on: ask.on.clone(),
            also: Vec::new(),
            whole: Default::default(),
            look: None,
            ends,
            kind,
            gap: ask.gap,
            between: ask.between.clone(),
            legs,
            through,
            enters: Vec::new(),
            part: Default::default(),
        })
    }

    /// Wires laid through one place lie beside each other there, as they would in a hold.
    fn wires_abreast(&self, e: &Sexp, given: &mut [Given], holds: &[AskHold]) -> R<()> {
        // Each place a wire is laid through, by its wire, stretch and stop.
        let mut all: Vec<(usize, usize, usize, V3)> = Vec::new();
        for (w, wire) in given.iter().enumerate() {
            for (k, leg) in wire.legs.iter().enumerate() {
                all.extend(leg.stops.iter().enumerate().filter_map(|(s, stop)| if let loose::Stop::Via(p) = stop { Some((w, k, s, *p)) } else { None }));
            }
        }
        let mut turned = HashMap::new();
        for (n, &(.., at)) in all.iter().enumerate().filter(|(n, a)| !all[..*n].iter().any(|b| b.3 == a.3)) {
            let here: Vec<_> = all[n..].iter().filter(|a| a.3 == at).copied().collect();
            if here.len() < 2 {
                continue;
            }
            // Where each comes from and goes on to.
            let beside = |&(w, k, s, _): &(usize, usize, usize, V3)| {
                let (wire, stops) = (&given[w], &given[w].legs[k].stops);
                let place = |stop: &loose::Stop| match *stop {
                    loose::Stop::Via(p) | loose::Stop::Clip(p, _) => p,
                };
                let before = if s > 0 {
                    place(&stops[s - 1])
                } else if k > 0 {
                    holds[wire.through[k - 1]].at
                } else {
                    wire.ends[0].0.point
                };
                let after = stops.get(s + 1).map(place).unwrap_or_else(|| wire.through.get(k).map_or(wire.ends[1].0.point, |&h| holds[h].at));
                (before, after)
            };
            let ways: Vec<(V3, V3)> = here.iter().map(beside).collect();
            let along = ink_core::v3::direction(sub(ways[0].1, ways[0].0)).unwrap_or([1., 0., 0.]);
            let up = if along[2].abs() < 0.9 { [0., 0., 1.] } else { [0., 1., 0.] };
            let across = unit(cross(up, along));
            let axes = [across, cross(along, across), along];
            let place = Hold {
                name: String::new(),
                drawn: String::new(),
                at,
                axes,
                grip: 0.,
                grips: false,
                face: None,
                wide: f64::INFINITY,
                rows: Vec::new(),
                seats: Vec::new(),
                deck: Vec::new(),
            };
            let passing: Vec<holds::Passing> = here
                .iter()
                .zip(&ways)
                .map(|(&(w, ..), &(from, to))| holds::Passing {
                    name: &given[w].called,
                    radius: given[w].kind.radius,
                    way: if dot(sub(to, from), along) < 0. { -1. } else { 1. },
                    from: place.seen(from),
                    aside: place.seen(from)[0] + place.seen(to)[0],
                })
                .collect();
            let gap = here.iter().map(|a| given[a.0].gap).fold(0., f64::max);
            let (places, _) = holds::pack(&place, &passing, gap, &mut turned).map_err(|m| self.err(e, m))?;
            let stood: Vec<V3> = places.into_iter().map(|p| place.on(p)).collect();
            for (&(w, k, s, _), p) in here.iter().zip(stood) {
                given[w].legs[k].stops[s] = loose::Stop::Via(p);
            }
        }
        Ok(())
    }

    /// How far apart what stretch k of a wire is held by is.
    fn stretch(&self, ends: &[(Port, [[NodeId; 3]; 3])], holds: &[AskHold], through: &[usize], k: usize) -> f64 {
        let from = if k == 0 { ends[0].0.point } else { holds[through[k - 1]].at };
        let to = through.get(k).map_or(ends[1].0.point, |&h| holds[h].at);
        norm(sub(to, from))
    }

    /// Which of these moving parts are not shown to keep clear of the wires as they lie, and in what stretches of the motion:
    /// kept wire by wire, as another load asks again for each that lies as it did. None in a load that has no time to look.
    fn near_while(&mut self, e: &Sexp, wires: &[Laid], asks: &[Ask], moving: &[(NodeId, NodeId)], asked: &HashMap<NodeId, f64>, over: &Ctx) -> R<Option<Vec<(usize, (f64, f64))>>> {
        use rayon::prelude::*;
        let held: Vec<_> = moving.iter().map(|&(_, n)| n).collect();
        let of = |(wire, ask): (&Laid, &Ask)| {
            let lie: Vec<Piece> = wire.path.iter().flat_map(|p| p.cuts(NEAR)).collect();
            let reach: Vec<f64> = moving.iter().map(|(n, _)| wire.radius + asked.get(n).map_or(ask.gap, |a| a.max(ask.gap))).collect();
            // (Which part it is goes by its number: a node is not the same one in another load.)
            (self.route_key("passing parts", &(&lie, &reach), &held, over), lie, reach)
        };
        let wires: Vec<_> = wires.iter().zip(asks).filter(|(_, ask)| ask.barred.is_none()).map(of).collect();
        let (tapes, stop, quick) = (self.route_fields(&held), self.nobody_waits(), self.quick());
        let goes: Vec<Option<&Goes>> = moving.iter().map(|(n, _)| self.part_goes.get(n).map(|g| &**g)).collect();
        let found = wires.par_iter().map(|(key, lie, reach)| {
            let near = || -> Result<Vec<(usize, (f64, f64))>, ()> {
                if quick {
                    return Err(());
                }
                // Most moving parts miss even the box of the entire wire. Enclose it once for all their gaps.
                let widest = reach.iter().copied().fold(0., f64::max);
                let whole = lie.iter().map(|p| p.bounds(widest)).reduce(hull);
                let passes = |&i: &usize| goes[i].is_none_or(|g| whole.is_some_and(|b| meet(&b, &g.over(over))));
                let near = |i: usize| while_near((&tapes[i], goes[i]), lie, reach[i], over).into_iter().map(move |part| (i, part));
                let near = (0..moving.len()).into_par_iter().filter(passes).flat_map_iter(near).collect();
                if stop() { Err(()) } else { Ok(near) }
            };
            kept_route(crate::code(), *key, near)
        });
        let found: Result<Vec<_>, ()> = found.collect();
        match found {
            Ok(near) => Ok(Some(near.into_iter().flatten().collect())),
            Err(()) if quick => Ok(None),
            Err(()) => Err(self.unwaited(e)),
        }
    }
}

/// In what stretches of the motion this is not shown to keep `reach` clear of what lies so. A stretch is halved for as long as it
/// blurs the solid there, which is nowhere so far out at any of its moments, or none of them shows it in the way. Only what is
/// shown over a whole stretch is left out, and the stretches make up the whole motion.
fn while_near((tape, goes): (&Arc<Tape>, Option<&Goes>), lie: &[Piece], reach: f64, over: &Ctx) -> Vec<(f64, f64)> {
    // (What two motions share counts twice in the plain bound, which is the quicker.)
    let least = |ctx: &Ctx, b: [I; 3]| match eval::eval_interval(tape, ctx, b, None).lo {
        far if far > 0. => far,
        _ => eval::eval_interval_scope_once(tape, ctx, b).lo,
    };
    let (mut kept, mut open) = (Vec::new(), vec![(over.t_span.expect("what moves is read over the motion"), lie.to_vec(), 0)]);
    let mut looks = 0;
    'spans: while let Some((part, mut lie, halved)) = open.pop() {
        looks += 1;
        let may = halved < HALVED && looks < LOOKS;
        let at = |share: f64| part.0 + share * (part.1 - part.0);
        let ctx = Ctx { t_span: Some(part), t: at(0.5), ..over.clone() };
        if let Some(goes) = goes {
            let stays = goes.over(&ctx);
            lie.retain(|p| meet(&stays, &p.bounds(reach)));
        }
        let Some(all) = lie.iter().map(|p| p.bounds(reach)).reduce(hull) else { continue };
        let bound = least(&ctx, all);
        if bound > 0. {
            continue;
        }
        let near: Vec<_> = if let [p] = &lie[..] { vec![(*p, bound)] } else { lie.iter().map(|p| (*p, least(&ctx, p.bounds(reach)))).filter(|p| !(p.1 > 0.)).collect() };
        // By boxes while the stretch still blurs them, and then by the solid.
        let moments = MOMENTS.map(|share| Ctx { t_span: None, t: at(share), ..over.clone() });
        let blurs = |then: &Ctx, (p, all): &(Piece, f64)| least(then, p.bounds(reach)) - all >= BLUR;
        let mid = Ctx { t_span: None, ..ctx.clone() };
        let halve = may && near.iter().any(|p| halved < FINE && blurs(&mid, p) || moments.iter().all(|then| blurs(then, p)));
        lie.clear();
        for (p, _) in near {
            if !halve {
                // Every cell and moment is within this swept box. Keep the field's value there
                // so its Lipschitz bound still holds, even where the sign alone would suffice.
                let mut choices = vec![tape::BOTH; tape.len()];
                if tape.jumps.is_empty() {
                    eval::eval_interval_scope(tape, &ctx, p.bounds(reach), Some(&mut choices));
                } else {
                    // Following both sides of nested jumps for their rates can double the work at each.
                    eval::eval_interval_plain_in(tape, &ctx, p.bounds(reach), Some(&mut choices), &mut Vec::new());
                }
                let field = tape.narrowed(&choices);
                let clear = |at: &Ctx| ink_route::shown_clear(&field, at, p, reach, CELLS);
                if clear(&ctx) {
                    continue;
                }
                // One piece unresolved both over the stretch and at a moment keeps the whole stretch.
                if !may || moments.iter().any(|then| !clear(then)) {
                    kept.push(part);
                    continue 'spans;
                }
            }
            lie.push(p);
        }
        if !lie.is_empty() {
            open.extend([((at(0.5), part.1), lie.clone(), halved + 1), ((part.0, at(0.5)), lie, halved + 1)]);
        }
    }
    kept
}

/// The wire's direction in a grip, from what it leaves and goes on to.
pub(super) fn through_hold(at: V3, axis: V3, a: V3, b: V3) -> Result<f64, bool> {
    use ink_core::v3::direction;
    let part = |d: V3| direction(d).map_or(0., |d| dot(d, axis));
    let (to, on) = (part(sub(at, a)), part(sub(b, at)));
    if (to + on).abs() > 0.05 { Ok((to + on).signum()) } else { Err(to * on < -0.01) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coincident_obstacles_keep_the_larger_gap_in_either_order() {
        static CORE: Registry = Registry::new(&[]);
        let mut d = Doc::empty(&CORE);
        let x = d.g.var(Var::X);
        let [a, b] = [0, 1].map(|k| {
            let p = d.g.var(Var::Param(k));
            d.g.sub(x, p)
        });
        assert_ne!(a, b);
        let asked = HashMap::from([(a, 0.1), (b, 0.8)]);
        let mut ctx = Ctx::new(0., vec![2., 2.]);
        for mut nodes in [vec![a, b], vec![b, a]] {
            d.distinct_obstacles(&mut nodes, &asked, &ctx);
            assert_eq!(nodes.len(), 1);
            assert_eq!(asked[&nodes[0]], 0.8);
        }
        d.placed_labels.insert(a, "z".into());
        d.placed_labels.insert(b, "b".into());
        let mut tied = vec![a, b];
        d.distinct_obstacles(&mut tied, &HashMap::new(), &ctx);
        assert_eq!(tied, [b]);
        ctx.p_spans = ink_core::eval::ParamSpans::new([(0, (1., 3.))]);
        let mut nodes = vec![a, b];
        d.distinct_obstacles(&mut nodes, &asked, &ctx);
        assert_eq!(nodes, [a, b]);
        // The earlier fixed load left both nominal fingerprints in the document.
        // Only the actual socket may admit the wire over a tolerance band.
        assert!(d.route_alike(a, a, &ctx));
        assert!(!d.route_alike(a, b, &ctx));
    }

    fn passing(g: &Graph, shape: NodeId) -> Vec<(f64, f64)> {
        let tape = Arc::new(Tape::new(g, shape));
        let wire = Piece { a: [0.; 3], b: [0., 0., 1.], arc: None };
        let over = Ctx { t_span: Some((0., 1.)), ..Ctx::new(0.5, vec![]) };
        while_near((&tape, None), &[wire], 0.25, &over)
    }

    #[test]
    fn both_passes_between_the_sampled_moments_are_kept() {
        let mut g = Graph::new();
        let (x, t, speed, radius) = (g.var(Var::X), g.var(Var::T), g.constant(128.), g.constant(0.125));
        let passes = [0.25, 0.75];
        let [a, b] = passes.map(|when| {
            let at = g.constant(when);
            let dt = g.sub(t, at);
            let shift = g.mul(speed, dt);
            let from = g.sub(x, shift);
            let away = g.un(UnOp::Abs, from);
            g.sub(away, radius)
        });
        // At the midpoint and every sample the cap wins. Across the sweep both slabs reach the wire.
        let (both, cap) = (g.min(a, b), g.constant(0.0625));
        let shape = g.min(both, cap);
        let near = passing(&g, shape);
        let kept = |t| near.iter().any(|&(a, b)| a <= t && t <= b);
        assert!(passes.into_iter().all(kept));
        assert!(MOMENTS.into_iter().all(|t| !kept(t)));
        assert!(near.windows(2).all(|w| w[0].1 <= w[1].0));
    }

    #[test]
    fn the_bound_that_shows_a_passing_face_clear_is_kept() {
        // 256x + 0.5 - 255x + 0.01t stays clear. The two multiples of x read independently
        // still leave cells open at the limit. Keeping just the sign loses the Lipschitz bound.
        let mut g = Graph::new();
        let (x, t, one, far) = (g.var(Var::X), g.var(Var::T), g.constant(1.), g.constant(4.));
        let (up, down, base, drift) = (g.constant(256.), g.constant(255.), g.constant(0.5), g.constant(0.01));
        let (a, b, u) = (g.mul(up, x), g.mul(down, x), g.mul(t, drift));
        let a = g.add(a, base);
        let v = g.sub(a, b);
        let v = g.add(v, u);
        let v = g.min(v, far);
        let shape = g.lipschitz(v, one);
        assert!(passing(&g, shape).is_empty());
    }
}
