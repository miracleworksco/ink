//! Cables, ribbons and loose wires as a model asks for them: what it says of each is read here, and laid by `ink_route`.
pub(crate) mod ahead;
mod holds;
mod pieces;
mod said;
mod solids;
use super::*;
use ink_core::v3::{add, cross, direction, dot, mid, norm, scale, sub, unit};
use ink_route::{Cable, Piece, Port, folds, loose, moving};
use said::{given, mm};

static KEPT: std::sync::Mutex<Vec<(u128, Arc<dyn std::any::Any + Send + Sync>)>> = std::sync::Mutex::new(Vec::new());
const KEPT_MAX: usize = 64;

#[cfg(test)]
thread_local! {
    /// How many times this thread found what was not kept.
    pub(crate) static FOUND: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What was laid for this key by this code, in memory or on disk, or is now and kept.
fn kept_route<T: Clone + Send + Sync + serde::Serialize + serde::de::DeserializeOwned + 'static, E>(
    code: u128,
    key: Option<u128>,
    find: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let Some(key) = key.map(|k| ink_kernel::cache::key(code, k)) else { return find() };
    let kept = || KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = kept().iter().find(|k| k.0 == key).and_then(|k| k.1.downcast_ref::<T>()) {
        return Ok(hit.clone());
    }
    let laid = match ink_kernel::cache::load("route-pieces", key) {
        Some(laid) => laid,
        None => {
            #[cfg(test)]
            FOUND.with(|n| n.set(n.get() + 1));
            let laid = find()?;
            ink_kernel::cache::store("route-pieces", key, &laid);
            laid
        }
    };
    let mut kept = kept();
    if !kept.iter().any(|k| k.0 == key) {
        if kept.len() >= KEPT_MAX {
            kept.remove(0);
        }
        kept.push((key, Arc::new(laid.clone())));
    }
    Ok(laid)
}

/// Whether two boxes have a place in common.
fn meet(a: &[I; 3], b: &[I; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.lo <= b.hi && b.lo <= a.hi)
}

/// What of a loose wire's two ends gives it no room to bend between them, and what would.
fn cramped(wire: &loose::Loose) -> Option<(String, String)> {
    if !wire.stops.is_empty() {
        return None;
    }
    let (bend, free) = (wire.kind.bend, |p: Port| add(p.point, scale(p.exit, p.lead)));
    let way = sub(free(wire.b), free(wire.a));
    let far = norm(way);
    // Ends in line with each other: a wire between them is an S of two arcs, or of two quarter turns.
    if dot(wire.a.exit, wire.b.exit) < -0.99 {
        let along = dot(way, wire.a.exit);
        let aside = (far * far - along * along).max(0.0).sqrt();
        let need = if aside < 2.0 * bend { (aside * (4.0 * bend - aside)).sqrt() } else { 2.0 * bend };
        if along < need && along > -bend {
            return Some((
                format!(
                    "Between its leads its two ends are {} apart and {} aside of each other, and a wire that bends to {bend:.1} mm needs {} for that",
                    mm(along.max(0.0)),
                    mm(aside),
                    mm(need)
                ),
                format!("move them {} farther apart, or into line", mm(need - along)),
            ));
        }
    }
    let away = [("first", wire.a, way), ("last", wire.b, scale(way, -1.0))].into_iter().find(|(_, p, to)| dot(p.exit, *to) < -0.3 * far);
    away.map(|(which, p, _)| {
        let faces = p.exit.map(|x| if x.abs() < 5e-3 { 0.0 } else { x });
        (
            format!("Its {which} end faces ({:.2}, {:.2}, {:.2}), away from its other end", faces[0], faces[1], faces[2]),
            format!("turn that end to where the wire goes, or give it some {} more to come round in", mm(std::f64::consts::PI * bend)),
        )
    })
}

impl Doc {
    fn route_number(&mut self, e: &Sexp, v: &Value) -> R<f64> {
        let f = self.as_field(v.clone(), e)?;
        let n = self.const_of(e, f)?;
        if !n.is_finite() {
            return Err(self.err(e, "routing needs finite dimensions and directions"));
        }
        Ok(n)
    }

    fn route_vector(&mut self, e: &Sexp, v: &Value) -> R<V3> {
        Ok(self.route_live(e, v, false)?.0)
    }

    /// A point or direction, as numbers and as formulas. Where `live` a coordinate may read t (a port on a moving
    /// part): it is read where the model loads.
    fn route_live(&mut self, e: &Sexp, v: &Value, live: bool) -> R<(V3, [NodeId; 3])> {
        let Value::Vec(v) = v else { return Err(self.err(e, "expected a 3D point or direction")) };
        let [x, y, z] = v.as_slice() else { return Err(self.err(e, "expected a 3D point or direction")) };
        let mut out = [0.0; 3];
        let mut nodes = [0; 3];
        for (i, c) in [x, y, z].into_iter().enumerate() {
            let f = self.as_field(c.clone(), e)?;
            nodes[i] = f;
            if live && self.g.depends_on_t(f) && !self.g.depends_on_spatial(f) {
                let t0 = self.load_ctx_for(&[f]).t;
                let t0 = self.g.constant(t0);
                let at_load = self.g.subst(f, &[(Var::T, t0)]);
                out[i] = self.route_number(e, &Value::Field(at_load, None))?;
            } else {
                out[i] = self.route_number(e, c)?;
            }
        }
        Ok((out, nodes))
    }

    /// A connector's port where the model loads, and its point, exit and row as formulas. What params it reads are
    /// noted as a cable's (`by_cable`).
    fn route_port(&mut self, e: &Sexp, env: &mut Env) -> R<(Port, [[NodeId; 3]; 3])> {
        let port = Value::Vec(self.list(e, env)?);
        self.route_port_value(e, &port)
    }

    fn route_port_value(&mut self, e: &Sexp, port: &Value) -> R<(Port, [[NodeId; 3]; 3])> {
        let Value::Vec(port) = port else { return Err(self.err(e, "expected (cable-port point exit lead row)")) };
        // A terminal is a port with its name after it.
        let ([point, exit, lead, row] | [point, exit, lead, row, Value::Str(_)]) = port.as_slice() else {
            return Err(self.err(e, "expected (cable-port point exit lead row), or a terminal"));
        };
        let lead = self.route_number(e, lead)?;
        self.by_cable(|me| {
            let (point, p) = me.route_live(e, point, true)?;
            let (exit, x) = me.route_live(e, exit, true)?;
            let exit = unit(exit);
            let (row, r) = me.route_live(e, row, true)?;
            let row = unit(row);
            if exit == [0.0; 3] || row == [0.0; 3] || dot(exit, row).abs() > 1e-8 || lead < 0.0 {
                return Err(me.err(e, "cable-port needs perpendicular exit and row directions and a nonnegative lead"));
            }
            Ok((Port { point, exit, lead, row }, [p, x, r]))
        })
    }

    fn ports_read_t(&self, end: &[[NodeId; 3]; 3]) -> bool {
        end.iter().flatten().any(|&n| self.g.depends_on_t(n))
    }

