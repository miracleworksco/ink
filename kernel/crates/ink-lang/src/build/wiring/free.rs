//! Free stretches whose ends move apart. The drawn path over t, the
//! numerical rest at load and a history in the viewer have different scopes.
use super::guided::{Free, Lain, Near};
use super::*;
use crate::services::route::wired::Laid;
use ink_core::eval::Ctx;
use ink_core::graph::Var;
use ink_route::{loose, moving};
use moving::{Reach, Unproven, Unsettled};
use rayon::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const AT_LOAD: &str = "wire motion not settled. Only the load pose was asked for";

fn nodes<const N: usize>(frames: [Xf; N]) -> Vec<NodeId> {
    frames.into_iter().flat_map(|x| x.t.into_iter().chain(x.r.into_iter().flatten())).collect()
}

struct FailedGroup {
    affected: Vec<usize>,
    jumped: bool,
    blocked: Option<usize>,
    why: String,
}

pub(super) struct Clamps {
    local: [Xf; 2],
    pub(super) carrier: Option<Xf>,
    /// A param that drives a joint, that joint's limits, and the slope and start of its drive in the param.
    limits: Vec<(usize, (NodeId, NodeId), [f64; 2])>,
}

impl Doc {
    // Rebuild the placements below the nearest shared part. Multiplying
    // two world transforms by its inverse would leave every upstream
    // slider in both interval expressions. Only use a decomposition that
    // reproduces the actual ends, including pin offsets.
    pub(super) fn local_clamps(&mut self, run: &Run, world: [Xf; 2], said: [&str; 2]) -> R<Clamps> {
        let paths = said.map(|p| self.wired_walk(p));
        let shared = paths[0].0.iter().zip(&paths[1].0).take_while(|(a, b)| a == b).count();
        // Effort adds a zero offset to each argument to differentiate the
        // placements. Recover the authored drive for travel limits only.
        let offsets: Vec<_> = self.coords.iter().filter(|c| c.jet.is_none() && c.passed != c.value).map(|c| (Var::Param(c.param as u32), self.g.constant(0.))).collect();
        let mut limits = Vec::new();
        let mut out = world;
        let mut reduced = shared != 0;
        let mut carrier = None;
        for (k, (path, child, rest)) in paths.iter().enumerate() {
            let mut part = &self.building.as_ref().unwrap().asm;
            let mut steps = Vec::new();
            for (i, name) in path.iter().enumerate() {
                let instance = part.instances.iter().find(|x| &x.name == name).expect("wired_walk followed it");
                steps.push((instance.at, instance.joint.as_ref().map(|j| (j.drive, j.limits))));
                if i + 1 < path.len() {
                    part = self.assembly(&instance.child).expect("wired_walk followed it");
                }
            }
            for (i, (_, joint)) in steps.iter().enumerate().skip(shared) {
                let name = &path[i];
                if let Some((drive, bounds)) = *joint {
                    let Some((lo, hi)) = bounds else {
                        return Err(self.err_hint(
                            &run.c,
                            format!("wire '{}' crosses joint '{}' without limits", run.name, path[..=i].join("/")),
                            Some("give the joint (limits LOW HIGH) for its full travel".into()),
                        ));
                    };
                    // A joint driven by one param, turned round or scaled, gives
                    // it a travel even when the param declares no limits.
                    let drive = if offsets.is_empty() { drive } else { self.g.subst(drive, &offsets) };
                    if let Some((p, slope, start)) = self.one_param(drive) {
                        if !self.solved_params.contains(&p) {
                            limits.push((p, (lo, hi), [slope, start]));
                        }
                    } else if !self.g.depends_on_t(drive) {
                        // What a motion is worked out from, a link's length, is a
                        // fixed number there unless it slides.
                        for p in self.params_read(&[drive]) {
                            if !self.solved_params.contains(&p) && self.slider_range(p).is_none() {
                                return Err(self.err(&run.c, format!("wire '{}' needs limits on '{}' to bound the travel of joint '{}'", run.name, self.params[p].name, name)));
                            }
                        }
                    }
                }
            }
            if !reduced {
                continue;
            }
            // A part named by itself denotes its sole hold.
            let mut name = rest.join("/");
            if name.is_empty()
                && let Some((_, ports)) = self.part_places(child)
                && let [h] = ports.holds.as_slice()
            {
                name.clone_from(&h.name);
            }
            let Ok(frame) = self.frame_in(child, &name) else {
                reduced = false;
                continue;
            };
            let mut all = self.identity();
            let mut below = all;
            for (i, (at, _)) in steps.iter().enumerate() {
                all = self.compose(at, &all);
                if i + 1 == shared {
                    carrier = Some(all);
                }
                if i >= shared {
                    below = self.compose(at, &below);
                }
            }
            let mut frame = frame;
            let placed = self.compose(&frame, &all);
            if !self.alike(&placed, &world[k]) {
                // One side of an intermediate hold faces back along its axis.
                let flip = self.flip_x180();
                let flipped = self.compose(&flip, &frame);
                let placed = self.compose(&flipped, &all);
                if self.alike(&placed, &world[k]) {
                    frame = flipped;
                } else if self.stays_in(child, &name) {
                    // The middle of a port's pins, or a plug put on it, is
                    // written otherwise and rides the part all the same.
                    let (stood, stands) = (self.as_loaded(&all), self.as_loaded(&world[k]));
                    let back = self.inverse(&stood);
                    frame = self.compose(&stands, &back);
                } else {
                    reduced = false;
                }
            }
            out[k] = self.compose(&frame, &below);
        }
        // Two plugs may also slide together *inside* their shared part.
        // Then it is their own common slide that carries the wire.
        let carrier = carrier.filter(|_| reduced && !out.iter().any(|x| self.moves(x) || self.slider_moves(x)));
        Ok(Clamps { local: if reduced { out } else { world }, carrier, limits })
    }

    /// The param this is, its multiple or its opposite, plus a number: which, how many times, and the number.
    fn one_param(&self, n: NodeId) -> Option<(usize, f64, f64)> {
        use crate::graph::Node;
        let of = |a: NodeId, b: NodeId| self.g.constant_value(b).and_then(|k| Some((self.one_param(a)?, k)));
        match self.g.nodes[n as usize] {
            Node::Var(Var::Param(p)) => Some((p as usize, 1., 0.)),
            Node::Real(a) => self.one_param(a),
            Node::Un(UnOp::Neg, a) => self.one_param(a).map(|(p, k, c)| (p, -k, -c)),
            Node::Bin(BinOp::Add, a, b) => of(a, b).or_else(|| of(b, a)).map(|((p, k, c), d)| (p, k, c + d)),
            Node::Bin(BinOp::Sub, a, b) => of(a, b).map(|((p, k, c), d)| (p, k, c - d)).or_else(|| of(b, a).map(|((p, k, c), d)| (p, -k, d - c))),
            Node::Bin(BinOp::Mul, a, b) => of(a, b).or_else(|| of(b, a)).filter(|(_, m)| *m != 0.).map(|((p, k, c), m)| (p, k * m, c * m)),
            Node::Bin(BinOp::Div, a, b) => of(a, b).filter(|(_, m)| *m != 0.).map(|((p, k, c), m)| (p, k / m, c / m)),
            _ => None,
        }
    }

