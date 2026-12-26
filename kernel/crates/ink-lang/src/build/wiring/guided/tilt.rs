//! A clamp fixes the material on each side. Continue each loaded rest in
//! the frame of its clamps, where only gravity and other bodies move.
use super::*;
use ink_core::v3::{add, scale};
use ink_route::moving::{Drive, Gravity, Run as Moving};

impl Doc {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn follow_guided(&mut self, c: &Sexp, loom: &Loom, frees: &[Free], i: usize, on: Xf, near: &[Near], gaps: &[f64], laid: &mut Laid, down: V3) -> R<Option<NodeId>> {
        let f = &frees[i];
        let Some((a, b)) = self.span_here().into_iter().chain(self.round_span()).reduce(|(a, b), (c, d)| (a.min(c), b.max(d))) else { return Ok(None) };
        let drive = Drive { var: Var::T, lo: a.min(0.), hi: b.max(0.), at: 0., tol: (0., 0.) };
        let mut axes = self.gravity_at(&on, down);
        if !axes.iter().any(|&n| self.g.depends_on_t(n)) || laid.clamped.len() != laid.held.len() + 1 || !laid.refused.is_empty() || f.out_of.iter().any(Option::is_some) {
            return Ok(None);
        }
        let asm = format!("{}/", self.building.as_ref().unwrap().asm.name);
        let Asked { asks, near: nodes, .. } = self.group_asked(c, loom, frees, &[i], Some(on), &HashMap::new(), near, gaps)?;
        let ask = &asks[0];
        let gap = ask.gap;
        let grips: Vec<_> = f.steps.iter().filter_map(|s| if let Way::Held(h) = s { Some(*h) } else { None }).collect();
        let mut roots: Vec<_> = nodes.iter().map(|n| n.1).chain(axes).collect();
        let ctx = self.load_ctx_for(&roots);
        let params: Vec<_> = self.params_read(&roots).into_iter().filter(|k| !self.solved_params.contains(k)).collect();
        let mut over = ctx.clone();
        over.t_span = Some((drive.lo, drive.hi));
        if self.solves_read(&roots).iter().any(|&i| self.guard_over(i, &over).map_or(self.solves[i].on_t, |r| r.is_err())) {
            return Ok(None);
        }
        self.hold_route(&ctx, axes.iter_mut());
        let joins = crate::motion::playback_knots(&self.g, &axes, &ctx.params, (drive.lo, drive.hi));
        let tapes = axes.map(|n| Tape::new(&self.g, n));
        let mut shapes = Vec::new();
        let mut cut = HashSet::new();
        let stop = self.nobody_waits();
        let here = self.identity();
        for (leg, start) in laid.clamped.iter().enumerate() {
            let radius = start.kind.radius;
            if start.ends.iter().any(|p| p.lead < radius) {
                return Ok(None);
            }

            let mut labels = Vec::new();
            roots.clear();
            for (label, node, theirs) in &nodes {
                let extra = self.g.constant((theirs - gap).max(0.));
                let mut part = self.g.sub(*node, extra);
                for (k, p) in start.ends.iter().enumerate() {
                    let h = if k == 0 { leg.checked_sub(1) } else { Some(leg) }.and_then(|j| grips.get(j));
                    let socket = if let Some(&h) = h {
                        let hold = &loom.holds[h];
                        let part = hold.part.as_ref().and_then(|p| p.path.strip_prefix(&asm));
                        part.is_some_and(|p| label.strip_prefix(p).is_some_and(|s| s.is_empty() || s.starts_with('/'))) || *label == tie_of(hold)
                    } else {
                        ask.into[k].iter().any(|&(n, _)| n == *node)
                    };
                    if socket {
                        cut.insert(*node);
                        let to = add(p.point, scale(p.exit, p.lead + ink_route::mouth(radius)));
                        let m = crate::wiring::Met { body: String::new(), part: String::new(), radius, at: [p.point, to], on: None, copper: None, flat: None };
                        let hole = self.met_there(&m, gap, &here, None);
                        let outside = self.g.neg(hole);
                        part = self.g.max(part, outside);
                    }
                }
                labels.push(label.clone());
                roots.push(part);
            }
            for (j, &shape) in shapes.iter().enumerate() {
                let mut part = shape;
                if j + 1 == leg {
                    let ball = self.ball(start.ends[0].point, 2. * radius + gap);
                    let outside = self.g.neg(ball);
                    part = self.g.max(part, outside);
                }
                labels.push(f.body.clone());
                roots.push(part);
            }
            self.hold_route(&ctx, roots.iter_mut());
            let fields = self.route_fields(&roots);
            roots.extend(axes);
            let key = self.route_key("clamped wire", &(start, &drive, gap, &joins), &roots, &ctx);
            let followed = crate::services::route::kept_route(ink_route::code(), key, || {
                let answer = start.follow(&drive, fields, &ctx, Gravity::Turning(&tapes, &ctx), gap, &joins, &stop);
                if stop() { Err(self.unwaited(c)) } else { Ok(answer) }
            })?;
            let answer = match followed {
                Ok(a) => a,
                Err(why) => {
                    let reason = free::trouble(why, &[0], std::slice::from_ref(&f.body), &labels);
                    return self.rest_guard(c, &ctx, &params, true, format!("guided wire motion not settled. {reason}")).map(Some);
                }
            };
            let ends = start.ends(&mut self.g);
            let run = Moving { ends: ends.each_ref(), kind: start.kind, length: start.length };
            let drawn = run.drawn(&mut self.g, &drive, &answer);
            let said = self.route_moved(&answer, &drawn);
            let up = Value::list(ends[0].nodes[2].map(|n| Value::Field(n, None)).to_vec());
            let path = self.std_call("moving-path", vec![said, up], c)?;
            let r = Value::Field(self.g.constant(radius), None);
            shapes.push(self.std_field("moving-wire", vec![path, r], c)?);
        }
        let shape = self.reduce(BinOp::Min, &shapes);
        // The arc fit represents the motion. Exactly at load use the original
        // field, avoiding even the round-off of reconstructing a circular arc.
        // Check that field separately before reusing any clearance proof.
        let mut whole = Vec::new();
        let rider = self.rigid_in(&f.on[0]);
        for n in near {
            let Near::Part(p) = n else { continue };
            if self.has_chain(&p.child) {
                continue;
            }
            let local = self.part_solids(c, p, Some(on), &rider)?;
            let placed = self.solids_of(&p.path, &p.child, &p.at).map_err(|m| self.err(c, m))?;
            for (path, world) in placed {
                let mut pieces = local.iter().filter(|(k, _)| *k == path);
                if let Some((_, part)) = pieces.next()
                    && pieces.next().is_none()
                    && !cut.contains(part)
                    && nodes.iter().any(|n| n.1 == *part)
                {
                    whole.push((*part, world));
                }
            }
        }
        let fields = self.route_fields(&whole.iter().map(|p| p.0).collect::<Vec<_>>());
        let clear: Vec<_> = whole.into_iter().zip(fields).filter_map(|((_, world), field)| laid.clear_at_load(&field, &ctx).then_some(world)).collect();
        let t = self.g.var(Var::T);
        let back = self.g.neg(t);
        let away = self.g.min(t, back);
        laid.node = self.g.select(away, shape, laid.node);
        let placed = self.stretch_placed(laid.node, Some(on));
        self.followed_clear(placed, (drive.lo, drive.hi), &ctx.params, clear);
        self.load_t.push(((drive.lo, drive.hi), self.form_at.clone()));
        self.rest_guard(c, &ctx, &params, false, "the motion was followed with the other sliders at their load values".into()).map(Some)
    }
}