    /// What moves a cable over a range known here: the param a viewer sweeps, where its ports or obstacles read
    /// it, or t, where its ports do and the motion is stated. With it the values its ports are read at, and where its
    /// obstacles are: over all they range over (`load_scope`) but the drive. None: it is laid out once.
    fn route_drive(&mut self, e: &Sexp, ends: &[[[NodeId; 3]; 3]; 2], obstacles: &[NodeId], over: &Ctx) -> R<Option<(moving::Drive, Ctx, Ctx)>> {
        let ports: Vec<NodeId> = ends.iter().flatten().flatten().copied().collect();
        let read = [ports.as_slice(), obstacles].concat();
        let reads_t = ends.iter().any(|x| self.ports_read_t(x));
        let (mut still, mut around) = (Ctx::new(0.0, self.load_params()), over.clone());
        let swept = self.sweeping().cloned();
        // By its whole name: this runs in std, which sees none of the model's.
        let param = swept.and_then(|s| Some((self.params.iter().position(|p| p.name == s.name)?, s))).filter(|(k, _)| self.params_read(&read).contains(k));
        let mut drive = if let Some((k, s)) = param {
            (still.t, around.t) = (s.t, s.t);
            // A cable that follows t too is held at the moment, and its obstacles with it.
            around.t_span = over.t_span.filter(|_| !reads_t).map(|(a, b)| (a.min(s.t), b.max(s.t)));
            around.p_spans = ink_core::eval::ParamSpans::new(over.p_spans.iter().filter(|x| x.k != k as u32).map(|x| (x.k, x.span)));
            moving::Drive { var: Var::Param(k as u32), lo: s.lo, hi: s.hi, at: still.params[k], tol: self.params[k].tol.map_or((0.0, 0.0), |(a, b)| (a.min(0.0), b.max(0.0))) }
        } else {
            let file = crate::Scope { file: self.running.last().copied().unwrap_or(self.scope.file) };
            let Some((a, b)) = self.span_of(file).filter(|_| reads_t) else { return Ok(None) };
            around.t_span = None;
            moving::Drive { var: Var::T, lo: a.min(0.0), hi: b.max(0.0), at: 0.0, tol: (0.0, 0.0) }
        };
        let name = self.drive_name(&drive);
        if !(drive.lo < drive.hi) {
            return Ok(None);
        }
        drive.at = drive.at.clamp(drive.lo, drive.hi);
        if !(moving::LONG[0]..=moving::LONG[1]).contains(&(drive.hi - drive.lo)) {
            return Err(self.err(e, format!("a cable does not follow {name} in [{:e}, {:e}]: the range is too narrow or too wide to work out a motion over", drive.lo, drive.hi)));
        }
        // Where a solve puts its unknowns is known here for one moment alone (an estimate's is always 0).
        let moves = |&&i: &&usize| {
            let s = &self.solves[i];
            match drive.var {
                Var::Param(k) => s.reads.contains(&(k as usize)) || s.on_t && still.t != 0.0,
                _ => s.on_t,
            }
        };
        if self.solves_read(&read).iter().filter(moves).any(|&i| crate::estimate::Estimate::of(&self.ext[self.solves[i].ext]).is_none()) {
            return Err(self.err_hint(
                e,
                format!("a cable does not follow {name} where a solve reads it: what the cable runs to or past is placed by one"),
                Some("place the ports and obstacles by formulas of it, or leave what the solve moves out of the obstacles".into()),
            ));
        }
        Ok(Some((drive, still, around)))
    }

    /// A port as formulas of the drive alone, all else at the values the model loads with.
    fn route_end(&mut self, nodes: [[NodeId; 3]; 3], lead: f64, drive: &moving::Drive, still: &Ctx) -> moving::End {
        let read = self.params_read(&nodes.concat());
        let mut held: Vec<(Var, NodeId)> =
            read.into_iter().map(|k| (Var::Param(k as u32), still.params[k])).filter(|(v, _)| *v != drive.var).map(|(v, x)| (v, self.g.constant(x))).collect();
        if drive.var != Var::T {
            let t = self.g.constant(still.t);
            held.push((Var::T, t));
        }
        let nodes = nodes.map(|v| v.map(|n| self.g.subst(n, &held)));
        moving::End::new(&self.g, nodes, lead)
    }

    /// Where the model's own file asks for the cable, the innermost call from outside std: its file, line and
    /// scope, and how it is said.
    fn route_site(&self) -> (Arc<str>, u32, Scope, String) {
        let (file, line) = match self.calls.iter().rev().find(|c| &*c.1 != "std") {
            Some((_, file, line)) => (file.clone(), *line),
            None => (self.file.clone(), 0),
        };
        let scope = self.files.iter().position(|f| *f.name == *file).map_or(self.scope, |i| Scope { file: i as u32 });
        let short = std::path::Path::new(&*file).file_name().map_or(file.to_string(), |n| n.to_string_lossy().into_owned());
        let site = format!("{short}:{line}");
        (file, line, scope, site)
    }

    /// A cable is routed once, where the model loads. Where its port at `end` ("from" or "to") reads t, it is
    /// claimed to stay where the cable was routed to over the motion, its point, its exit and its row: value =
    /// -(|p - p0| + |exit - exit0| + |row - row0|) >= 0, decided to 1e-6. And the model is told so as it loads.
    fn route_follows(&mut self, end: &str, port: Port, live: [[NodeId; 3]; 3]) {
        let (file, line, scope, site) = self.route_site();
        let norm3 = |me: &mut Self, v: [NodeId; 3]| {
            let sq: Vec<NodeId> = v.iter().map(|&c| me.g.un(UnOp::Square, c)).collect();
            let s = me.g.add(sq[0], sq[1]);
            let s = me.g.add(s, sq[2]);
            me.g.un(UnOp::Sqrt, s)
        };
        let off = |me: &mut Self, v: [NodeId; 3], at: V3, unit: bool| {
            let v = if unit {
                let n = norm3(me, v);
                v.map(|c| me.g.bin(BinOp::Div, c, n))
            } else {
                v
            };
            let d = std::array::from_fn(|i| {
                let k = me.g.constant(at[i]);
                me.g.sub(v[i], k)
            });
            norm3(me, d)
        };
        let moved = off(self, live[0], port.point, false);
        let turned = off(self, live[1], port.exit, true);
        let rolled = off(self, live[2], port.row, true);
        let sum = self.g.add(moved, turned);
        let sum = self.g.add(sum, rolled);
        let value = self.g.neg(sum);
        // One line can make many cables, each at ports of its own. The value holds the port it was routed to: the
        // same formula is the same claim.
        let stated = format!("cable:{site}/{end}");
        if self.asserts.iter().any(|x| x.name.starts_with(&stated) && matches!(x.claim, Claim::Value(v, ..) if v == value)) {
            return;
        }
        let name = self.route_claim(stated);
        let text = "the cable's end stays on its port over the motion: value = -(|point - point0| + |exit - exit0| + |row - row0|) >= 0. \
                    A cable is routed once, where the model loads, and does not follow a port that moves"
            .to_string();
        let terms = vec![("moved-mm".to_string(), moved), ("turned".to_string(), turned), ("rolled".to_string(), rolled)];
        self.asserts.push(AssertDef {
            name: name.clone(),
            claim: Claim::Value(value, Cmp::Ge, 0.0),
            text,
            bound: None,
            res: None,
            accuracy: Some(1e-6),
            quantity: None,
            file,
            scope,
            line,
            terms,
            fixed: Vec::new(),
        });
        self.warn_once(format!(
            "{site}: the cable's '{end}' port reads t: the cable is routed once, where the model loads, and does not follow it (claim {name} checks it stays). \
             State the motion, (t-span A B), before a wire-bundle, ribbon-cable or route-path to have it follow; a (folded RADIUS) ribbon does not"
        ));
    }

    /// The name, or the first of name-2, name-3 .. no claim has yet.
    fn route_claim(&self, name: String) -> String {
        let taken = |n: &String| self.asserts.iter().any(|x| x.name == *n);
        if taken(&name) { (2..).map(|i| format!("{name}-{i}")).find(|n| !taken(n)).expect("a free name") } else { name }
    }