    /// Whether this port or frame and each of its pins stands still in the part at every t and every slider, however its numbers
    /// are worked out, so that whatever is placed by them rides it. That is laid for where the design's other params stand.
    pub(super) fn stays_in(&self, child: &str, name: &str) -> bool {
        let pins = self.part_places(child).and_then(|(_, ports)| ports.port(name)).map_or(Vec::new(), |p| p.pins.iter().map(|q| format!("{name}/{}", q.name)).collect());
        let Ok(places) = std::iter::once(name.to_string()).chain(pins).map(|n| self.frame_in(child, &n)).collect::<Result<Vec<_>, _>>() else { return false };
        let places: Vec<NodeId> = places.into_iter().flat_map(|x| nodes([x])).collect();
        let goes = |v| match v {
            Var::T => true,
            Var::Param(k) => self.slider_range(k as usize).is_some() || self.solved_params.contains(&(k as usize)),
            _ => false,
        };
        let still = !places.iter().any(|&n| self.g.value_depends_on(n, goes));
        if still {
            self.bake(&places);
        }
        still
    }

    pub(super) fn free_moves(&self, frames: &Clamps) -> bool {
        let [a, b] = frames.local;
        if a.r.iter().chain(&b.r).flatten().all(|&n| self.unmoved(n)) && (0..3).all(|i| self.off(a.t[i], b.t[i]).is_some()) {
            return false;
        }
        let reads = nodes(frames.local);
        !frames.limits.is_empty() || reads.iter().any(|&n| self.g.depends_on_t(n)) || self.params_read(&reads).iter().any(|&k| self.slider_range(k).is_some())
    }

    pub(super) fn slider_moves(&self, x: &Xf) -> bool {
        self.params_read(&nodes([*x])).iter().any(|&k| self.slider_range(k).is_some())
    }

    pub(super) fn slider_range(&self, k: usize) -> Option<(f64, f64)> {
        self.param_limits
            .get(&k)
            .copied()
            .or_else(|| self.ranged.iter().find(|r| r.0 == k).map(|r| r.1))
            .or_else(|| self.sweeping().filter(|s| s.name == self.params[k].name).map(|s| (s.lo, s.hi)))
    }

    // Apply a still shape only at the exact slider values it was laid
    // at. Any other pose, or a box containing one, leaves it unanswered.
    pub(crate) fn rest_guard(&mut self, c: &Sexp, ctx: &Ctx, params: &[usize], time: bool, why: String) -> R<NodeId> {
        self.rest_guard_round(c, ctx, params, time, why, Vec::new())
    }

    /// `rest_guard` of what is laid round things built within the allowances `round`.
    fn rest_guard_round(&mut self, c: &Sexp, ctx: &Ctx, params: &[usize], time: bool, why: String, round: Vec<usize>) -> R<NodeId> {
        let zero = self.g.constant(0.);
        let mut ok = self.g.constant(1.);
        for (v, x) in params.iter().map(|&k| (Var::Param(k as u32), ctx.params[k])).chain(time.then_some((Var::T, ctx.t))) {
            let val = self.g.var(v);
            let at = self.g.constant(x);
            let less = self.g.sub(val, at);
            let more = self.g.sub(at, val);
            let either = self.g.min(less, more);
            ok = self.g.select(either, zero, ok);
        }
        if self.g.constant_value(ok) == Some(1.) {
            return Ok(zero);
        }
        crate::estimate::marker_round(self, c, ok, why, round)
    }

    /// A definite shortage still carries any estimates in the clamp positions.
    fn wire_verdict(&mut self, c: &Sexp, name: String, text: String, answer: Option<Result<bool, String>>, guard: NodeId, ends: &[NodeId]) -> R<()> {
        let v = match &answer {
            None => crate::estimate::deferred(self, c, AT_LOAD.into())?,
            Some(Ok(yes)) => self.g.constant(if *yes { 1. } else { -1. }),
            Some(Err(why)) => {
                let zero = self.g.constant(0.);
                crate::estimate::marker(self, c, zero, why.clone())?
            }
        };
        // A no is of the ends alone, wherever the wire hangs. Its value is a number, and reads what they do.
        let v = match answer {
            Some(Ok(false)) => ends.iter().fold(v, |v, &n| if self.is_estimate(n) { self.g.select(n, v, v) } else { v }),
            _ => self.estimated(RESTS, v),
        };
        let value = self.g.add(v, guard);
        self.drive_claim(c, name, text, value, vec![])
    }

    /// Keep all placements in the obstacles. Only the space at a
    /// termination on its own part is reserved for the straight lead.
    /// With each, the part it is all of: none where such room was cut out of it.
    fn free_parts(&mut self, c: &Sexp, near: &[Near], meets: &[crate::wiring::Met], gap: f64) -> R<Vec<(String, NodeId, Option<NodeId>)>> {
        let asm = self.building.as_ref().unwrap().asm.name.clone();
        let mut parts = Vec::new();
        for n in near {
            match n {
                Near::Laid(name, node, at, theirs) => {
                    let mut node = at.as_ref().map_or(*node, |(x, _)| self.warped(*node, x));
                    let whole = node;
                    // The tie a loop comes out of is round it there.
                    for m in meets.iter().filter(|m| m.part == *name) {
                        let bore = self.met_there(m, gap, m.on.as_ref().unwrap(), None);
                        let outside = self.g.neg(bore);
                        node = self.g.max(node, outside);
                    }
                    // (As far from what was laid before as that asks, where it asks more.)
                    let more = self.g.constant((theirs - gap).max(0.));
                    parts.push((name.clone(), self.g.sub(node, more), (node == whole).then_some(whole)));
                }
                Near::Round(name, still, moving) => {
                    let node = moving.unwrap_or(*still);
                    parts.push((name.clone(), node, Some(node)));
                }
                Near::Part(p) => {
                    for (label, mut node) in self.solids_of(&p.path, &p.child, &p.at).map_err(|m| self.err(c, m))? {
                        let whole = node;
                        for m in meets.iter().filter(|m| label == format!("{asm}/{}", m.part)) {
                            // Cut the socket in the part's own coordinates, the pin worked back into them by the nearest frame that
                            // carries both. At a flush exit the part's face is then read as it is drawn, even when the slide ranges
                            // over a whole interval and the pin is said by something else on it.
                            let on = m.on.as_ref().unwrap();
                            if let Some(part) = self.placement_of(node)
                                && let Some(base) = self.common_drive(&part.at, on)
                                && let (Some(own), Some(local)) = (self.frame_offset(&base, &part.at), self.frame_offset(&base, on))
                                && self.compose(&own, &base) == part.at
                                && self.compose(&local, &base) == *on
                            {
                                let back = self.inverse(&own);
                                let pin = self.compose(&local, &back);
                                let socket = self.met_there(m, gap, &pin, None);
                                let outside = self.g.neg(socket);
                                let open = self.g.max(part.shape, outside);
                                node = self.warped(open, &part.at);
                                continue;
                            }
                            let socket = self.met_there(m, gap, on, None);
                            let outside = self.g.neg(socket);
                            node = self.g.max(node, outside);
                        }
                        parts.push((label, node, (node == whole).then_some(whole)));
                    }
                }
            }
        }
        Ok(parts)
    }

