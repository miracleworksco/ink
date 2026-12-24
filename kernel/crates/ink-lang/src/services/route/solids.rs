//! What holds and ties are made of, a mount and a tie, as solids of the model (std.ink, `hold-solids`,
//! `loose-tie-solids`): what the wires go round, and whether each has room where it stands.
use super::*;

/// How far one solid may be in another and still only touch it, mm: a mount is stuck to its face.
const TOUCH: f64 = 0.003;
/// The ways round a bundle a tie's lock is tried, degrees.
const TURNS: [f64; 12] = [0., 180., 90., 270., 45., 135., 225., 315., 22.5, 157.5, 202.5, 337.5];

/// A mount or a tie, where it stands.
#[derive(Clone)]
pub(super) struct Solid {
    pub(super) name: String,
    pub(super) hold: Option<usize>,
    pub(super) node: NodeId,
    pub(super) bounds: [I; 3],
}

/// Why wires are not laid: trouble that has yet to be put in words, or what already is.
pub(super) enum No {
    Trouble(loose::Trouble),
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
fn round(path: &[Piece], radius: f64) -> [I; 3] {
    path.iter().map(|p| p.bounds(radius)).reduce(|a, b| std::array::from_fn(|i| I::new(a[i].lo.min(b[i].lo), a[i].hi.max(b[i].hi)))).expect("a wire has a piece")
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
            out.push(Solid { name, hold, node, bounds: std::array::from_fn(|i| I::new(lo[i], hi[i])) });
        }
        Ok(out)
    }

    pub(super) fn route_tie_solids(&mut self, e: &Sexp, tie: &loose::Tied, ctx: &Ctx) -> R<Vec<Solid>> {
        let given = self.route_tie(tie);
        self.route_solids(e, "loose-tie-solids", given, &tie_name(tie), None, ctx)
    }

    /// Where solid f, in this box, is in another, or is not shown to be out of it.
    fn route_within(&mut self, (f, b): (NodeId, [I; 3]), other: NodeId, ctx: &Ctx) -> Option<V3> {
        self.route_fields(&[other]);
        if eval::eval_interval(&self.route_tapes[&other], ctx, b, None).lo > 0.0 {
            return None;
        }
        let both = self.g.max(f, other);
        let (lo, hi) = (b.map(|i| i.lo), b.map(|i| i.hi));
        let proof = ink_kernel::query::prove_empty(&Arc::new(Tape::new(&self.g, both)), ctx, lo, hi, None, self.finest(), TOUCH);
        match proof.verdict {
            ink_kernel::query::Verdict::Proven => None,
            ink_kernel::query::Verdict::Disproven { witness, .. } => Some(witness),
            ink_kernel::query::Verdict::Unknown { cell, .. } => {
                let [lo, hi] = cell.unwrap_or([lo, hi]);
                Some(mid(lo, hi))
            }
        }
    }

    /// Every hold has room where it is: what it grips of each wire is clear of the parts and of what holds are made of,
    /// and those are clear of the parts and of each other.
    pub(super) fn route_stands(&mut self, e: &Sexp, all: &holds::Loom) -> R<()> {
        let holds::Loom { wires, holds, solids, places, nodes, ctx, gap, .. } = all;
        for (h, hold) in holds.iter().enumerate() {
            let on: Vec<(usize, holds::Place)> = places.range((h, 0)..(h + 1, 0)).map(|(&(_, w), (p, _))| (w, *p)).collect();
            let own: Vec<usize> = (0..solids.len()).filter(|&s| solids[s].hold == Some(h)).collect();
            let around: Vec<NodeId> = nodes.iter().copied().chain(solids.iter().map(|s| s.node)).collect();
            let sizes: Vec<f64> =
                on.iter().flat_map(|(w, p)| [p.at[0], p.at[1], wires[*w].kind.radius]).chain([hold.grip, *gap, own.len() as f64, own.first().map_or(-1., |s| *s as f64)]).collect();
            let key = self.route_key("a hold", &(hold.at, hold.axes, sizes, self.finest()), &around, ctx);
            let clash = kept_route(crate::code(), key, || {
                for &(w, p) in &on {
                    let [a, b] = [-0.5, 0.5].map(|s| add(hold.on(p), scale(hold.axes[2], s * hold.grip)));
                    let bore = [Piece { a, b, arc: None }];
                    let drawn = |doc: &mut Self, r: f64| Ok((doc.route_drawn(e, &bore, r).map_err(Clash::Own)?, round(&bore, r)));
                    let (wide, bare) = (drawn(self, wires[w].kind.radius + gap)?, drawn(self, wires[w].kind.radius)?);
                    for &n in nodes {
                        if let Some(at) = self.route_within(wide, n, ctx) {
                            return Err(Clash::Wire(w, Err(n), at));
                        }
                    }
                    for (s, solid) in solids.iter().enumerate() {
                        if let Some(at) = self.route_within(if solid.hold == Some(h) { bare } else { wide }, solid.node, ctx) {
                            return Err(Clash::Wire(w, Ok(s), at));
                        }
                    }
                }
                for &s in &own {
                    for other in nodes.iter().map(|n| Err(*n)).chain((0..s).map(Ok)) {
                        if let Some(at) = self.route_within((solids[s].node, solids[s].bounds), other.map_or_else(|n| n, |o: usize| solids[o].node), ctx) {
                            return Err(Clash::Solid(s, other, at));
                        }
                    }
                }
                Ok(())
            });
            let Err(clash) = clash else { continue };
            let place = |p: V3| format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]);
            let what = |doc: &Self, by: Result<usize, NodeId>| {
                by.map_or_else(|n| doc.route_named(n).map_or("a part".to_string(), |n| format!("the part '{n}'")), |s| solids[s].name.clone())
            };
            return Err(match clash {
                Clash::Own(no) => no,
                Clash::Wire(w, by, at) => {
                    let own = by.is_ok_and(|s| solids[s].hold == Some(h));
                    let (what, name) = (what(self, by), &wires[w].name);
                    let how = if *gap > 0. { format!("in {what}, or nearer to it than {}", mm(*gap)) } else { format!("in {what}") };
                    let hint = if own {
                        "a (seat NAME X Y) is off the hold's origin: on a tie mount, whose bridge is 4.6 mm high, Y is that and the wire's radius or more"
                    } else {
                        "only a wire's own ends go into a part. Move or turn the hold, or cut the part there for the wire"
                    };
                    self.err_hint(e, format!("loose wire {name} would be {how}, where {} grips it, at {}", if own { "that" } else { &hold.name }, place(at)), Some(hint.into()))
                }
                Clash::Solid(s, by, at) => {
                    let what = what(self, by);
                    let hint = "move or turn the hold: its x is across the wires, its y off the face it is on, and a tie's lock is on its +x side";
                    self.err_hint(e, format!("{} would stand in {what}, at {}", solids[s].name, place(at)), Some(hint.into()))
                }
            });
        }
        Ok(())
    }

    /// Settled wires beside what is drawn with them: each clear of the mount and the tie that hold it, and each tie,
    /// its lock turned to where there is room, clear of all but what it only touches. `solids`: where in `around` those begin.
    pub(super) fn route_beside(&mut self, e: &Sexp, looms: &[loose::Loose], around: &[NodeId], solids: usize, ctx: &Ctx, settled: &loose::Settled) -> Result<Vec<loose::Tied>, No> {
        let trouble = |t| Err(No::Trouble(t));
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