    /// The rows of a cable laid out once, as it was laid out: where one reads t, where the model loads. A ribbon
    /// drawn from the live row would turn, though its path stays.
    fn route_rows(&mut self, ports: [Port; 2], live: [[[NodeId; 3]; 3]; 2]) -> [Value; 2] {
        std::array::from_fn(|i| {
            let row = live[i][2];
            let still = !row.iter().any(|&n| self.g.depends_on_t(n));
            Value::list((0..3).map(|k| Value::Field(if still { row[k] } else { self.g.constant(ports[i].row[k]) }, None)).collect())
        })
    }

    /// The claims of a cable laid out once (`route_follows`), at each end that reads t.
    fn route_held(&mut self, ports: [Port; 2], live: [[[NodeId; 3]; 3]; 2]) {
        for ((end, port), live) in ["from", "to"].into_iter().zip(ports).zip(live) {
            if self.ports_read_t(&live) {
                self.route_follows(end, port, live);
            }
        }
    }

    /// A cable followed over all its drive takes: formulas of it.
    #[allow(clippy::too_many_arguments)]
    fn route_followed(&mut self, e: &Sexp, drive: moving::Drive, around: Ctx, ends: [moving::End; 2], nodes: &[NodeId], cable: Cable) -> R<Value> {
        let key = {
            let mut fp = graph::Fingerprint::default();
            // Which param it is, and the values of the rest, are held below.
            let by = moving::Drive { var: if drive.var == Var::T { Var::T } else { Var::Param(0) }, ..drive.clone() };
            fp.str("a cable followed").str(&format!("{:?}", (cable, by, ends.each_ref().map(|x| x.lead), around.t, around.t_span)));
            // A param is known by its value, so one that takes many by which of them it is: two at one value now are
            // not one later.
            let mut params = around.params.clone();
            let mut stands = |k: u32, i: usize| params[k as usize] = f64::from_bits(0x7ff8_5eed_0000_0000 | i as u64);
            fp.word(around.p_spans.iter().count() as u64);
            for (i, s) in around.p_spans.iter().enumerate() {
                fp.f64(s.span.0).f64(s.span.1);
                stands(s.k, 1 + i);
            }
            if let Var::Param(k) = drive.var {
                stands(k, 0);
            }
            let roots: Vec<NodeId> = ends.iter().flat_map(|x| x.nodes.concat()).chain(nodes.iter().copied()).collect();
            for x in self.g.fingerprint_roots(&roots, &params, false) {
                fp.key(x);
            }
            fp.value()
        };
        let ends = [&ends[0], &ends[1]];
        let found = kept_route(ink_route::code(), Some(key), || cable.follow(&drive, ends, self.route_fields(nodes), &around));
        let followed = found.map_err(|(lost, need)| self.route_lost(e, &drive, lost, need, cable.length, cable.bend))?;
        if drive.var == Var::T {
            self.load_t.push(((drive.lo, drive.hi), self.form_at.clone()));
        }
        self.route_kept_length(&followed, &drive);
        let drawn = followed.drawn(&mut self.g, &drive, ends, cable);
        Ok(Value::list(drawn.iter().map(|c| self.route_moved(&followed, c)).collect()))
    }

    /// How a drive is said: "t", or the param swept.
    fn drive_name(&self, drive: &moving::Drive) -> String {
        match drive.var {
            Var::Param(k) => self.params[k as usize].name.clone(),
            _ => "t".into(),
        }
    }

    /// What was proven of a moving cable as the model loaded, as a claim: how far any conductor strays from its
    /// length, as it is an arc's joints that are followed and not its length.
    fn route_kept_length(&mut self, cable: &moving::Followed, drive: &moving::Drive) {
        let (file, line, scope, site) = self.route_site();
        let name = self.route_claim(format!("cable:{site}/length"));
        let text = format!(
            "every conductor keeps its {} mm for all {} in [{}, {}]: value = the most any is off it, in mm, bounded over the whole range as the model loaded, <= {}",
            cable.length,
            self.drive_name(drive),
            drive.lo,
            drive.hi,
            moving::OFF
        );
        let (off, bend) = (self.g.constant(cable.off), self.g.constant(cable.bend));
        self.asserts.push(AssertDef {
            name,
            claim: Claim::Value(off, Cmp::Le, moving::OFF),
            text,
            bound: None,
            res: None,
            accuracy: Some(1e-6),
            quantity: None,
            file,
            scope,
            line,
            terms: vec![("tightest-bend-mm".to_string(), bend)],
            fixed: Vec::new(),
        });
    }

    fn route_lost(&self, e: &Sexp, drive: &moving::Drive, lost: moving::Lost, need: Option<(f64, f64)>, length: Option<f64>, bend: f64) -> InkError {
        use ink_route::Why;
        use moving::Loss;
        let name = self.drive_name(drive);
        let when = |u: f64| if u.abs() < 1e12 { format!("{name} = {}", (u * 1e4).round() / 1e4) } else { format!("{name} = {u:e}") };
        let over = format!("over {name} in [{}, {}]", drive.lo, drive.hi);
        let cable = length.map_or("this cable".to_string(), |l| format!("cable length {}", given(l, need.map_or(f64::INFINITY, |n| n.0))));
        if let Some((need, at)) = need {
            return self.err_hint(
                e,
                format!("{cable} is too short for its motion, from {}: {over} the shortest clear layout found needs {} (at {})", when(lost.at), mm(need), when(at)),
                Some(format!("use a cable at least {} long, or bring the ports closer there", mm(need))),
            );
        }
        let (trouble, hint) = match lost.why {
            Loss::Pose(Why::Short) => ("it is too short to reach the far port".to_string(), "use a longer cable, or bring the ports closer there"),
            Loss::Pose(Why::Long) => (
                format!("it is more than this router lays out with a {bend} mm bend radius: {} arcs of at most 2.5 radians", ink_route::MOST_ARCS),
                "check the length's units, or route it as shorter cables joined at a connector",
            ),
            Loss::Pose(Why::Leads) => (
                "a straight lead of it meets an obstacle, which no length clears".to_string(),
                "check port clearance (omit the mating housings), or move the obstacle back from the ports",
            ),
            Loss::Pose(Why::Blocked) => {
                ("it meets an obstacle".to_string(), "check port clearance (omit the mating housings), give the slack more room, or try another routing direction")
            }
            Loss::Pose(Why::Bend) => (format!("it would bend tighter than the {bend} mm bend radius"), "try another length or routing direction, or give the slack more room"),
            Loss::Pose(Why::Crowded) => ("its wires cannot keep their gap".to_string(), "try another length or routing direction, or turn the ports less"),
            Loss::Pose(Why::Reach) => ("no layout of it meets the far port".to_string(), "try another length, or turn the ports less"),
            Loss::Leans(i) => (
                format!("the '{}' port's row is not square to its exit", ["from", "to"][i]),
                "give the port an exit and a row that stay perpendicular as it moves, such as two axes of one frame (port-at)",
            ),
            Loss::Jumps => (
                "it jumps there from one shape to another, as a cable pressed past an edge or turned too far does".to_string(),
                "try another length or routing direction, or a gentler motion",
            ),
        };
        self.err_hint(e, format!("{cable} does not follow its ports {over}: at {} {trouble}", when(lost.at)), Some(hint.into()))
    }