    fn free_wire(&mut self, loom: &Loom, f: &Free, length: f64) -> R<FreeWire> {
        let run = &loom.runs[f.run];
        let m = &run.make;
        let kind = loose::Kind { radius: m.radius, bend: m.moving_bend.unwrap_or(m.bend), ei: (m.ei[0] * m.ei[1]).sqrt(), weight: m.weight };
        let mut ends = f.ends.map(|(x, _)| (x, 0.));
        for (k, (_, lead)) in f.ends.iter().enumerate() {
            ends[k].1 = self.const_of(&run.c, *lead)?.max(kind.radius);
        }
        Ok(FreeWire { path: format!("{}/{}", loom.own[run.own].name, f.body), on: f.on.clone(), ends, kind, length, sliders: Vec::new(), timed: false })
    }

    /// One that does not lie, drawn straight from end to end.
    fn free_refused(&mut self, run: &Run, w: &FreeWire, no: Unlaid, when: Option<NodeId>) -> R<Lain> {
        let [a, b] = w.ends.map(|(x, _)| Value::list(x.t.map(|n| Value::Field(n, None)).to_vec()));
        let radius = Value::Field(self.g.constant(w.kind.radius), None);
        let shape = self.std_field("rope-span", vec![a, b, radius], &run.c)?;
        let mut l = Laid::moving(shape, w);
        l.refused.push(no);
        self.judged(&run.c, &run.name, &mut l)?;
        Ok(Lain { shape: l.node, on: None, length: w.length, how: Ok(l), says: vec![], when })
    }

