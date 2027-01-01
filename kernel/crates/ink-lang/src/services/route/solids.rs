//! What holds and ties are made of, a mount and a tie, as solids of the model (std.ink, `hold-solids`,
//! `loose-tie-solids`): what the wires go round, and whether each has room where it stands.
use super::*;

/// How far one solid may be in another and still only touch it, mm: a mount is stuck to its face.
pub(super) const TOUCH: f64 = 0.003;
/// The ways round a bundle a tie's lock is tried, degrees.
const TURNS: [f64; 12] = [0., 180., 90., 270., 45., 135., 225., 315., 22.5, 157.5, 202.5, 337.5];

/// A mount or a tie, where it stands.
#[derive(Clone)]
pub(super) struct Solid {
    pub(super) name: String,
    /// The holds it is of: a comb is one part and has many.
    pub(super) holds: Vec<usize>,
    pub(super) node: NodeId,
    pub(super) bounds: [I; 3],
    /// A part the model places: whether it has room there is asked of it as of any part.
    pub(super) placed: bool,
}

/// Why wires are not laid: trouble that has yet to be put in words, or what already is.
pub(super) enum No {
    Trouble(loose::Refusal),
    Own(InkError),
    /// Nobody has settled them yet, and this load may guess (`As::Guess`).
    Unsettled,
}

/// What stands where something else is.
enum Clash {
    /// A wire, where a hold grips it, in a part, by its node, or a solid.
    Wire(usize, Result<usize, NodeId>, V3),
    /// A solid, in a part or a solid before it.
    Solid(usize, Result<usize, NodeId>, V3),
    Own(InkError),
}

fn tie_name(tie: &loose::Tied) -> String {
    format!("the tie at ({:.1}, {:.1}, {:.1})", tie.at[0], tie.at[1], tie.at[2])
}

/// The box round pieces, a wire of this radius.
pub(super) fn round(path: &[Piece], radius: f64) -> [I; 3] {
    path.iter().map(|p| p.bounds(radius)).reduce(|a, b| std::array::from_fn(|i| I::new(a[i].lo.min(b[i].lo), a[i].hi.max(b[i].hi)))).expect("a wire has a piece")
}

/// Where in this box a field is under 0 deeper than a touch, or is not shown not to be.
pub(crate) fn shared(g: &graph::Graph, both: NodeId, ctx: &Ctx, b: [I; 3], finest: f64) -> Option<V3> {
    let (lo, hi) = (b.map(|i| i.lo), b.map(|i| i.hi));
    let proof = ink_kernel::query::prove_empty(&Arc::new(Tape::new(g, both)), ctx, lo, hi, None, finest, TOUCH);
    match proof.verdict {
        ink_kernel::query::Verdict::Proven => None,
        ink_kernel::query::Verdict::Disproven { witness, .. } => Some(witness),
        ink_kernel::query::Verdict::Unknown { cell, .. } => {
            let [lo, hi] = cell.unwrap_or([lo, hi]);
            Some(mid(lo, hi))
        }
    }
}

impl Doc {
    /// What a hold or a tie is made of, by std's word for it, each where it stands.
    pub(super) fn route_solids(&mut self, e: &Sexp, of: &str, given: Value, name: &str, hold: Option<usize>, ctx: &Ctx) -> R<Vec<Solid>> {
        let solids = self.std_call(of, vec![given], e)?;
        let Value::Vec(solids) = self.std_call("stand-solids", vec![solids], e)? else { return Err(self.err(e, format!("std's {of} gives a list"))) };
        let mut out = Vec::new();
        for solid in solids.iter() {
            let Value::Vec(solid) = solid else { return Err(self.err(e, format!("std's {of} gives (vec KIND FRAME SHAPE)"))) };
            let [Value::Str(kind), shape] = solid.as_slice() else { return Err(self.err(e, format!("std's {of} gives (vec KIND FRAME SHAPE)"))) };
            let node = self.as_field(shape.clone(), e)?;
            let name = if hold.is_some() { format!("the {kind} of {name}") } else { name.to_string() };
            let Some((lo, hi, _)) = self.bounded_at_load(e, &name, node, ctx)?.found else { continue };
            out.push(Solid { name, holds: hold.into_iter().collect(), node, bounds: std::array::from_fn(|i| I::new(lo[i], hi[i])), placed: false });
        }
        Ok(out)
    }

    pub(super) fn route_tie_solids(&mut self, e: &Sexp, tie: &loose::Tied, ctx: &Ctx) -> R<Vec<Solid>> {
        let given = self.route_tie(tie);
        self.route_solids(e, "loose-tie-solids", given, &tie_name(tie), None, ctx)
    }

    /// Where solid f, in this box, is in another, or is not shown to be out of it.
    pub(super) fn route_within(&mut self, (f, b): (NodeId, [I; 3]), other: NodeId, ctx: &Ctx) -> Option<V3> {
        self.route_fields(&[other]);
        if eval::eval_interval(&self.route_tapes[&other], ctx, b, None).lo > 0.0 {
            return None;
        }
        let both = self.g.max(f, other);
        shared(&self.g, both, ctx, b, self.finest())
    }