    fn route_refusal(&self, e: &Sexp, no: ink_route::Refusal, length: Option<f64>, bend: f64) -> InkError {
        use ink_route::Why;
        let ink_route::Refusal { why, near, wire } = no;
        let (msg, hint) = match (why, length) {
            (Some((Why::Short, need)), Some(l)) => (
                match need {
                    Some(n) => format!("cable length {} is too short: the shortest clear route found needs {}", given(l, n), mm(n)),
                    None => format!("cable length {} is too short to reach the far port clear of obstacles", given(l, f64::INFINITY)),
                },
                match need {
                    Some(n) => format!("use a cable at least {} long, or bring the ports closer", mm(n)),
                    None => "use a longer cable, or bring the ports closer".into(),
                },
            ),
            (Some((Why::Long, _)), Some(l)) => (
                format!(
                    "cable length {} is more than this router lays out with a {bend} mm bend radius: {} arcs of at most 2.5 radians, about {} of free run",
                    given(l, f64::INFINITY),
                    ink_route::MOST_ARCS,
                    mm(ink_route::MOST_ARCS as f64 * 2.5 * bend)
                ),
                "check the length's units, or route it as shorter cables joined at a connector".into(),
            ),
            (Some((Why::Leads, _)), _) => (
                "a cable's straight lead meets an obstacle: no length can clear it".into(),
                "check port clearance (omit the mating housings), or move the obstacle back from the ports".into(),
            ),
            (Some((why, found)), Some(l)) => {
                let trouble = match why {
                    Why::Bend => format!("its slack would bend tighter than the {bend} mm bend radius"),
                    Why::Crowded => "its wires cannot keep their gap".into(),
                    Why::Blocked => "its slack meets an obstacle in every direction tried".into(),
                    _ => "no layout of it meets the far port".into(),
                };
                let shorter = found.map_or(String::new(), |f| format!(", a shorter cable (the shortest clear route found is {})", mm(f)));
                (
                    format!("cable length {} does not lay out here: {trouble}", given(l, f64::INFINITY)),
                    format!("try another routing direction{shorter}, or give the slack more room"),
                )
            }
            _ => match wire {
                Some((i, n)) => (
                    format!(
                        "wire {} of {n} finds no route clear of {} with these leads and bend radius: the pin rows are turned, so the wires must cross, each bridging those before it",
                        i + 1,
                        if i == 1 { "wire 1".to_string() } else { format!("wires 1 to {i}") },
                    ),
                    "give the wires room to bridge (fewer obstacles over the run, a smaller bend radius), or turn a header so the rows are parallel".into(),
                ),
                None => (
                    format!(
                        "no clear cable route found with these leads and bend radius{}",
                        near.map_or(String::new(), |p| format!(": the straight run meets material near ({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]))
                    ),
                    "check port clearance (omit the mating housings), or try another routing direction".into(),
                ),
            },
        };
        self.err_hint(e, msg, Some(hint))
    }

    pub(crate) fn route_pieces(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let (args, bought) = match args {
            [rest @ .., length] if rest.len() == 9 => (rest, Some(length)),
            _ => (args, None),
        };
        let [from, to, obstacles, radius, gap, bend, count, pitch, bias] = args else {
            return Err(self.err(e, "usage: (route-pieces from to obstacles radius gap bend count pitch bias [length])"));
        };
        let (a, a_live) = self.route_port(from, env)?;
        let (b, b_live) = self.route_port(to, env)?;
        let obstacles_at = self.field(obstacles, env)?;
        let (nodes, ctx) = self.by_cable(|me| me.route_obstacles(obstacles, obstacles_at, Some(16)))?;
        let mut number = |s: &Sexp| {
            let v = self.eval(s, env)?;
            self.route_number(s, &v)
        };
        let (radius, gap, bend, count, pitch) = (number(radius)?, number(gap)?, number(bend)?, number(count)?, number(pitch)?);
        let v = self.eval(bias, env)?;
        let bias = unit(self.route_vector(bias, &v)?);
        if radius <= 0.0 || gap < 0.0 || bend <= radius || bias == [0.0; 3] {
            return Err(self.err(e, "routing needs a positive radius, nonnegative gap, bend radius greater than section reach and a nonzero bias"));
        }
        if !(1.0..=256.0).contains(&count) || count.fract() != 0.0 || (count > 1.0 && pitch <= 2.0 * radius + gap) {
            return Err(self.err(e, "expected 1 to 256 pins with pitch greater than wire diameter plus clearance"));
        }
        let length = self.route_length(bought, env)?;
        let cable = Cable { radius, gap, bend, count: count as usize, pitch, bias, length };
        if let Some((drive, still, around)) = self.route_drive(e, &[a_live, b_live], &nodes, &ctx)? {
            let (from, to) = (self.route_end(a_live, a.lead, &drive, &still), self.route_end(b_live, b.lead, &drive, &still));
            if !moving::holds(&drive, [&from, &to], &still) || drive.var != Var::T {
                return self.route_followed(e, drive, around, [from, to], &nodes, cable);
            }
        }
        let key = self.route_key("a cable", &(cable, [a, b]), &nodes, &ctx);
        let paths = kept_route(ink_route::code(), key, || cable.route([a, b], self.route_fields(&nodes), &ctx)).map_err(|no| self.route_refusal(e, no, length, bend))?;
        self.route_held([a, b], [a_live, b_live]);
        let [near, far] = self.route_rows([a, b], [a_live, b_live]);
        Ok(Value::list(paths.iter().map(|p| Value::list(vec![near.clone(), far.clone(), self.route_path(p)])).collect()))
    }

    /// Wires let go and settled together (`loose`), parted where a hold clamps them (`holds`): each one's rows,
    /// pieces, radius, colour, name and stock, then each tie's middle, way and radius, then each hold's frame, its
    /// wires' places and its name, then each wire as it is drawn. Wires and options may lie in lists within the lists, so that a model can work them out.
    pub(crate) fn route_loose(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let [wires, obstacles, options] = args else { return Err(self.err(e, "usage: (route-loose wires obstacles options)")) };
        let f = self.field(obstacles, env)?;
        let (mut nodes, ctx) = self.route_obstacles(obstacles, f, None)?;
        // Known by what they are: a part that two files each import, each its own copy, is there once.
        let still = ctx.t_span.is_none() && ctx.p_spans.is_empty();
        if still {
            self.route_known(&nodes, &ctx);
            let mut seen = HashSet::new();
            nodes.retain(|n| seen.insert(self.route_fps.1[n]));
            // In an order of their own: the union's is by when each was made, which an edit to any part moves.
            nodes.sort_by_key(|n| self.route_fps.1[n]);
        }
        let given = Value::Vec(self.list(wires, env)?);
        let (mut given_wires, mut holds): (Vec<holds::Given>, Vec<holds::Hold>) = (Vec::new(), Vec::new());
        for (tag, parts) in self.route_tagged(e, &given)? {
            let ("loose-wire", [a, b, make, options]) = (tag.as_str(), parts.as_slice()) else {
                return Err(self.err(wires, "settle-wires takes wires: (loose-wire a b make option ...), or lists of them"));
            };
            let wire = self.route_loose_wire(e, [a, b, make, options], given_wires.len(), (&nodes, &ctx), &mut holds)?;
            given_wires.push(wire);
        }
        let given = self.eval(options, env)?;
        let (mut down, mut gap, mut ties) = (None, None, Vec::new());
        for (tag, parts) in self.route_tagged(e, &given)? {
            let twice = match (tag.as_str(), parts.as_slice()) {
                ("hangs", [d]) => down.replace(unit(self.route_vector(e, d)?)).is_some(),
                ("clearance", [mm]) => gap.replace(self.route_number(e, mm)?).is_some(),
                ("tied", [Value::Vec(which), at]) => {
                    let mut on = Vec::new();
                    for w in which.iter() {
                        let name = if let Value::Str(n) = w { format!("'{n}'") } else { format!("{}", self.route_number(e, w)?) };
                        let Some(i) = given_wires.iter().position(|w| w.name == name) else { return Err(self.err(e, format!("a tie names wire {name}, which is none of these"))) };
                        on.push(i);
                    }
                    let at = if let Value::Vec(_) = at { Ok(self.route_vector(e, at)?) } else { Err(self.route_number(e, at)?) };
                    let long = |i: usize| given_wires[i].legs.iter().find_map(|l| if let Some(loose::Cut::To(l)) = l.cut { Some(l) } else { None }).unwrap_or(f64::INFINITY);
                    if on.is_empty() || at.is_err_and(|mm| !(0.0..=long(on[0])).contains(&mm)) {
                        return Err(self.err(e, "a tie is (tied WIRES MM), MM along the first of its wires and no farther than its end, or (tied-at WIRES FRAME)"));
                    }
                    let wide = self.std_field("tie-wide", Vec::new(), e)?;
                    ties.push(loose::Tie { wires: on, at, wide: self.const_of(e, wide)? });
                    false
                }
                _ => {
                    return Err(self.err_hint(
                        e,
                        format!("settle-wires: '{tag}' is no option of it, or takes something else"),
                        Some("(tied WIRES MM), (tied-at WIRES FRAME), (hangs X Y Z), (clearance MM)".into()),
                    ));
                }
            };
            if twice {
                return Err(self.err(e, format!("settle-wires: {tag} is given twice")));
            }
        }
        let (down, gap) = (down.unwrap_or([0.0, 0.0, -1.0]), gap.unwrap_or(0.0));
        if down == [0.0; 3] || gap < 0.0 {
            return Err(self.err(e, "loose wires need a direction their weight pulls and a clearance of 0 or more"));
        }
        // They are settled once, for the params they load with.
        let ports: Vec<NodeId> = given_wires.iter().flat_map(|w| &w.ends).flat_map(|(_, n)| n.concat()).collect();
        self.pin(&self.params_read(&ports));
        let (places, rooms) = self.route_places(e, &given_wires, &holds, gap)?;
        let mut number = |x: f64| Value::Field(self.g.constant(x), None);
        let held = holds.iter().enumerate().map(|(h, hold)| {
            let frame = Value::list([hold.at, hold.axes[0], hold.axes[1], hold.axes[2]].map(|v| Value::list(v.map(&mut number).to_vec())).to_vec());
            let through = places.iter().filter(|((k, _), _)| *k == h).map(|(&(_, w), (p, _))| {
                let radius = given_wires[w].kind.radius;
                Value::list(vec![number(p.at[0]), number(p.at[1]), number(radius), Value::Str(given_wires[w].called.clone())])
            });
            let mut through: Vec<Value> = through.collect();
            through.extend(rooms[h].iter().map(|(p, r)| Value::list(vec![number(p.at[0]), number(p.at[1]), number(*r), Value::Str(String::new())])));
            Value::list(vec![frame, Value::list(through), Value::Str(hold.name.clone()), Value::Str(hold.drawn.clone())])
        });
        let held: Vec<Value> = held.collect();
        // What each is made of, before any wire that is to go round it; and each has room there.
        let mut solids = Vec::new();
        for (h, (hold, value)) in holds.iter().zip(&held).enumerate() {
            if !hold.drawn.is_empty() {
                solids.extend(self.route_solids(e, "hold-solids", value.clone(), &hold.name, Some(h), &ctx)?);
            }
        }
        let all = holds::Loom { wires: given_wires, holds, solids, places, nodes, ctx, down, gap };
        // (That a hold has room is a claim on the model: a guess is a picture until it is asked.)
        if !self.may_guess() {
            self.route_stands(e, &all)?;
        }
        let (paths, ties) = self.route_settled(e, &all, &ties)?;
        let given_wires = all.wires;

        let (mut out, mut drawn) = (Vec::new(), Vec::new());
        for ((path, node), wire) in paths.into_iter().zip(&given_wires) {
            drawn.push(Value::Field(node, None));
            let [near, far] = self.route_rows([wire.ends[0].0, wire.ends[1].0], [wire.ends[0].1, wire.ends[1].1]);
            let pieces = self.route_path(&path);
            let radius = Value::Field(self.g.constant(wire.kind.radius), None);
            let dark = Value::list([0.03, 0.03, 0.035].map(|c| Value::Field(self.g.constant(c), None)).to_vec());
            let look = wire.look.clone().unwrap_or(dark);
            let [from, to] = &wire.on;
            let why = wire.also.iter().map(|(more, why)| format!("{} {why}", mm(*more))).collect::<Vec<_>>().join(", ");
            let more = Value::Field(self.g.constant(wire.also.iter().map(|a| a.0).sum()), None);
            let mut facts = vec![Value::list(vec![near, far, pieces]), radius, look];
            facts.extend([&wire.called, &wire.stock, from, to].map(|s| Value::Str(s.clone())));
            let (whole, [k, n]) = &wire.whole;
            let [k, n] = [k, n].map(|x| Value::Field(self.g.constant(*x), None));
            facts.extend([more, Value::Str(why), Value::Str(whole.clone()), k, n]);
            out.push(Value::list(facts));
        }
        let ties = ties.iter().map(|t| self.route_tie(t)).collect();
        Ok(Value::list(vec![Value::list(out), Value::list(ties), Value::list(held), Value::list(drawn)]))
    }

    /// One wire as it is given: its ends, make and options, in stretches from hold to hold.
    fn route_loose_wire(&mut self, e: &Sexp, [a, b, make, options]: [&Value; 4], count: usize, (nodes, ctx): (&[NodeId], &Ctx), holds: &mut Vec<holds::Hold>) -> R<holds::Given> {
        let options = self.route_tagged(e, options).map_err(|mut no| {
            // By its name, where that much can be read.
            let named = |v: &Value| matches!(v, Value::Vec(v) if matches!(v.first(), Some(Value::Str(t)) if t == "called"));
            let name = if let Value::Vec(v) = options { v.iter().find(|v| named(v)) } else { None };
            let name = if let Some(Value::Vec(v)) = name
                && let Some(Value::Str(n)) = v.get(1)
            {
                format!("'{n}'")
            } else {
                format!("{count}")
            };
            no.message = format!("loose wire {name}: {}", no.message);
            no
        })?;
        let (mut options, mut name, mut called) = (options, format!("{count}"), String::new());
        if let Some(i) = options.iter().position(|o| o.0 == "called") {
            let given = options.remove(i).1;
            let [Value::Str(n)] = given.as_slice() else { return Err(self.err(e, "(called NAME) takes a text")) };
            (name, called) = (format!("'{n}'"), n.clone());
        }
        let ends = [self.route_port_value(e, a)?, self.route_port_value(e, b)?];
        if ends.iter().any(|(_, live)| self.ports_read_t(live)) {
            return Err(self.err_hint(
                e,
                format!("loose wire {name} has an end that moves with t: loose wires are settled once, where the model loads"),
                Some("hold both ends still, or give a cable that follows its ports: wire-bundle".into()),
            ));
        }
        let (make, stock) = match make {
            Value::Vec(v) if let [numbers @ .., Value::Str(stock)] = v.as_slice() => (Value::list(numbers.to_vec()), stock.clone()),
            _ => (make.clone(), String::new()),
        };
        let mut make = self.route_numbers(e, &make)?;
        let stock = match make.pop() {
            Some(awg) if make.len() == 5 && !stock.is_empty() => format!("{awg} AWG {stock}"),
            last => {
                make.extend(last);
                stock
            }
        };
        let &[radius, bend, weight, least, most] = make.as_slice() else {
            return Err(self.err(e, format!("loose wire {name}: a make is (wire-make RADIUS BEND GRAMS-PER-METRE EI-LEAST EI-MOST [STOCK])")));
        };
        let (mut stiff, mut look, mut also, mut whole) = (None, None, Vec::new(), (String::new(), [0.0; 2]));
        let (mut legs, mut through, mut enters) = (vec![holds::Leg::default()], Vec::new(), Vec::new());
        for (tag, parts) in options {
            let leg = legs.last_mut().expect("a wire has a stretch");
            let twice = match (tag.as_str(), parts.as_slice()) {
                ("length", [mm]) => leg.cut.replace(loose::Cut::To(self.route_number(e, mm)?)).is_some(),
                ("spare", [mm]) => leg.cut.replace(loose::Cut::Spare(self.route_number(e, mm)?)).is_some(),
                ("stiffness", [u]) => stiff.replace(self.route_number(e, u)?).is_some(),
                ("coloured", [c]) => look.replace(c.clone()).is_some(),
                ("also", [mm, Value::Str(why)]) => {
                    let mm = self.route_number(e, mm)?;
                    if !(mm > 0.0) {
                        return Err(self.err(e, format!("loose wire {name}: (also MM WHERE) takes the length of it that lies elsewhere, over 0")));
                    }
                    also.push((mm, why.clone()));
                    false
                }
                ("stretch-of", [Value::Str(of), k, n]) => {
                    let which = [self.route_number(e, k)?, self.route_number(e, n)?];
                    if of.trim().is_empty() || which.iter().any(|x| x.fract() != 0.0) || !(1.0..=which[1]).contains(&which[0]) || which[1] < 2.0 {
                        return Err(self.err(e, format!("loose wire {name}: (stretch-of NAME K N) says it is the K-th of the N stretches of wire NAME: 1 to N, of 2 or more")));
                    }
                    !std::mem::replace(&mut whole, (of.clone(), which)).0.is_empty()
                }
                ("via", [p]) => {
                    leg.stops.push(loose::Stop::Via(self.route_vector(e, p)?));
                    false
                }
                ("clipped", [p, d]) => {
                    leg.stops.push(loose::Stop::Clip(self.route_vector(e, p)?, unit(self.route_vector(e, d)?)));
                    false
                }
                ("hold", parts) => {
                    let h = self.route_hold(e, parts, holds)?;
                    if through.contains(&h) {
                        return Err(self.err(e, format!("loose wire {name} goes through {} twice: one hold has one place for it", holds[h].name)));
                    }
                    through.push(h);
                    legs.push(holds::Leg::default());
                    false
                }
                ("out-of" | "into", [shape, mm]) => {
                    let (mm, f) = (self.route_number(e, mm)?, self.as_field(shape.clone(), e)?);
                    if !(mm > 0.0) {
                        return Err(self.err(e, format!("loose wire {name}: ({tag} SHAPE MM) takes how far from its end it may be in there, over 0")));
                    }
                    // Of the obstacles or refused, so what they were asked need not be asked of it again.
                    let parts = self.route_parts(f, None);
                    let of: Vec<usize> = if ctx.t_span.is_none() && ctx.p_spans.is_empty() {
                        self.route_known(&parts, ctx);
                        let known: HashSet<u128> = parts.iter().map(|n| self.route_fps.1[n]).collect();
                        (0..nodes.len()).filter(|&k| known.contains(&self.route_fps.1[&nodes[k]])).collect()
                    } else {
                        (0..nodes.len()).filter(|&k| parts.contains(&nodes[k])).collect()
                    };
                    if of.is_empty() {
                        return Err(self.err_hint(
                            e,
                            format!("loose wire {name} goes {tag} a shape that is none of the obstacles"),
                            Some("give a part, or parts, of the obstacles' union".into()),
                        ));
                    }
                    enters.extend(of.into_iter().map(|k| (k, if tag == "into" { -mm } else { mm })));
                    false
                }
                _ => {
                    return Err(self.err_hint(
                        e,
                        format!("loose wire {name}: '{tag}' is no option of a wire, or takes something else"),
                        Some(
                            "(length MM) or (spare MM), (via X Y Z), a hold, (clipped FRAME), (out-of SHAPE MM), (into SHAPE MM), (called NAME), (coloured COLOR), (stiffness SHARE), (also MM WHERE), (stretch-of NAME K N)"
                                .into(),
                        ),
                    ));
                }
            };
            if twice {
                let within = if legs.len() > 1 && tag == "spare" { ", in one stretch" } else { "" };
                return Err(self.err(e, format!("loose wire {name}: its {} is given twice{within}", if tag == "spare" { "length" } else { &tag })));
            }
        }
        let last = legs.len() - 1;
        if last == 0 && legs[0].cut.is_none() {
            return Err(self.err(e, format!("loose wire {name} needs a (length MM), or (spare MM) over the way it is laid")));
        }
        if legs.iter().filter(|l| matches!(l.cut, Some(loose::Cut::To(_)))).count() > 1 {
            return Err(self.err(e, format!("loose wire {name}: its length is given twice. It is the whole wire's, and the stretch it stands in takes what the others leave")));
        }
        if let Some(k) = [0, last].into_iter().find(|&k| legs[k].cut.is_none()) {
            let (from, to) = if k == 0 { ("its start".to_string(), holds[through[0]].name.clone()) } else { (holds[through[last - 1]].name.clone(), "its end".to_string()) };
            return Err(self.err_hint(
                e,
                format!("loose wire {name} needs a (spare MM) from {from} to {to}: pulled tight there, it would pull on what it is fixed to"),
                Some("write it among the wire's options on that side of the hold".into()),
            ));
        }
        let stiff = stiff.unwrap_or(0.5);
        let sizes = legs.iter().filter_map(|l| l.cut).all(|(loose::Cut::To(x) | loose::Cut::Spare(x) | loose::Cut::Drawn(x))| x > 0.0);
        if !(radius > 0.0 && bend > radius && weight >= 0.0 && least > 0.0 && most >= least && sizes && (0.0..=1.0).contains(&stiff)) {
            return Err(self.err(
                e,
                format!("loose wire {name} needs a positive radius, length and stiffness, a bend radius over its own, and a stiffness share from 0, its least, to 1, its most"),
            ));
        }
        let ei = least * (most / least).powf(stiff);
        let on = [a, b].map(|port| match port {
            Value::Vec(v) if let [_, _, _, _, Value::Str(name)] = v.as_slice() => name.clone(),
            _ => String::new(),
        });
        Ok(holds::Given { name, called, stock, on, also, whole, look, ends, kind: loose::Kind { radius, bend, ei, weight }, legs, through, enters })
    }

    /// Every (tag value ...) in a list, or in lists within it; a list of one number is std's (length MM).
    fn route_tagged(&mut self, e: &Sexp, v: &Value) -> R<Vec<(String, Vec<Value>)>> {
        let v = match v {
            Value::Vec(v) => v,
            other => {
                let what = if let Value::Str(s) = other { format!("the text \"{s}\"") } else { format!("a {}", other.kind()) };
                return Err(self.err_hint(
                    e,
                    format!("{what} stands where an option of a wire, a wire or a list of them does"),
                    Some("a text or number by itself says nothing: (coloured COLOR), (called NAME), (spare MM), (length MM)".into()),
                ));
            }
        };
        match v.as_slice() {
            [Value::Str(tag), rest @ ..] => Ok(vec![(tag.clone(), rest.to_vec())]),
            [mm @ Value::Field(..)] => Ok(vec![("length".into(), vec![mm.clone()])]),
            all => {
                let mut out = Vec::new();
                for v in all {
                    out.extend(self.route_tagged(e, v)?);
                }
                Ok(out)
            }
        }
    }

    fn route_numbers(&mut self, e: &Sexp, v: &Value) -> R<Vec<f64>> {
        let Value::Vec(v) = v else { return Err(self.err(e, "expected a list of numbers")) };
        v.iter().map(|x| self.route_number(e, x)).collect()
    }

    /// Trouble in words: `names` the wires', and `laid` what each obstacle is that is no part.
    fn route_tangled(
        &self,
        e: &Sexp,
        t: loose::Trouble,
        names: &[String],
        gap: f64,
        nodes: &[NodeId],
        laid: &dyn Fn(usize) -> Option<String>,
        wires: &[loose::Loose],
        ties: &[loose::Tie],
    ) -> InkError {
        use loose::Trouble;
        let at = |p: V3| format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]);
        let n = |i: usize| &names[i];
        let obstacle = |k: usize| laid(k).unwrap_or_else(|| self.route_named(nodes[k]).map_or("a part".to_string(), |n| format!("the part '{n}'")));
        let tie = |t: usize| {
            format!("the tie round {}", ties[t].wires.iter().map(|&w| format!("wire {}", n(w).split(", from ").next().unwrap_or_default())).collect::<Vec<_>>().join(" and "))
        };
        let (msg, hint) = match t {
            Trouble::Long(i) => {
                (format!("loose wire {} is longer than is settled at its bend radius", n(i)), "check the length's units, or give it as shorter wires joined at a connector")
            }
            Trouble::Short(i, need, has) => (
                format!("loose wire {} is too short: it is pulled straight and needs about {}, {} more than it has", n(i), mm(need), mm(need - has)),
                "give it a longer (length MM), or that much more (spare MM)",
            ),
            Trouble::Bend(i, p, r) => (
                format!("loose wire {} would bend to {r:.2} mm at {}, under its {:.2} mm", n(i), at(p), wires[i].kind.bend),
                "give it more length or room there, or turn its ends to face where it goes",
            ),
            Trouble::Part(i, p, k, solid) => {
                let part = obstacle(k);
                if solid {
                    (
                        format!("loose wire {} finds no rest {gap} mm clear of {part}, which is at {}", n(i), at(p)),
                        "lay it another way with (via X Y Z), give it more or less length, or, where that part is what it comes out of, say (out-of SHAPE MM) or (into SHAPE MM)",
                    )
                } else {
                    (
                        format!("loose wire {} is not shown to be {gap} mm clear of {part} at {}: its field reads 0 there, though it is under 0 nowhere by it", n(i), at(p)),
                        "a cut that ends flush with a face, or two that only meet, leave such a film: run each cut a little past",
                    )
                }
            }
            Trouble::Stopped => unreachable!("it is no fault of the wires"),
            Trouble::Many => (
                "there are more loose wires here than are settled at once: some 200 m of AWG 24 in all, and not all in one place".into(),
                "settle them in several goes, each with the wires before it among its obstacles: (min PARTS (cable-shape RUN))",
            ),
            Trouble::Stub(i, free) => (
                format!("loose wire {}'s leads leave it {} between them, too little to bend in", n(i), mm(free)),
                "give it shorter leads or more length, or, if it is straight, exactly its ends' distance",
            ),
            Trouble::Buried(i, k) => (
                format!("loose wire {} would be in {} all its way", n(i), self.route_named(nodes[k]).map_or("what it comes out of".to_string(), |n| format!("the part '{n}'"))),
                "say how far from its end it is in there: (out-of SHAPE MM), (into SHAPE MM)",
            ),
            Trouble::Tie(t, p, by) => {
                let by = match by {
                    Ok(k) => obstacle(k),
                    Err(loose::Beside::Wire(w)) => format!("wire {}", n(w)),
                    Err(loose::Beside::Tie(s)) => tie(s),
                };
                (
                    format!("{} has no room at {}: whichever way its lock is turned, it would be in {by}", tie(t), at(p)),
                    "move it along the wires, (tied WIRES MM) or (tied-at WIRES FRAME), or tie what is in its way in with them",
                )
            }
            Trouble::Beyond(t, l) => (
                format!("loose wire {} is {} long, and a tie is to hold it farther along than that", n(ties[t].wires[0]), mm(l)),
                "say how far along the first of its wires a tie is: (tied WIRES MM)",
            ),
            Trouble::Free(i, p) => (
                format!("loose wire {} does not pass through the clip or tie at {}, or not in the order they are given", n(i), at(p)),
                "give it more length, or move what holds it to where it runs: its clips in order from its first end, each facing the way it goes",
            ),
            Trouble::Restless(i) => (
                format!("the loose wires are not at rest after all the steps they have, wire {} least", n(i)),
                "it may be pressed into a place too narrow for it: lay it another way with (via X Y Z), or give it less length",
            ),
            Trouble::Wires(i, j, p) if i == j => (format!("loose wire {} crosses itself at {}", n(i), at(p)), "say where its spare length lies with (via X Y Z), or give it less"),
            Trouble::Wires(i, j, p) => (
                format!("loose wires {} and {} find no rest {gap} mm clear of each other at {}", n(i), n(j), at(p)),
                "lay one of them another way with (via X Y Z), or give their ends more room",
            ),
            Trouble::Shape(i, p) => (
                format!("loose wire {} finds no rest within its {:.2} mm bend: it is bent too far at {}", n(i), wires[i].kind.bend, at(p)),
                "give it more length or room, or lay it a simpler way with (via X Y Z)",
            ),
        };
        // Where its ends leave it no way to go, that is what is wrong.
        let bent = match t {
            Trouble::Short(i, ..) | Trouble::Bend(i, ..) | Trouble::Shape(i, _) => cramped(&wires[i]),
            _ => None,
        };
        match bent {
            Some((why, hint)) => self.err_hint(e, format!("{msg}. {why}"), Some(hint)),
            None => self.err_hint(e, msg, Some(hint.into())),
        }
    }