    /// Those `here`. `waits`: why some of them are not to be laid.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apart_laid(
        &mut self,
        c: &Sexp,
        loom: &Loom,
        frees: &[Free],
        here: &[usize],
        waits: &mut HashMap<usize, InkError>,
        near: &[Near],
        gap: f64,
    ) -> R<HashMap<usize, Lain>> {
        let mut made = HashMap::new();
        let down = self.down_here(c)?;
        // How long one is that waits for another is not known: it is not laid.
        let (waiting, here): (Vec<_>, Vec<_>) = here.iter().map(|&f| (f, &frees[f])).partition(|(index, _)| waits.contains_key(index));
        let mut wires = Vec::new();
        let mut meets = Vec::new();
        let mut local = Vec::new();
        for &(index, f) in &here {
            let run = &loom.runs[f.run];
            if f.steps.iter().any(|s| matches!(s, Way::Stretch(_))) {
                return Err(self.err_hint(
                    &run.c,
                    format!("wire '{}' has other steps beside its moving stretch", run.name),
                    Some("use one (stretch MM) alone between these clamps".into()),
                ));
            }
            // (What moves apart is the parts, not their ports.)
            let [a, b] = f.on.each_ref().map(|on| Some(self.wired_walk(on).0.join("/")).filter(|p| !p.is_empty()).unwrap_or_else(|| on.clone()));
            if f.cut.is_none() && guided::chains_of(&run.steps).next().is_some() {
                return Err(self.err_hint(
                    &run.c,
                    format!("wire '{}' runs from '{a}' to '{b}', which move apart beside its chain", run.name),
                    Some("place each end on the part that carries the nearest chain clamp, and name several chains in the order it comes to them; or, where it is to bend past its chain, give that stretch its (stretch MM)".into()),
                ));
            }
            let Some(length) = f.cut.map(guided::Cut::mm) else {
                return Err(self.err_hint(
                    &run.c,
                    format!("wire '{}' runs from '{a}' to '{b}', which move apart. It needs (stretch MM) or a remaining (length MM)", run.name),
                    Some("give each moving stretch its length, including its straight leads".into()),
                ));
            };
            if !f.steps.is_empty() {
                return Err(self.err(&run.c, format!("wire '{}' bends between moving parts: give it a (stretch MM) between its clamps without a way point or spare", run.name)));
            }
            let m = &run.make;
            let wire = self.free_wire(loom, f, length)?;
            let kind = wire.kind;
            if !kind.bend.is_finite() || kind.bend <= m.radius {
                return Err(self.err(&run.c, format!("wire '{}' needs a moving bend radius greater than its outside radius", run.name)));
            }
            for (k, (x, lead)) in wire.ends.into_iter().enumerate() {
                // A split run has ports only at its two outer ends.
                let beyond = if k == 0 { &frees[..index] } else { &frees[index + 1..] };
                let terminal = !beyond.iter().any(|other| other.run == f.run);
                let mut parts = if terminal { run.into[k].clone() } else { vec![Entry { body: self.wired_walk(&f.on[k]).0.join("/"), face: false }] };
                // (So its own cores where they come out of its jacket: from there on they are in its way as anything is.)
                let cores = run.loose.iter().filter(|l| terminal && l.side == k);
                let cores: Vec<String> = cores.map(|l| format!("{}/{}/{}", self.building.as_ref().unwrap().asm.name, loom.own[run.own].name, run.core_said(l))).collect();
                let stripped = !cores.is_empty();
                parts.extend(cores.into_iter().map(|body| Entry { body, face: false }));
                parts.extend(f.parted[k].map(|h| Entry { body: guided::tie_of(&loom.holds[h]), face: false }));
                for part in parts {
                    let [from, to] = part.reach([[0.; 3], [0., 0., lead]]);
                    meets.push(crate::wiring::Met {
                        body: wire.path.clone(),
                        radius: kind.radius,
                        at: [from, [0., 0., if gap == 0. { to[2] + ink_route::mouth(kind.radius) } else { to[2] }]],
                        part: part.body,
                        on: Some(x),
                        copper: (terminal && !stripped).then(|| m.copper()),
                        flat: None,
                    });
                }
            }
            wires.push(wire);
            local.push(f.clamps.as_ref().expect("a moving span has its two clamps"));
        }
        for (index, f) in waiting {
            // (Drawn as long as its ends are apart.)
            let [a, b] = f.ends.map(|(x, _)| self.stood_at(&x)[0]);
            let wire = self.free_wire(loom, f, ink_core::v3::norm(ink_core::v3::sub(b, a)))?;
            let no = waits.remove(&index).expect("it waits");
            made.insert(index, self.free_refused(&loom.runs[f.run], &wire, Unlaid::NotFound(no), None)?);
        }
        if here.is_empty() {
            return Ok(made);
        }
        let (mut labels, mut parts, mut wholes) = (Vec::new(), Vec::new(), Vec::new());
        for (label, node, whole) in self.free_parts(c, near, &meets, gap)? {
            labels.push(label);
            parts.push(node);
            wholes.extend(whole);
        }
        let roots: Vec<_> = wires.iter().flat_map(|w| nodes(w.ends.map(|p| p.0))).chain(parts.iter().copied()).collect();
        let ctx = self.load_ctx_for(&roots);
        let params: Vec<_> = self.params_read(&roots).into_iter().filter(|k| !self.solved_params.contains(k)).collect();
        let mut over = ctx.clone();
        for &k in &params {
            if let Some(range) = self.slider_range(k).or_else(|| self.params[k].band(ctx.params[k])) {
                over = over.with_band(k as u32, range);
            }
        }
        for &(k, (lo, hi), [slope, start]) in local.iter().flat_map(|c| &c.limits) {
            let ends = [lo, hi].map(|n| self.const_of(c, n).map(|v| (v - start) / slope));
            let [a, b] = ends;
            let (a, b) = (a?, b?);
            let (lo, hi) = (a.min(b), a.max(b));
            let (a, b) = over.p_spans.get(k as u32).unwrap_or((lo, hi));
            let range = (lo.max(a), hi.min(b));
            if !(range.0..=range.1).contains(&ctx.params[k]) {
                return Err(self.err(c, format!("wire travel starts outside the joint limits for '{}'", self.params[k].name)));
            }
            over = over.with_band(k as u32, range);
        }
        let tilt = self.tilt_here();
        let time = tilt.as_ref().is_some_and(|t| t.timed || t.dependent) || roots.iter().any(|&n| self.g.depends_on_t(n));
        // (What is round an import may move for longer than its own file says.)
        let over_all = || self.span_here().into_iter().chain(self.round_span()).reduce(|(a, b), (c, d)| (a.min(c), b.max(d)));
        let span = tilt.as_ref().and_then(|t| t.span).or_else(over_all).filter(|_| time);
        let solves = self.solves_read(&roots);
        let mut motion = ctx.clone();
        motion.t_span = span.map(|(a, b)| (a.min(0.), b.max(0.)));
        // The model loads at t = 0, which its motion need not pass.
        over.t_span = span.map(|(a, b)| (a.min(b), b.max(a)));
        over.t = over.t_span.map_or(ctx.t, |(a, b)| ctx.t.clamp(a, b));
        let dependent = tilt.as_ref().is_some_and(|t| t.dependent) || solves.iter().any(|&i| self.guard_over(i, &motion).map_or(self.solves[i].on_t, |r| r.is_err()));
        // Preparatory loads are only looking for gravity or work to settle ahead.
        // The live viewer follows the wire itself. None of them needs an interval
        // proof of a drawing it will discard. Keep the load-pose guard below.
        let defer = self.pose_wires() || self.may_guess();
        if self.may_guess() && !dependent && span.is_some() {
            self.guessed_wires(wires.len());
        }
        let drive = span.filter(|_| !dependent && !defer).map(|(a, b)| moving::Drive { var: Var::T, lo: a.min(0.), hi: b.max(0.), at: 0., tol: (0., 0.) });
        // Keep the refusals already in made. Only the other stretches need placeholders.
        let mut unlaid = |none| {
            for (&(f, _), w) in here.iter().zip(&wires) {
                made.insert(f, Lain { shape: none, on: None, length: w.length, how: Ok(Laid::moving(none, w)), says: vec![], when: None });
            }
        };
        if self.finding() {
            // Even before it is laid, a moving group needs the motion of what goes by (seen_near).
            let none = self.g.constant(crate::services::route::unlaid());
            unlaid(none);
            self.building.as_mut().unwrap().asm.free_wires.push(FreeGroup { wires, parts, gap, guard: none });
            return Ok(made);
        }
        // Only this walk holds the other drives fixed. Travel and the live
        // viewer below still need the original ends and obstacles.
        let mut fixed = wires.clone();
        let mut obstacles = parts.clone();
        let frames = fixed.iter_mut().flat_map(|w| &mut w.ends).flat_map(|(x, _)| x.t.iter_mut().chain(x.r.iter_mut().flatten()));
        self.hold_route(&ctx, frames.chain(&mut obstacles));
        let order = self.moving_order(&obstacles, &labels, &ctx);
        let parts: Vec<_> = order.iter().map(|&i| parts[i]).collect();
        let obstacles: Vec<_> = order.iter().map(|&i| obstacles[i]).collect();
        let labels: Vec<_> = order.iter().map(|&i| std::mem::take(&mut labels[i])).collect();
        let roots: Vec<_> = fixed.iter().flat_map(|w| nodes(w.ends.map(|p| p.0))).chain(obstacles.iter().copied()).collect();
        let fields = self.route_fields(&obstacles);
        let ends: Vec<_> = fixed.iter().map(|w| w.ports(self)).collect();
        let as_run = |i: usize| moving::Run { ends: ends[i].each_ref(), kind: wires[i].kind, length: wires[i].length };
        let stop = self.nobody_waits();
        let gravity = tilt.as_ref().map_or(moving::Gravity::Fixed(down), |t| moving::Gravity::Turning(&t.axes, &t.ctx));
        // Of those that rest together, one that cannot lie where the model loads is refused, and the rest are laid without it.
        // What each lacks is asked once it is known which of them lie: it is tried beside those.
        let mut faults = Vec::new();
        let mut on: Vec<usize> = (0..wires.len()).collect();
        let (followed, still) = loop {
            if on.is_empty() {
                break (Ok(None), Ok(HashMap::new()));
            }
            let runs: Vec<_> = on.iter().map(|&i| as_run(i)).collect();
            // The roots give both clamp frames of each wire in order, then
            // every obstacle. A tilt lives in the graph of an earlier load.
            let cuts: Vec<_> = on.iter().map(|&i| &wires[i]).map(|w| (w.kind, w.length, w.ends.map(|e| e.1))).collect();
            let followed = match &drive {
                None => Ok(None),
                Some(d) => {
                    let clamps: Vec<_> = on.iter().flat_map(|&i| nodes(fixed[i].ends.map(|p| p.0))).collect();
                    let joins = crate::motion::playback_knots(&self.g, &clamps, &ctx.params, (d.lo, d.hi));
                    let key = self.route_key("moving wire groups", &(&on, &cuts, d, gap, down, tilt.as_ref().map(|t| t.key), &joins), &roots, &ctx);
                    crate::services::route::kept_walk(key, |ready| {
                        let answer = moving::follow_groups(&runs, d, fields.clone(), &ctx, gravity, gap, &joins, &|| stop() || ready());
                        // Keep an inconclusive proof as such, never interrupted work.
                        if stop() || matches!(&answer, Err((_,failures)) if failures.iter().any(|e|matches!(e.why, Unsettled::Rest(_, loose::Trouble::Stopped)))) {
                            Err(())
                        } else {
                            Ok(answer)
                        }
                    })
                    .map_err(|()| self.unwaited(c))?
                    .map(Some)
                }
            };
            if stop() {
                return Err(self.unwaited(c));
            }
            if matches!(followed, Ok(Some(_))) {
                break (followed, Ok(HashMap::new()));
            }
            let key = self.route_key("wires at load", &(&on, &cuts, gap, down), &roots, &ctx);
            let quick = self.quick();
            let lay = || if quick { Err(loose::Refusal::from(loose::Trouble::Stopped)) } else { moving::live_runs(&runs, fields.clone(), down, gap).rest(&ctx, &stop) };
            match crate::services::route::kept_route(ink_route::code(), key, lay) {
                Ok(arcs) => break (followed, Ok(on.iter().copied().zip(arcs).collect())),
                Err(_) if quick => {
                    if dependent || span.is_none() {
                        self.guessed_wires(on.len());
                    }
                    let none = self.g.constant(crate::services::route::unlaid());
                    unlaid(none);
                    return Ok(made);
                }
                Err(_) if stop() => return Err(self.unwaited(c)),
                Err(no) => match Self::wire_at_fault(&no.trouble) {
                    Some(k) => {
                        faults.push((on.clone(), k, no.trouble, no.against));
                        on.remove(k);
                    }
                    None => {
                        let names: Vec<_> = on.iter().map(|&i| wires[i].path.clone()).collect();
                        break (followed, Err(format!("wires not settled at the load pose. {}", wire_trouble(&names, no.trouble))));
                    }
                },
            }
        };
        let lying: Vec<_> = on.iter().map(|&i| as_run(i)).collect();
        let when = if time { format!("where the model loads, at t={}", ctx.t) } else { "where the model loads".into() };
        let ask = |(n, (on, ..)): (usize, &(Vec<usize>, _, _, _))| {
            let runs: Vec<_> = on.iter().map(|&i| as_run(i)).collect();
            let names: Vec<_> = on.iter().map(|&i| wires[i].path.clone()).collect();
            let cuts: Vec<_> = on.iter().map(|&i| &wires[i]).map(|w| (w.kind, w.length, w.ends.map(|e| e.1))).collect();
            let out: Vec<_> = faults[n + 1..].iter().map(|(on, k, ..)| wires[on[*k]].path.clone()).collect();
            let key = self.route_key("what lets a moving wire lie", &(on, &cuts, gap, down, &names, &labels, &when), &roots, &ctx);
            (runs, names, out, key)
        };
        let asked: Vec<_> = faults.iter().enumerate().map(ask).collect();
        let tell = |((runs, names, out, key), (_, _, trouble, against)): (&(Vec<_>, Vec<_>, Vec<_>, _), &(_, _, _, _))| {
            let among = Among { runs, fields: &fields, down, gap, names, labels: &labels, stop: &stop };
            let find = || {
                let said = among.mend(*trouble, *against, &ctx, &when, Some((&lying, out)));
                if stop() { Err(()) } else { Ok(said) }
            };
            crate::services::route::kept_route(crate::code(), *key, find)
        };
        let told: Vec<_> = asked.par_iter().zip(&faults).map(tell).collect();
        let mut refused: HashMap<usize, Unlaid> = HashMap::new();
        for ((on, k, ..), said) in faults.iter().zip(told) {
            let i = on[*k];
            let (what, hint) = said.map_err(|()| self.unwaited(c))?;
            // (No frame leads a loop that moves.)
            let hint = (!hint.contains("(via ")).then_some(hint);
            let (f, free) = here[i];
            let run = &loom.runs[free.run];
            let [a, b] = ends[i].each_ref().map(|end| end.port(&ctx));
            let proof = frees[f].fixed.never(a, &[], b, 0., wires[i].kind.bend);
            let no = self.err_hint(&run.c, what, hint);
            refused.insert(i, proof.map_or_else(|| Unlaid::NotFound(no.clone()), |proof| Unlaid::Never(no.clone(), proof)));
        }
        let followed = match followed {
            Err((settled, failures)) => {
                let settled: Vec<_> = settled.into_iter().map(|k| on[k]).collect();
                let mut errors = Vec::new();
                let runs = &lying;
                let names: Vec<_> = on.iter().map(|&i| wires[i].path.clone()).collect();
                let among = Among { runs, fields: &fields, down, gap, names: &names, labels: &labels, stop: &stop };
                let cuts: Vec<_> = on.iter().map(|&i| &wires[i]).map(|w| (w.kind, w.length, w.ends.map(|e| e.1))).collect();
                for failure in failures {
                    // Lost on the way, it is told what one that does not lie at load is: of the last moment it was going to, where it
                    // most often needs the most, or, where one let go there lies, of the one it was lost at.
                    let mut mend = None;
                    if let (Some(d), None) = (&drive, &tilt)
                        && let Unsettled::Rest(at, _) = failure.why
                    {
                        for t in [if at < ctx.t { d.lo } else { d.hi }, at].into_iter().filter(|&t| t != ctx.t) {
                            let (then, when) = (Ctx { t, ..ctx.clone() }, format!("at t={t}"));
                            let key = self.route_key("what lets a moving wire lie", &(&on, &cuts, gap, down, &names, &labels, &when, &failure.runs), &roots, &then);
                            let find = || {
                                let no = moving::live_runs(runs, fields.clone(), down, gap).rest(&then, &stop).err();
                                let said = no
                                    .filter(|no| Self::wire_at_fault(&no.trouble).is_some_and(|i| failure.runs.contains(&i)))
                                    .map(|no| among.mend(no.trouble, no.against, &then, &when, None));
                                if stop() { Err(self.unwaited(c)) } else { Ok(said) }
                            };
                            mend = crate::services::route::kept_route(crate::code(), key, find)?;
                            if mend.is_some() {
                                break;
                            }
                        }
                    }
                    let mend = mend.map_or(String::new(), |(what, hint): (String, String)| format!(". And {what}. To change: {hint}"));
                    let blocked = match failure.why {
                        Unsettled::Unknown { what: Unproven::Part { wire, .. }, .. } => Some(on[failure.runs[wire]]),
                        _ => None,
                    };
                    let affected = failure.runs.iter().map(|&k| on[k]).collect();
                    errors.push(FailedGroup { affected, jumped: matches!(failure.why, Unsettled::Jump { .. }), blocked, why: lost(&failure, &names, &labels) + &mend });
                }
                Err((settled, errors))
            }
            Ok(paths) => Ok(paths.map(|paths| on.iter().copied().zip(paths).collect::<HashMap<_, _>>())),
        };
        let why = match &followed {
            Ok(None) if dependent => "an end, gravity or an obstacle depends on a solve that cannot be followed over t".into(),
            Ok(Some(_)) => "the motion was followed with the other sliders at their load values".to_string(),
            Ok(None) if defer && span.is_some() && self.drawing.is_none() => AT_LOAD.into(),
            Ok(None) if defer && span.is_some() => "this drawing leaves the wire to settle at each pose".into(),
            Ok(None) if time => "there is no t-span for this wire's motion".into(),
            Ok(None) => "this wire's rest depends on the path taken by the sliders".into(),
            Err((_, errors)) => format!("wire motion not settled. {}", errors[0].why),
        };
        let path = followed.as_ref().ok().and_then(Option::as_ref);
        // (What does not lie at the pose this loads with may yet be told otherwise by the model.)
        if self.may_guess() && (still.is_err() || !refused.is_empty()) {
            self.guessed_wires(wires.len());
        }
        let guard = match &still {
            Err(why) => {
                let zero = self.g.constant(0.);
                crate::estimate::marker(self, c, zero, why.clone())?
            }
            Ok(_) => {
                let ends = here.iter().flat_map(|(_, f)| &f.ends).flat_map(|(x, lead)| x.entries().into_iter().chain([*lead]));
                let clamps = local.iter().flat_map(|c| nodes(c.local).into_iter().chain(c.carrier.into_iter().flat_map(|x| x.entries())));
                let mut held = self.params_read(&ends.chain(clamps).collect::<Vec<_>>());
                for s in self.solves_under(&held) {
                    held.extend(&self.solves[s].reads);
                }
                let round = self.allowances.iter().map(|a| a.0).filter(|k| params.contains(k) && !held.contains(k)).collect();
                self.rest_guard_round(c, &ctx, &params, time && path.is_none(), why.clone(), round)?
            }
        };
        let asm = self.building.as_ref().unwrap().asm.name.clone();
        let (mut lie, mut moved) = (vec![true; wires.len()], Vec::new());
        for (i, &(f, stretch)) in here.iter().enumerate() {
            let run = &loom.runs[stretch.run];
            let w = &wires[i];
            let independent = still.is_ok() && matches!(&followed,Err((settled,_)) if settled.contains(&i));
            let failure = followed.as_ref().err().and_then(|(_, errors)| errors.iter().find(|e| e.affected.contains(&i)));
            let jumped = failure.is_some_and(|e| e.jumped);
            let reason = || match failure {
                Some(FailedGroup { blocked: Some(blocked), .. }) if *blocked != i => format!("wire motion not settled. waiting on wire '{}'", wires[*blocked].path),
                Some(FailedGroup { why, .. }) => format!("wire motion not settled. {why}"),
                None => why.clone(),
            };
            let prefix = format!("wiring:{asm}/{}/motion", w.path);
            let name = |what: &str| format!("{prefix}/{what}");
            let (mut short, mut tight) = (String::new(), String::new());
            let no = refused.remove(&i);
            let path = path.filter(|_| no.is_none());
            let shape = if let (Some(answers), Some(d)) = (path, &drive) {
                let ans = &answers[&i];
                let drawn = as_run(i).drawn(&mut self.g, d, ans);
                let shape = self.moving_wire(drawn, ans.fit(), w.kind.radius, c)?;
                // What it is drawn from follows its two ends, by the fit shown of it: they are all that is given.
                if let Some(d) = self.drawn.get_mut(&shape) {
                    d.given = ends[i].iter().flat_map(|e| e.nodes.into_iter().flatten()).collect();
                }
                self.load_t.push(((d.lo, d.hi), self.form_at.clone()));
                Some(shape)
            } else {
                still.as_ref().ok().and_then(|arcs| arcs.get(&i)).map(|arcs| self.route_drawn(c, arcs, w.kind.radius)).transpose()?
            };
            let mut placed = w.clone();
            for (end, here) in placed.ends.iter_mut().zip(local[i].local) {
                end.0 = here;
            }
            let free = moving::Free { kind: w.kind, length: w.length, count: 1, pitch: 0., down, gap };
            let pending = defer && span.is_some() && !dependent && no.is_none();
            let unasked = moving::Travel { reach: Reach::Unknown, tight_bend: None };
            let travel = if pending { unasked } else { free.travel(placed.ports(self).each_ref(), &over) };
            // A no is of what the model fixes: with no length and no lead that Ink gave it.
            let fixed = &stretch.fixed;
            let proven = match fixed.long().filter(|_| !pending && !fixed.turns) {
                Some(length) => {
                    placed.ends.iter_mut().zip(fixed.leads).for_each(|(end, lead)| end.1 = lead);
                    moving::Free { length, ..free }.travel(placed.ports(self).each_ref(), &over)
                }
                None => moving::Travel { reach: Reach::Unknown, tight_bend: None },
            };
            let as_drawn = |what: String| {
                format!(
                    "with the {:.1} mm and the leads that Ink gave it here {what}. That proves nothing: give this stretch its (stretch MM) and its ports their (lead MM)",
                    w.length
                )
            };
            let reads = nodes(local[i].local);
            let slides = self.params_read(&reads).iter().any(|&k| over.p_spans.get(k as u32).is_some());
            let timed = reads.iter().any(|&n| self.g.depends_on_t(n));
            moved.push((self.params_read(&reads).into_iter().filter_map(|k| Some((k, over.p_spans.get(k as u32)?))).collect(), timed));
            let pose = |at: &Ctx| {
                self.params_read(&reads)
                    .into_iter()
                    .filter(|&k| over.p_spans.get(k as u32).is_some())
                    .map(|k| format!("{}={}", self.params[k].name, at.params[k]))
                    .chain(timed.then(|| format!("t={}", (at.t * 1e3).round() / 1e3)))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            // A path at the load values proves nothing at another slider
            // setting. Check clamp reach on the product of their travels.
            // Too far apart is a no whether or not it was followed there,
            // but for a pose read at the load value of what a solve moves.
            let moot = dependent && timed;
            let reach = match (proven.reach, travel.reach) {
                (Reach::Short { at, by, .. }, _) if !moot => {
                    let (long, most) = (fixed.long().expect("it was asked with it"), if fixed.exact() { "" } else { " at most" });
                    short =
                        format!("{}{} they need at least {:.1} mm of it, and it is {long:.1} mm long{most}: {by:.1} mm too short", crate::estimate::SHORT_AT, pose(&at), long + by);
                    Ok(false)
                }
                (_, Reach::Short { at, by, .. }) if !moot => Err(as_drawn(format!("it is {by:.1} mm too short at {}", pose(&at)))),
                // Distance between the lead tips is independent of the
                // path taken under friction. Only the interval bound can
                // settle it if there is a gap in that path.
                (_, Reach::Covers) if jumped && solves.is_empty() && !dependent && still.is_ok() => Ok(true),
                _ if time && path.is_none() && !independent => Err(reason()),
                (_, Reach::Covers) => Ok(true),
                (_, Reach::Unknown) if (path.is_some() || independent) && !slides => Ok(true),
                (_, Reach::Short { .. }) => Err(reason()),
                (_, Reach::Unknown) => Err("not enough information to bound the distance between the wire's ends".into()),
            };
            let bend = if let Some((_, at)) = proven.tight_bend.filter(|_| fixed.exact() && !moot) {
                tight = format!(" (too tight at {})", pose(&at));
                Ok(false)
            } else if let Some((_, at)) = travel.tight_bend.filter(|_| !moot) {
                Err(as_drawn(format!("it has no curve within its bend at {}", pose(&at))))
            } else if run.make.moving_bend.is_none() {
                let missing = "moving bend not available for this make";
                Err(if failure.is_some() { format!("{missing}. {}", reason()) } else { missing.into() })
            } else if path.is_some() || independent {
                Ok(true)
            } else {
                Err(reason())
            };
            // Nothing holds of one that is not laid, but what no wire of its length could do.
            let open = |answer| match &no {
                Some(_) if answer != Ok(false) => Err(format!("wire '{}' is not laid", run.name)),
                _ => answer,
            };
            let (reach, bend) = (open(reach), open(bend));
            let zero = self.g.constant(0.);
            let scoped = if independent {
                self.rest_guard(c, &ctx, &params, false, "the motion was followed with the other sliders at their load values".into())?
            } else if path.is_some() {
                guard
            } else {
                zero
            };
            let text = match (path.is_some() || independent, slides) {
                (true, true) => "keeps its cut over t at load settings and spans its clamps over all sliders and t",
                (true, false) => "keeps its cut length over t",
                _ => "is long enough for the straight way between its two ends, wherever they come",
            };
            self.wire_verdict(&run.c, name("reach"), format!("{} {text}{short}", w.path), (!pending).then_some(reach), zero, &reads)?;
            let where_bend = if matches!(bend, Ok(false)) { zero } else { scoped };
            self.wire_verdict(
                &run.c,
                name("bend"),
                format!("{} keeps its moving bend radius{tight}", w.path),
                (!pending || run.make.moving_bend.is_none()).then_some(bend),
                where_bend,
                &reads,
            )?;
            debug_assert!(
                no.is_some() || still.is_err() || self.may_guess() || {
                    let [a, b] = ends[i].each_ref().map(|end| end.port(&ctx));
                    stretch.fixed.never(a, &[], b, 0., w.kind.bend).is_none()
                },
                "{} lies",
                w.path
            );
            if let Some(no) = no {
                lie[i] = false;
                // (Its rest was asked where the model loads, and nowhere else. With a slider set anew it is laid anew.)
                let why = format!("wire '{}' does not lie where the model loads, and it moves: whether it does at another moment is not known", run.name);
                let when = self.rest_guard(&run.c, &ctx, &[], time, why)?;
                made.insert(f, self.free_refused(run, w, no, Some(when))?);
                continue;
            }
            // A wire that could not be laid has no field to read, even at load.
            let shape = shape.map_or(guard, |shape| self.g.select(guard, shape, shape));
            let shape = self.estimated(RESTS, shape);
            if let (Some(_), Some(d)) = (path, &drive) {
                self.followed_clear(shape, (d.lo, d.hi), &ctx.params, wholes.iter().copied());
            }
            let l = Laid::moving(shape, w);
            made.insert(f, Lain { shape, on: None, length: w.length, how: Ok(l), says: vec![], when: None });
        }
        for (w, m) in wires.iter_mut().zip(moved) {
            (w.sliders, w.timed) = m;
        }
        // (A drawing lays these anew at each pose: one that is refused stays the guess it is.)
        let wires: Vec<_> = wires.into_iter().zip(lie).filter_map(|(w, lies)| lies.then_some(w)).collect();
        if !wires.is_empty() {
            self.building.as_mut().unwrap().asm.free_wires.push(FreeGroup { wires, parts, gap, guard });
        }
        Ok(made)
    }
}