    /// Each hold in `which` has room where it is: what it grips of each wire is clear of the parts and of what holds are made of,
    /// and those are clear of the parts and of each other.
    /// Else which wires have none, and why.
    pub(super) fn route_stands(&mut self, e: &Sexp, all: &holds::Loom, which: std::ops::Range<usize>) -> R<Vec<(Vec<usize>, InkError)>> {
        let holds::Loom { wires, holds, solids, places, nodes, ctx, .. } = all;
        let mut out = Vec::new();
        for h in which {
            let hold = &holds[h];
            let on: Vec<(usize, holds::Place)> = places.range((h, 0)..(h + 1, 0)).map(|(&(_, w), (p, _))| (w, *p)).collect();
            let gap = on.iter().map(|(w, _)| wires[*w].gap).fold(0., f64::max);
            let around: Vec<NodeId> = nodes.iter().copied().chain(solids.iter().map(|s| s.node)).collect();
            let sizes: Vec<f64> = on.iter().flat_map(|(w, p)| [p.at[0], p.at[1], wires[*w].kind.radius]).chain([hold.grip, gap]).collect();
            // (Which solids are its own, and which the model places, decides what is asked of each.)
            let asked: Vec<(bool, bool)> = solids.iter().map(|s| (s.holds.contains(&h), s.placed)).collect();
            let key = self.route_key("a hold", &(hold.at, hold.axes, sizes, asked, self.finest()), &around, ctx);
            let clashes = kept_route(crate::code(), key, || {
                use rayon::prelude::*;
                let mut found: Vec<Clash> = Vec::new();
                let of_hold = |solid: &Solid| solid.holds.contains(&h);
                // One box round everything checked here. A part shown clear of it is clear of every grip,
                // mount and tie in it. Keep the others in order so the first clash named stays the same.
                let gripped = on.iter().map(|&(w, p)| {
                    let [a, b] = [-0.5, 0.5].map(|s| add(hold.on(p), scale(hold.axes[2], s * hold.grip)));
                    (w, Piece { a, b, arc: None })
                });
                let stands = (0..solids.len()).filter(|&s| of_hold(&solids[s]) && !solids[s].placed);
                let bounds = gripped.clone().map(|(w, p)| p.bounds(wires[w].kind.radius + gap)).chain(stands.clone().map(|s| solids[s].bounds));
                let Some(bounds) = bounds.reduce(holds::hull) else { return Ok(()) };
                let fields = self.route_fields(nodes);
                let near: Vec<_> =
                    nodes.par_iter().zip(&fields).filter_map(|(&n, field)| (!eval::eval_interval(field, ctx, bounds, None).clear_of_surface()).then_some(n)).collect();
                'wires: for (w, piece) in gripped {
                    let bore = [piece];
                    let drawn = |doc: &mut Self, r: f64| Ok::<_, Vec<Clash>>((doc.route_drawn(e, &bore, r).map_err(|no| vec![Clash::Own(no)])?, round(&bore, r)));
                    let (wide, bare) = (drawn(self, wires[w].kind.radius + gap)?, drawn(self, wires[w].kind.radius)?);
                    for &n in &near {
                        if let Some(at) = self.route_within(wide, n, ctx) {
                            found.push(Clash::Wire(w, Err(n), at));
                            continue 'wires;
                        }
                    }
                    for (s, solid) in solids.iter().enumerate() {
                        if let Some(at) = self.route_within(if of_hold(solid) { bare } else { wide }, solid.node, ctx) {
                            found.push(Clash::Wire(w, Ok(s), at));
                            continue 'wires;
                        }
                    }
                }
                'solids: for s in stands {
                    for other in near.iter().map(|n| Err(*n)).chain((0..solids.len()).filter(|&o| o < s && !(solids[o].placed && solids[o].holds.contains(&h))).map(Ok)) {
                        if let Some(at) = self.route_within((solids[s].node, solids[s].bounds), other.map_or_else(|n| n, |o: usize| solids[o].node), ctx) {
                            found.push(Clash::Solid(s, other, at));
                            break 'solids;
                        }
                    }
                }
                if found.is_empty() { Ok(()) } else { Err(found) }
            });
            let Err(clashes) = clashes else { continue };
            // (What is not shown clear once the time is up may be clear.)
            if self.nobody_waits()() {
                return Err(self.unwaited(e));
            }
            let place = |p: V3| format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]);
            let what = |doc: &Self, by: Result<usize, NodeId>| {
                by.map_or_else(|n| doc.route_named(n).map_or("a part".to_string(), |n| format!("the part '{n}'")), |s| solids[s].name.clone())
            };
            for clash in clashes {
                out.push(match clash {
                    Clash::Own(no) => return Err(no),
                    Clash::Wire(w, by, at) => {
                        let own = by.is_ok_and(|s| solids[s].holds.contains(&h));
                        // (A part with several holds is named by the one that is meant.)
                        let what = if by.is_ok_and(|s| own && solids[s].holds.len() > 1) { hold.name.clone() } else { what(self, by) };
                        let name = &wires[w].name;
                        let how = if gap > 0. { format!("in {what}, or nearer to it than {}", mm(gap)) } else { format!("in {what}") };
                        let hint = if own {
                            "a (seat NAME X Y) is off the hold's origin: on a tie mount, whose bridge is 4.6 mm high, Y is that and the wire's radius or more"
                        } else {
                            "only a wire's own ends go into a part. Move or turn the hold, or cut the part there for the wire"
                        };
                        (
                            vec![w],
                            self.err_hint(
                                e,
                                format!("loose wire {name} would be {how}, where {} grips it, at {}", if own { "that" } else { &hold.name }, place(at)),
                                Some(hint.into()),
                            ),
                        )
                    }
                    Clash::Solid(s, by, at) => {
                        let what = what(self, by);
                        let hint = "move or turn the hold: its x is across the wires, its y off the face it is on, and a tie's lock is on its +x side";
                        (on.iter().map(|o| o.0).collect(), self.err_hint(e, format!("{} would stand in {what}, at {}", solids[s].name, place(at)), Some(hint.into())))
                    }
                });
            }
        }
        Ok(out)
    }

    /// [`Self::route_beside`], where there was time for it: what is not shown clear once the time is up may be clear, and is no
    /// reason to refuse a wire or to turn a tie.
    pub(super) fn beside_in_time(
        &mut self,
        e: &Sexp,
        looms: &[loose::Loose],
        around: &[NodeId],
        solids: usize,
        ctx: &Ctx,
        settled: &loose::Settled,
    ) -> Result<Vec<loose::Tied>, No> {
        let found = self.route_beside(e, looms, around, solids, ctx, settled);
        if self.nobody_waits()() { Err(No::Own(self.unwaited(e))) } else { found }
    }

    /// Settled wires beside what is drawn with them: each clear of the mount and the tie that hold it, and each tie,
    /// its lock turned to where there is room, clear of all but what it only touches. `solids`: where in `around` those begin.
    fn route_beside(&mut self, e: &Sexp, looms: &[loose::Loose], around: &[NodeId], solids: usize, ctx: &Ctx, settled: &loose::Settled) -> Result<Vec<loose::Tied>, No> {
        // (Laid another way they may have room: it is asked among all.)
        let trouble = |t: loose::Trouble| Err(No::Trouble(loose::Refusal { looked: Some([[f64::NEG_INFINITY; 3], [f64::INFINITY; 3]]), ..t.into() }));
        let mut drawn = Vec::new();
        for (w, (l, path)) in looms.iter().zip(&settled.paths).enumerate() {
            let wire = (self.route_drawn(e, path, l.kind.radius).map_err(No::Own)?, round(path, l.kind.radius));
            drawn.push(wire);
            for &(k, _) in l.enters.iter().filter(|(k, _)| *k >= solids) {
                if let Some(at) = self.route_within(wire, around[k], ctx) {
                    return trouble(loose::Trouble::Part(w, at, k, true));
                }
            }
        }
        let mut before: Vec<NodeId> = Vec::new();
        let mut ties = settled.ties.clone();
        for (t, tie) in ties.iter_mut().enumerate() {
            let (first, up) = (tie.across, cross(tie.along, tie.across));
            let mut found = Err(None);
            for turn in TURNS {
                let (s, c) = f64::to_radians(turn).sin_cos();
                tie.across = add(scale(first, c), scale(up, s));
                let solids = self.route_tie_solids(e, tie, ctx).map_err(No::Own)?;
                let mut clash = None;
                for solid in &solids {
                    let own = (solid.node, solid.bounds);
                    let in_it = |doc: &mut Self, n: NodeId, by| doc.route_within(own, n, ctx).map(|at| (at, by));
                    clash = around.iter().enumerate().find_map(|(k, &n)| in_it(self, n, Ok(k)));
                    clash = clash.or_else(|| drawn.iter().enumerate().find_map(|(w, d)| in_it(self, d.0, Err(loose::Beside::Wire(w)))));
                    clash = clash.or_else(|| before.iter().enumerate().find_map(|(k, &n)| in_it(self, n, Err(loose::Beside::Tie(k)))));
                    if clash.is_some() {
                        break;
                    }
                }
                match clash {
                    None => {
                        found = Ok(solids);
                        break;
                    }
                    Some(clash) if matches!(found, Err(None)) => found = Err(Some(clash)),
                    Some(_) => {}
                }
            }
            match found {
                Ok(solids) => before.extend(solids.iter().map(|s| s.node)),
                Err(clash) => {
                    let (at, by) = clash.expect("a turn was tried");
                    return trouble(loose::Trouble::Tie(t, at, by));
                }
            }
        }
        Ok(ties)
    }
}