    /// The part an obstacle belongs to, by its path in its assembly.
    fn route_named(&self, n: NodeId) -> Option<String> {
        let holds = |mut open: Vec<NodeId>| {
            while let Some(f) = open.pop() {
                if f == n {
                    return true;
                }
                match self.g.nodes[f as usize] {
                    graph::Node::Tag(_, a) => open.push(a),
                    graph::Node::Bin(BinOp::Min, a, b) => open.extend([a, b]),
                    _ => {}
                }
            }
            false
        };
        self.placed_labels.iter().filter(|(f, _)| holds(vec![**f])).map(|(_, l)| l.clone()).min()
    }

    /// The radius of the one pair among a ribbon's options, which has to be std's (folded RADIUS).
    pub(crate) fn fold_radius(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let [option] = args else { return Err(self.err(e, "usage: (fold-radius option)")) };
        match self.list(option, env)?.as_slice() {
            [Value::Str(tag), radius] if tag == "folded" => Ok(radius.clone()),
            _ => Err(self.err(e, "a ribbon's options are a routing direction (vec x y z), (length MM) and (folded RADIUS)")),
        }
    }

    /// A flat ribbon that bends about its width and folds, never twisting: its rows and its path's pieces.
    pub(crate) fn route_folds(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let (args, bought) = match args {
            [rest @ .., length] if rest.len() == 9 => (rest, Some(length)),
            _ => (args, None),
        };
        let [from, to, obstacles, width, thickness, gap, bend, crease, bias] = args else {
            return Err(self.err(e, "usage: (route-folds from to obstacles width thickness gap bend crease bias [length])"));
        };
        let (a, a_live) = self.route_port(from, env)?;
        let (b, b_live) = self.route_port(to, env)?;
        let f = self.field(obstacles, env)?;
        let (nodes, ctx) = self.route_obstacles(obstacles, f, Some(16))?;
        // It is folded once, for the params it loads with.
        let ports: Vec<NodeId> = [a_live, b_live].iter().flatten().flatten().copied().collect();
        self.pin(&self.params_read(&ports));
        let mut number = |s: &Sexp| {
            let v = self.eval(s, env)?;
            self.route_number(s, &v)
        };
        let (width, thickness, gap, bend, crease) = (number(width)?, number(thickness)?, number(gap)?, number(bend)?, number(crease)?);
        let v = self.eval(bias, env)?;
        let bias = unit(self.route_vector(bias, &v)?);
        if width <= 0.0 || thickness <= 0.0 || gap < 0.0 || bias == [0.0; 3] {
            return Err(self.err(e, "a folded ribbon needs a positive width and thickness, a nonnegative gap and a nonzero bias"));
        }
        for (what, r) in [("bend", bend), ("fold", crease)] {
            if !(r > 0.5 * thickness) {
                return Err(self.err_hint(
                    e,
                    format!("a {what} of {r} mm radius would press a ribbon {thickness} mm thick through itself: its radius must be more than half the thickness"),
                    Some("give the radius of the ribbon's middle, as its maker rates it: often 3 to 10 times the thickness for a crease made once".into()),
                ));
            }
        }
        let length = self.route_length(bought, env)?;
        let ribbon = folds::Ribbon { ends: [a, b], width, thickness, gap, bend, crease, bias, length };
        let key = self.route_key("a ribbon", &ribbon, &nodes, &ctx);
        let parts = kept_route(ink_route::code(), key, || ribbon.route(self.route_fields(&nodes), &ctx)).map_err(|no| self.route_unfolded(e, &ribbon, no))?;
        self.route_held([a, b], [a_live, b_live]);
        let [near, far] = self.route_rows([a, b], [a_live, b_live]);
        Ok(Value::list(vec![near, far, self.route_ribbon(&parts)]))
    }