/// How many times as long as it is, or as it has to be, a wire that does not lie is tried.
const LONGER: [f64; 16] = [1.01, 1.02, 1.03, 1.04, 1.06, 1.08, 1.1, 1.15, 1.2, 1.3, 1.4, 1.5, 1.7, 2., 2.5, 3.];

/// Wires that rest together, and what is in their way.
struct Among<'a> {
    runs: &'a [moving::Run<'a>],
    fields: &'a [std::sync::Arc<Tape>],
    down: [f64; 3],
    gap: f64,
    names: &'a [String],
    labels: &'a [String],
    stop: &'a (dyn Fn() -> bool + Sync),
}

impl<'a> Among<'a> {
    /// Those that lie at this moment without this one, and the names of those that do not either.
    fn lying(&self, i: usize, ctx: &Ctx) -> (Vec<moving::Run<'a>>, Vec<String>) {
        let mut beside: Vec<usize> = (0..self.runs.len()).filter(|&k| k != i).collect();
        let mut out = Vec::new();
        loop {
            let runs: Vec<_> = beside.iter().map(|&k| self.runs[k]).collect();
            let no = if runs.is_empty() { None } else { moving::live_runs(&runs, self.fields.to_vec(), self.down, self.gap).estimate(ctx, self.stop).err() };
            let Some(k) = no.and_then(|no| Doc::wire_at_fault(&no)) else { return (runs, out) };
            out.push(self.names[beside.remove(k)].clone());
        }
    }

    /// What is wrong with the one that does not lie at this moment, what it lies on there, and what to change. A length is said
    /// that was tried at that moment, with all that rests beside it, or that none was found. `known`: those that lie without it, and
    /// the names of those that do not either.
    fn mend(&self, e: loose::Trouble, against: Option<(Result<usize, usize>, [f64; 3])>, ctx: &Ctx, when: &str, known: Option<(&[moving::Run], &[String])>) -> (String, String) {
        let (what, hint) = Doc::tangled(e, self.names, Some(self.gap), &|k| self.runs.get(k).map(|r| r.kind.bend), &|k| self.labels[k].clone(), &[]);
        let what = what.replace("loose wire", "wire");
        let on = against.map(|(by, p)| (by.map_or_else(|w| format!("wire '{}'", self.names[w]), |k| format!("'{}'", self.labels[k])), p));
        let what = match &on {
            Some((part, p)) => format!("{what}. It lies on {part} there, at ({:.1}, {:.1}, {:.1}). That is {when}", p[0], p[1], p[2]),
            None => format!("{what}. That is {when}"),
        };
        let Some(i) = Doc::wire_at_fault(&e) else { return (what, hint.into()) };
        let has = self.runs[i].length;
        let lies = |runs: &[moving::Run], fields: &[std::sync::Arc<Tape>], stop: &(dyn Fn() -> bool + Sync)| {
            moving::live_runs(runs, fields.to_vec(), self.down, self.gap).estimate(ctx, stop).is_ok()
        };
        let as_long = |length: f64| moving::Run { length, ..self.runs[i] };
        // One beside it that does not lie without it either says nothing of this one: it is tried beside those that do.
        let (beside, out) = known.map_or_else(|| self.lying(i, ctx), |(runs, out)| (runs.to_vec(), out.to_vec()));
        let tried = |l: f64, stop: &(dyn Fn() -> bool + Sync)| lies(&[&[as_long(l)], &beside[..]].concat(), self.fields, stop);
        let without = match &out[..] {
            [] => String::new(),
            [one] => format!(", with wire '{one}' left out, which does not lie itself"),
            more => format!(", with wires {} left out, which do not lie themselves", more.iter().map(|w| format!("'{w}'")).collect::<Vec<_>>().join(", ")),
        };
        let least = match e {
            // (In as few decimals as lie.)
            loose::Trouble::Wedged(_, more) => {
                let straight = [10., 100., 1e3, 1e4].map(|by| ((has - more) * by - 1e-9).ceil() / by).into_iter().find(|&l| tried(l, self.stop));
                return (what, straight.map_or(hint.to_string(), |l| format!("make it a (stretch {l}mm), straight from hold to hold: it lies so{without}")));
            }
            loose::Trouble::Short(_, need, _) => need,
            loose::Trouble::Bend(..) | loose::Trouble::Shape(..) | loose::Trouble::Turn(..) => has,
            _ => return (what, hint.to_string()),
        };
        let mut lengths: Vec<_> = LONGER.iter().map(|by| (by * least).ceil()).filter(|&l| l > has).collect();
        lengths.dedup();
        let (mut worth, mut found) = (Vec::new(), None);
        for some in lengths.chunks(4) {
            // Some are too short whatever is in the way: that is soon known.
            let alone: Vec<_> = some.par_iter().copied().filter(|&l| lies(&[as_long(l)], &[], self.stop)).collect();
            let from = worth.len();
            for l in alone {
                if crate::services::route::worth(&worth, l) {
                    worth.push(l);
                }
            }
            // Side by side, and those longer than one that lies are let go.
            let first = AtomicUsize::new(usize::MAX);
            let lain = |&(k, l): &(usize, f64)| {
                let lies = tried(l, &|| (self.stop)() || first.load(Ordering::Relaxed) < k);
                if lies {
                    first.fetch_min(k, Ordering::Relaxed);
                }
                lies
            };
            found = worth[from..].par_iter().copied().enumerate().find_first(lain).map(|(_, l)| l);
            if found.is_some() {
                break;
            }
        }
        let more = found.map(|l| format!("give it {} more length, (stretch {l}mm): it lies so {when}{without}", crate::services::route::exact(l - has)));
        let clear = on.map(|(part, _)| format!("ead it clear of {part}: move that, or raise, move or turn what holds the wire"));
        let hint = match (more, clear) {
            (Some(more), None) => more,
            (Some(more), Some(clear)) => format!("{more}. Or l{clear}"),
            (None, clear) => {
                let short = matches!(e, loose::Trouble::Short(..));
                let apart = if short { "bring its ends nearer to each other, or clear the way between them" } else { "move its ends farther apart, or turn them to where it goes" };
                let clear = clear.map_or(apart.into(), |clear| format!("l{clear}"));
                let tried = worth.iter().map(|l| format!("{l}")).collect::<Vec<_>>().join(", ");
                let none = if tried.is_empty() {
                    "none was found that bends so little between these ends".into()
                } else {
                    format!("tried at {tried} mm, it does not lie either{without}")
                };
                format!("{clear}. More length alone was not found to do: {none}")
            }
        };
        (what, hint)
    }
}