    /// The obstacles as fields of their own, and where they are read. Check simple obstacles first: a tight
    /// interval near one heat sink must not re-evaluate every wire at every subdivision.
    fn route_obstacles(&mut self, e: &Sexp, f: NodeId, depth: Option<usize>) -> R<(Vec<NodeId>, Ctx)> {
        self.exact_at_load(e, f)?;
        let ctx = self.load_scope(e, f, "routing around moving obstacles")?;
        Ok((self.route_parts(f, depth), ctx))
    }

    /// The parts of a union, taken apart DEPTH deep, or all the way.
    fn route_parts(&self, f: NodeId, depth: Option<usize>) -> Vec<NodeId> {
        let (mut nodes, mut seen, mut walked) = (Vec::new(), HashSet::new(), HashSet::new());
        let mut left = vec![(f, depth)];
        while let Some((f, depth)) = left.pop() {
            // Unions share parts: each is taken apart once, not once for every way to it.
            if !walked.insert((f, depth)) {
                continue;
            }
            let under = depth.map(|d| d.saturating_sub(1));
            match self.g.nodes[f as usize] {
                // A named assembly can hide hundreds of independent parts.
                graph::Node::Tag(_, child) if depth != Some(0) => left.push((child, under)),
                graph::Node::Bin(BinOp::Min, a, b) if depth != Some(0) => left.extend([(b, under), (a, under)]),
                _ if seen.insert(f) => nodes.push(f),
                _ => {}
            }
        }
        nodes
    }