fn lost(lost: &moving::RunError, names: &[String], labels: &[String]) -> String {
    use moving::Portion;
    let wire = |i: usize| &names[lost.runs[i]];
    let mut why = trouble(lost.why, &lost.runs, names, labels);
    if !matches!(lost.why, Unsettled::Jump { .. }) {
        return why;
    }
    why.push_str(". One estimated walk from load carries the last rest across each gap");
    for step in &lost.portions {
        why.push_str(". ");
        match *step {
            Portion::Fit { from, to, disagreement } => {
                why.push_str(&format!("From t={from} to {to} the fitted paths keep length, bend and clearance"));
                if let Some(miss) = disagreement {
                    why.push_str(&format!(", but the rest is uncertain ({})", trouble(miss, &lost.runs, names, labels)));
                }
            }
            Portion::Gap { wire: i, from, to, ref parts, ref wires } => {
                why.push_str(&format!("From t={from} to {to} no path or bend is settled for '{}'", wire(i)));
                if parts.is_empty() && wires.is_empty() {
                    why.push_str(", its whole reach is clear of the other wires and parts");
                } else {
                    let near: Vec<_> = parts.iter().map(|&k| labels[k].as_str()).chain(wires.iter().map(|&k| wire(k).as_str())).take(4).collect();
                    why.push_str(&format!(", its reach may meet {}", near.join(", ")));
                    let more = parts.len() + wires.len() - near.len();
                    if more > 0 {
                        why.push_str(&format!(" and {more} others"));
                    }
                }
            }
            Portion::Left { from, to, why: miss } => {
                let cause = if matches!(miss, Unsettled::Jump { .. }) { "repeated jumps".into() } else { trouble(miss, &lost.runs, names, labels) };
                why.push_str(&format!("From t={from} to {to} the motion is not settled ({cause})"));
            }
        }
    }
    why
}

pub(super) fn trouble(why: Unsettled, runs: &[usize], names: &[String], labels: &[String]) -> String {
    let wire = |i: usize| &names[runs[i]];
    match why {
        Unsettled::Jump { wire: i, from, to, .. } => format!("the rest of '{}' jumps between t={from} and t={to}", wire(i)),
        Unsettled::Unknown { at, what: Unproven::Rest(i) } => format!("two walks disagree on the rest of '{}' at t={at}", wire(i)),
        Unsettled::Unknown { at, what } => {
            let reason = match what {
                Unproven::Inputs => "a motion input is out of range",
                Unproven::Fit(Some(i)) => return format!("at t={at}, the smooth path of '{}' could not be bounded", wire(i)),
                Unproven::Fit(None) => "the smooth path could not be bounded",
                Unproven::Part { wire: i, part } => return format!("at t={at}, clearance of wire '{}' against '{}' could not be shown", wire(i), labels[part]),
                Unproven::Wires => "clearance between wires could not be shown",
                Unproven::Rest(_) => unreachable!(),
            };
            format!("at t={at}, {reason}")
        }
        Unsettled::Rest(at, why) => {
            let names: Vec<_> = runs.iter().map(|&k| names[k].clone()).collect();
            format!("at t={at}, {}", wire_trouble(&names, why))
        }
        Unsettled::Port(p) => format!("a wire end cannot be followed at t={}", p.at),
    }
}