    fn route_length(&mut self, bought: Option<&Sexp>, env: &mut Env) -> R<Option<f64>> {
        let Some(s) = bought else { return Ok(None) };
        let v = self.eval(s, env)?;
        let l = self.route_number(s, &v)?;
        if !(l > 0.0) {
            return Err(self.err(s, "a cable's length must be positive"));
        }
        Ok(Some(l))
    }

    /// What a route depends on, as a key to keep it by: all that is asked, as the solver is given it, and what is in
    /// its way. None where the obstacles are read over a span.
    fn route_key(&mut self, kind: &str, asked: &dyn std::fmt::Debug, nodes: &[NodeId], ctx: &Ctx) -> Option<u128> {
        if ctx.t_span.is_some() || !ctx.p_spans.is_empty() {
            return None;
        }
        self.route_known(nodes, ctx);
        let mut fp = graph::Fingerprint::default();
        fp.str(kind).str(&format!("{asked:?}")).f64(ctx.t);
        for n in nodes {
            fp.key(self.route_fps.1[n]);
        }
        Some(fp.value())
    }

    /// What each obstacle is where it is read, by its formula and the values of what it reads (`route_fps`).
    fn route_known(&mut self, nodes: &[NodeId], ctx: &Ctx) {
        let mut pfp = graph::Fingerprint::default();
        pfp.word(ctx.params.len() as u64);
        for &p in &ctx.params {
            pfp.f64(p);
        }
        let params_key = pfp.value();
        if self.route_fps.0 != params_key {
            self.route_fps = (params_key, FxMap::default());
        }
        let missing: Vec<NodeId> = nodes.iter().copied().filter(|n| !self.route_fps.1.contains_key(n)).collect();
        if !missing.is_empty() {
            let computed = self.g.fingerprint_roots(&missing, &ctx.params, false);
            for (&n, fp_val) in missing.iter().zip(computed) {
                self.route_fps.1.insert(n, fp_val);
            }
        }
    }

    /// The obstacles' tapes.
    fn route_fields(&mut self, nodes: &[NodeId]) -> Vec<Arc<Tape>> {
        use rayon::prelude::*;
        let missing: Vec<NodeId> = nodes.iter().copied().filter(|n| !self.route_tapes.contains_key(n)).collect();
        if !missing.is_empty() {
            let g = &self.g;
            let compiled: Vec<(NodeId, Arc<Tape>)> = missing.into_par_iter().map(|n| (n, Arc::new(Tape::new(g, n)))).collect();
            self.route_tapes.extend(compiled);
        }
        nodes.iter().map(|n| self.route_tapes[n].clone()).collect()
    }

    /// Which of the obstacles may have something in one of these boxes: the rest are shown to have nothing there.
    fn route_near(&mut self, nodes: &[NodeId], boxes: &[[I; 3]], ctx: &Ctx) -> Vec<bool> {
        use rayon::prelude::*;
        let others: Vec<NodeId> = nodes.iter().copied().filter(|n| !self.route_wires.contains_key(n)).collect();
        self.route_fields(&others);
        let near = |n: &NodeId| match self.route_wires.get(n) {
            Some((path, radius)) => path.iter().any(|p| boxes.iter().any(|b| meet(&p.bounds(*radius), b))),
            None => boxes.iter().any(|b| !(ink_core::eval::eval_interval(&self.route_tapes[n], ctx, *b, None).lo > 0.0)),
        };
        nodes.par_iter().map(near).collect()
    }
}
