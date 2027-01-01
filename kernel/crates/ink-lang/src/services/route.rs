//! Cables, ribbons and loose wires as a model asks for them: what it says of each is read here, and laid by `ink_route`.
pub(crate) mod ahead;
mod holds;
mod mend;
pub(crate) use mend::worth;
mod pieces;
mod said;
pub(crate) mod solids;
pub(crate) mod wired;
use super::*;
use crate::wiring::{Fixed, Unlaid};
pub(crate) use holds::unlaid;
use ink_core::v3::{add, cross, direction, dot, mid, norm, scale, sub, unit};
use ink_route::{Cable, Piece, Port, folds, loose, moving};
pub(crate) use said::exact;
use said::{given, mm};

type Kept = std::sync::Mutex<Vec<(u128, Arc<dyn std::any::Any + Send + Sync>)>>;

#[cfg(test)]
thread_local! {
    /// How many times this thread found what was not kept.
    pub(crate) static FOUND: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What was laid for this key by this code, in memory or on disk, or is now and kept.
pub(crate) fn kept_route<T: Clone + Send + Sync + serde::Serialize + serde::de::DeserializeOwned + 'static, E>(
    code: u128,
    key: Option<u128>,
    find: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    // The coordinate load asks again in much the same order. A queue shorter
    // than one pass can miss every time (463 ordinary answers on the desktop CNC).
    static PIECES: Kept = Kept::new(Vec::new());
    kept_while(&PIECES, 512, code, key, |_| find())
}

/// A history of a moving wire or cable can take tens of megabytes. Keep the
/// smaller limit for these, and let no number of holds or ties displace them.
pub(crate) fn kept_walk<T: Clone + Send + Sync + serde::Serialize + serde::de::DeserializeOwned + 'static, E>(
    key: Option<u128>,
    find: impl FnOnce(&(dyn Fn() -> bool + Sync)) -> Result<T, E>,
) -> Result<T, E> {
    static WALKS: Kept = Kept::new(Vec::new());
    kept_while(&WALKS, 64, ink_route::code(), key, find)
}

/// Parts, mass and checks can all start the same long walk on a cold open. Keep working,
/// but let the solver stop early if another process has since published a complete answer.
/// No process waits for one that might be slower or cancelled.
fn kept_while<T: Clone + Send + Sync + serde::Serialize + serde::de::DeserializeOwned + 'static, E>(
    answers: &Kept,
    limit: usize,
    code: u128,
    key: Option<u128>,
    find: impl FnOnce(&(dyn Fn() -> bool + Sync)) -> Result<T, E>,
) -> Result<T, E> {
    let find = |ready: &(dyn Fn() -> bool + Sync)| {
        #[cfg(test)]
        FOUND.with(|n| n.set(n.get() + 1));
        find(ready)
    };
    let Some(key) = key.map(|k| ink_kernel::cache::key(code, k)) else { return find(&|| false) };
    let kept = || answers.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = kept().iter().find(|k| k.0 == key).and_then(|k| k.1.downcast_ref::<T>()) {
        return Ok(hit.clone());
    }
    let load = || ink_kernel::cache::load("route-pieces", key);
    let laid = if let Some(laid) = load() {
        laid
    } else {
        let start = std::time::Instant::now();
        until_ready(|| start.elapsed().as_secs(), load, find, |laid| ink_kernel::cache::store("route-pieces", key, laid))?
    };
    let mut kept = kept();
    if !kept.iter().any(|k| k.0 == key) {
        if kept.len() >= limit {
            kept.remove(0);
        }
        kept.push((key, Arc::new(laid.clone())));
    }
    Ok(laid)
}

/// At most one worker looks on disk in a given second. Once one finds the answer,
/// all workers may stop. The interrupted local result must never go into the cache.
fn until_ready<T: Send + Sync, E>(
    seconds: impl Fn() -> u64 + Sync,
    load: impl Fn() -> Option<T> + Sync,
    find: impl FnOnce(&(dyn Fn() -> bool + Sync)) -> Result<T, E>,
    store: impl FnOnce(&T),
) -> Result<T, E> {
    use std::sync::atomic::{AtomicU64, Ordering};
    let peer = std::sync::OnceLock::new();
    let next = AtomicU64::new(1);
    let local = find(&|| {
        if peer.get().is_some() {
            return true;
        }
        let now = seconds();
        if now >= next.load(Ordering::Relaxed)
            && next.fetch_max(now + 1, Ordering::Relaxed) <= now
            && let Some(laid) = load()
        {
            let _ = peer.set(laid);
            return true;
        }
        false
    });
    if let Some(laid) = peer.into_inner() {
        return Ok(laid);
    }
    let laid = local?;
    store(&laid);
    Ok(laid)
}

#[test]
fn a_parallel_walk_can_stop_only_after_a_complete_answer_arrives() {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    let (time, reads) = (AtomicU64::new(0), AtomicU64::new(0));
    let load = || (reads.fetch_add(1, Relaxed) == 1).then_some(42);
    let find = |ready: &(dyn Fn() -> bool + Sync)| {
        assert!(!ready());
        time.store(1, Relaxed);
        assert!(!ready());
        assert!(!ready());
        time.store(2, Relaxed);
        assert!(ready());
        assert!(ready());
        Err("stopped")
    };
    let no_write = |_: &i32| panic!("must not publish an interrupted walk");
    assert_eq!(until_ready(|| time.load(Relaxed), load, find, no_write), Ok(42));
    assert_eq!(reads.load(Relaxed), 2);
    assert_eq!(until_ready(|| 1, || None, |_| Err("cancelled"), no_write), Err("cancelled"));
}

/// Whether two boxes have a place in common.
fn meet(a: &[I; 3], b: &[I; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.lo <= b.hi && b.lo <= a.hi)
}

/// What of a loose wire's two ends gives it no room to bend between them, and what would. `held`: which of them are in a hold.
fn cramped(wire: &loose::Loose, held: [bool; 2], its_end: &dyn Fn(usize) -> String, mend: &mend::Mend) -> Option<(String, String)> {
    if !wire.stops.is_empty() {
        return None;
    }
    let (way, along, aside) = mend::run(wire);
    let more = mend.longer().map(|more| format!("give it {} more length", mm(more)));
    if let Some(least) = mend::faces(wire).filter(|least| along < 1.5 * least.max(wire.kind.bend) && along > -wire.kind.bend) {
        let needs = if along < least { format!(", and a wire that bends to {:.1} mm needs {} at the least for that", wire.kind.bend, mm(least)) } else { String::new() };
        let between = if held == [true; 2] { "the two holds" } else { "its leads" };
        let why = format!("Between {between} its two ends are {} apart and {} aside of each other{needs}", mm(along.max(0.0)), mm(aside));
        let mut ways: Vec<String> = mend.apart.map(|by| format!("move them {} farther apart", mm(by))).into_iter().collect();
        ways.extend(mend.in_line.then(|| "bring them into line".to_string()));
        ways.extend(mend.taut.map(|l| format!("make it {l} mm long, straight from end to end: any slack is too much there")));
        ways.extend(more);
        return Some((
            why,
            if ways.is_empty() {
                "move them farther apart, or turn them".into()
            } else {
                let moved = if mend.apart.is_some() || mend.in_line { ", the ends moved with nothing in the way" } else { "" };
                format!("{}. {}{moved}", ways.join(", or "), if ways.len() > 1 { "Each was tried by itself" } else { "That was tried" })
            },
        ));
    }
    let away = [(0, wire.a, way), (1, wire.b, scale(way, -1.0))].into_iter().find(|(_, p, to)| dot(p.exit, *to) < -0.3 * norm(way));
    away.map(|(end, p, _)| {
        let faces = p.exit.map(|x| if x.abs() < 5e-3 { 0.0 } else { x });
        let turned = if held[end] { "hold" } else { "end" };
        (
            format!("There {} faces ({:.2}, {:.2}, {:.2}), away from its other end", its_end(end), faces[0], faces[1], faces[2]),
            format!(
                "turn that {turned} to where the wire goes{}",
                more.map_or(", or give it more room to come round in".to_string(), |m| format!(", or {m}: it comes round in that"))
            ),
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
            let Some((a, b)) = self.span_here().filter(|_| reads_t) else { return Ok(None) };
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
    fn route_followed(&mut self, e: &Sexp, drive: moving::Drive, around: Ctx, ends: [moving::End; 2], nodes: &[NodeId], cable: Cable) -> R<Option<Value>> {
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
        let quick = self.quick();
        let found = kept_walk(Some(key), |_| if quick { Err(None) } else { cable.follow(&drive, ends, self.route_fields(nodes), &around).map_err(Some) });
        if let Err(None) = found {
            return Ok(None);
        }
        let followed = found.map_err(|no| no.expect("it was tried")).map_err(|(lost, need)| self.route_lost(e, &drive, lost, need, cable.length, cable.bend))?;
        if drive.var == Var::T {
            self.load_t.push(((drive.lo, drive.hi), self.form_at.clone()));
        }
        self.route_kept_length(&followed, &drive);
        let drawn = followed.drawn(&mut self.g, &drive, ends, cable);
        Ok(Some(Value::list(drawn.iter().map(|c| self.route_moved(followed.fit(), c)).collect())))
    }

    /// A cable nobody has laid yet, for a picture that leaves it out: from end to end.
    fn cable_unlaid(&mut self, cable: &Cable, [a, b]: [Port; 2]) -> Vec<Vec<Piece>> {
        self.guessed_wires(1);
        vec![vec![Piece { a: a.point.map(holds::marked), b: b.point.map(holds::marked), arc: None }]; cable.count]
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
        let (nodes, ctx) = if self.unwired() {
            (Vec::new(), self.load_ctx())
        } else {
            let obstacles_at = self.field(obstacles, env)?;
            self.by_cable(|me| me.route_obstacles(obstacles, obstacles_at, Some(16)))?
        };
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
        let mut follows = false;
        if !self.unwired()
            && let Some((drive, still, around)) = self.route_drive(e, &[a_live, b_live], &nodes, &ctx)?
        {
            let (from, to) = (self.route_end(a_live, a.lead, &drive, &still), self.route_end(b_live, b.lead, &drive, &still));
            if !moving::holds(&drive, [&from, &to], &still) || drive.var != Var::T {
                if let Some(followed) = self.route_followed(e, drive, around, [from, to], &nodes, cable)? {
                    return Ok(followed);
                }
                follows = true;
            }
        }
        // (One to be followed is not laid by where it is as the model loads.)
        let key = if follows || self.unwired() { None } else { self.route_key("a cable", &(cable, [a, b]), &nodes, &ctx) };
        let quick = self.quick();
        let paths = kept_route(ink_route::code(), key, || if quick { Err(None) } else { cable.route([a, b], self.route_fields(&nodes), &ctx).map_err(Some) });
        let paths = match paths {
            Err(None) => self.cable_unlaid(&cable, [a, b]),
            other => other.map_err(|no| self.route_refusal(e, no.expect("it was tried"), length, bend))?,
        };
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
        given_wires.iter_mut().for_each(|w| w.gap = gap);
        let (paths, ties, given_wires, held) = self.route_let_go(e, given_wires, holds, Vec::new(), &ties, nodes, HashMap::new(), ctx, down, None)?;

        let (mut out, mut drawn) = (Vec::new(), Vec::new());
        for (holds::Lay { path, node, .. }, wire) in paths.into_iter().zip(&given_wires) {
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
        let ties = ties.iter().flatten().map(|t| self.route_tie(t)).collect();
        Ok(Value::list(vec![Value::list(out), Value::list(ties), Value::list(held), Value::list(drawn)]))
    }

    /// Each hold as std's `hold-solids` reads it: its frame, what lies in it and where, its name and what is drawn of it.
    fn holds_valued(&mut self, wires: &[holds::Given], holds: &[holds::Hold], places: &holds::Places, rooms: &[Vec<(holds::Place, f64)>]) -> Vec<Value> {
        let mut number = |x: f64| Value::Field(self.g.constant(x), None);
        let held = holds.iter().enumerate().map(|(h, hold)| {
            let frame = Value::list([hold.at, hold.axes[0], hold.axes[1], hold.axes[2]].map(|v| Value::list(v.map(&mut number).to_vec())).to_vec());
            let through = places.iter().filter(|((k, _), _)| *k == h).map(|(&(_, w), (p, _))| {
                let radius = wires[w].kind.radius;
                Value::list(vec![number(p.at[0]), number(p.at[1]), number(radius), Value::Str(wires[w].called.clone())])
            });
            let mut through: Vec<Value> = through.collect();
            let none = through.is_empty();
            through.extend(rooms[h].iter().map(|(p, r)| Value::list(vec![number(p.at[0]), number(p.at[1]), number(*r), Value::Str(String::new())])));
            through.extend(hold.deck.iter().map(|p| Value::list(vec![number(p[0]), number(p[1]), number(0.), Value::Str(String::new())])));
            // (A tie round no wire is not there.)
            let drawn = if hold.drawn == "tie" && none { String::new() } else { hold.drawn.clone() };
            Value::list(vec![frame, Value::list(through), Value::Str(hold.name.clone()), Value::Str(drawn)])
        });
        held.collect()
    }

    /// Wires let go together: each one's path and the solid it is drawn as, the ties, the wires, and each hold as std's
    /// `hold-solids` reads it. `solids`: those of the holds that are parts already. `each`: a wire that is refused is one of
    /// what is given back, and the rest are laid; else it is an error.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn route_let_go(
        &mut self,
        e: &Sexp,
        given_wires: Vec<holds::Given>,
        holds: Vec<holds::Hold>,
        mut solids: Vec<solids::Solid>,
        ties: &[loose::Tie],
        nodes: Vec<NodeId>,
        asked: HashMap<NodeId, f64>,
        ctx: Ctx,
        down: V3,
        barred: Option<Vec<(usize, InkError)>>,
    ) -> R<(Vec<holds::Lay>, Vec<Option<loose::Tied>>, Vec<holds::Given>, Vec<Value>)> {
        // They are settled once, for the params they load with.
        let ports: Vec<NodeId> = given_wires.iter().flat_map(|w| &w.ends).flat_map(|(_, n)| n.concat()).collect();
        self.pin(&self.params_read(&ports));
        let (each, mut refused) = (barred.is_some(), barred.unwrap_or_default());
        let mut out = vec![false; given_wires.len()];
        refused.iter().for_each(|(w, _)| out[*w] = true);
        let (places, rooms) = loop {
            match self.route_places(e, &given_wires, &holds, &out) {
                Ok(placed) => break placed,
                Err((w, no)) if each && !out[w] => {
                    out[w] = true;
                    refused.push((w, no));
                }
                Err((_, no)) => return Err(no),
            }
        };
        let held = self.holds_valued(&given_wires, &holds, &places, &rooms);
        // What each is made of, before any wire that is to go round it; and each has room there.
        for (h, (hold, value)) in holds.iter().zip(&held).enumerate() {
            if !hold.drawn.is_empty() {
                solids.extend(self.route_solids(e, "hold-solids", value.clone(), &hold.name, Some(h), &ctx)?);
            }
        }
        let all = Arc::new(holds::Loom { wires: given_wires, holds, solids, places, nodes, asked, ctx, down, each, out });
        // (That a hold has room is a claim on the model: a guess is a picture until it is asked. One that finds every wire
        // settled guesses nothing, and is taken for the model.)
        let guessed = self.guessed();
        let stand = |me: &mut Self, refused: &mut Vec<(usize, InkError)>| {
            for (of, no) in me.route_stands(e, &all, 0..all.holds.len())? {
                if !each {
                    return Err(no);
                }
                refused.extend(of.into_iter().map(|w| (w, no.clone())));
            }
            Ok(())
        };
        if !self.may_guess() {
            stand(self, &mut refused)?;
        }
        let (mut lies, ties) = self.route_settled(e, &all, ties)?;
        if self.drawing.is_some() && self.may_guess() && self.guessed() == guessed {
            stand(self, &mut refused)?;
        }
        for (w, no) in refused.into_iter().rev() {
            lies[w].refused.insert(0, Unlaid::NotFound(no));
        }
        Ok((lies, ties, Arc::unwrap_or_clone(all).wires, held))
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
        // What else a make says of its wire, its volts and its colour, is `(wiring ...)`'s to read.
        let make = &match make {
            Value::Vec(v) => Value::list(v.iter().filter(|x| !matches!(x, Value::Vec(_))).cloned().collect()),
            other => other.clone(),
        };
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
        // The part its own end is on is its terminal: it may touch that, for as long as it is held straight.
        let about: Vec<[I; 3]> = ends.iter().map(|(port, _)| port.point.map(|v| I::new(v - ink_route::ON, v + ink_route::ON))).collect();
        let (fields, near) = (self.route_fields(nodes), self.route_near(nodes, &about, ctx));
        for ((port, _), sign) in ends.iter().zip([1.0, -1.0]) {
            for (k, part) in fields.iter().enumerate().filter(|f| near[f.0]) {
                if !enters.iter().any(|&(n, mm)| n == k && mm * sign > 0.0) && ink_route::is_on(part, ctx, port.point) {
                    enters.push((k, sign * (port.lead + ink_route::rim(radius))));
                }
            }
        }
        let on = [a, b].map(|port| match port {
            Value::Vec(v) if let [_, _, _, _, Value::Str(name)] = v.as_slice() => name.clone(),
            _ => String::new(),
        });
        Ok(holds::Given {
            name,
            called,
            fixed: Fixed::default(),
            stock,
            on,
            also,
            whole,
            look,
            ends,
            kind: loose::Kind { radius, bend, ei, weight },
            gap: 0.,
            between: Default::default(),
            legs,
            through,
            enters,
            part: Default::default(),
        })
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

    /// Trouble in words: `names` the wires', `its_end` what an end of one is, `own` whether an obstacle is of the part that end is on, and `laid` what each obstacle is that is no part.
    #[allow(clippy::too_many_arguments)]
    fn route_tangled(
        &self,
        e: &Sexp,
        (t, against, mend): (loose::Trouble, Option<(Result<usize, usize>, V3)>, &mend::Mend),
        (names, its_end, own): (&[String], &dyn Fn(usize, usize) -> String, &dyn Fn(usize, usize, usize) -> bool),
        gap: f64,
        nodes: &[NodeId],
        laid: &dyn Fn(usize) -> Option<String>,
        bunch: &ink_route::Bunch,
        ties: &[loose::Tie],
    ) -> InkError {
        use loose::Trouble;
        let wires = &bunch.wires;
        let at = |p: V3| format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]);
        let n = |i: usize| &names[i];
        let obstacle = |k: usize| laid(k).unwrap_or_else(|| self.route_named(nodes[k]).map_or("a part".to_string(), |n| format!("the part '{n}'")));
        let (msg, hint) = match t {
            Trouble::Short(i, _, has) => {
                let what = format!("loose wire {} is too short: it has {} and is pulled straight", n(i), exact(has));
                match mend.longer() {
                    Some(more) => (
                        format!("{what}. One length found to fit, by estimate, is {}, {} more than it has", exact(has + more), exact(more)),
                        "give it a longer (length MM), or that much more (spare MM)",
                    ),
                    None if !mend.failed.is_empty() => {
                        let mut tried: Vec<_> = mend.failed.iter().map(|l| exact(*l)).collect();
                        tried.dedup();
                        let tried = tried.join(", ");
                        (format!("{what}. Tried at {tried}, it does not lie either"), "give it more yet, by (length MM) or (spare MM), or less to go round")
                    }
                    None => (what, "give it a longer (length MM) or more (spare MM), or less to go round"),
                }
            }
            Trouble::Faced { wire: i, end, at: p, part, lead } => {
                let held = !bunch.ends[i][end];
                let port = if end == 0 { wires[i].a } else { wires[i].b };
                let what = format!("loose wire {} has no way out at {}: {}", n(i), its_end(i, end), obstacle(part));
                let what = if mend.off.is_some() || dot(sub(p, port.point), port.exit) <= 0.0 {
                    format!("{what} is right behind it at {}, too near for it to start clear of", at(p))
                } else {
                    format!("{what} is in front of it at {}, too near to bend clear of within {:.2} mm", at(p), wires[i].kind.bend)
                };
                let hint = match (mend.lead, mend.lift) {
                    _ if mend.off.is_some() => {
                        format!("move that end {} mm farther off that part, the way the wire leaves it: it lies so", (mend.off.unwrap() * 10.0).round() / 10.0)
                    }
                    (Some(mm), _) if !held => format!("it ends on that part and runs along it: say how far it goes straight before it is clear, (lead {mm}mm) on that port"),
                    _ if own(i, end, part) => {
                        let (why, change) = crate::wiring::END_IN_ITS_WAY;
                        return self.err_hint(e, format!("{what}. {why}"), Some(change.into()));
                    }
                    (_, Some(mm)) => format!("raise both holds {mm} mm off their face, by their (face MM): it lies there. Or move that part out of its line"),
                    _ if held => "move or turn the hold, or move that part out of its line".into(),
                    _ if lead.is_some() => "it ends on that part and runs along it: give that port a (lead MM), as far as it goes straight there, or turn it".into(),
                    _ => "move that part, or turn the end: a wire leaves along its port's z".into(),
                };
                return self.err_hint(e, what, Some(hint));
            }
            _ => Self::tangled(t, names, Some(gap), &|i| Some(wires[i].kind.bend), &obstacle, ties),
        };
        // Where its ends leave it no way to go, that is what is wrong.
        let bent = match t {
            Trouble::Short(i, ..) | Trouble::Bend(i, ..) | Trouble::Shape(i, _) | Trouble::Turn(i, _) => {
                cramped(&wires[i], bunch.ends[i].map(|own| !own), &|end| its_end(i, end), mend)
            }
            _ => None,
        };
        // And what it lies on there, which it may be led clear of.
        let on = against.map(|(by, p)| (by.map_or_else(|w| format!("wire {}", n(w)), obstacle), p));
        let msg = match (&on, t) {
            (Some((part, p)), _) => format!("{msg}. It lies on {part} there, at {}", at(*p)),
            // (Or on nothing: it is as tight all along, and the straight way is the least it takes.)
            (None, Trouble::Short(i, ..)) => {
                let (a, b) = (wires[i].a, wires[i].b);
                let takes = exact(((a.lead + norm(mend::run(&wires[i]).0) + b.lead) * 1e3).round() / 1e3);
                let leads = if a.lead + b.lead > 0. { format!(" with its straight leads, {} and {}", exact(a.lead), exact(b.lead)) } else { String::new() };
                format!("{msg}. It goes from {} to {}, which takes {takes} at the least{leads}", at(a.point), at(b.point))
            }
            (None, _) => msg,
        };
        match (bent, on) {
            (None, _) if let Some(l) = mend.taut => self.err_hint(e, msg, Some(format!("make it {l} mm long, straight from end to end: it lies so"))),
            (Some((why, hint)), _) => self.err_hint(e, format!("{msg}. {why}"), Some(hint)),
            (None, Some((part, _))) => {
                let raise =
                    mend.lift.map_or("or move the holds either side".to_string(), |mm| format!("or raise both holds {mm} mm off their face, by their (face MM): it lies there"));
                let longer = mend.longer().map_or(String::new(), |more| format!("give it {} more length: it lies so. Or ", mm(more)));
                self.err_hint(e, msg, Some(format!("{longer}lead it clear of {part}: move that, lay the wire round it with (via X Y Z), {raise}")))
            }
            (None, None) => match (t, mend.longer()) {
                (Trouble::Bend(..) | Trouble::Shape(..) | Trouble::Turn(..), Some(more)) => self.err_hint(e, msg, Some(format!("give it {} more length: it lies so", mm(more)))),
                _ => self.err_hint(e, msg, Some(hint.into())),
            },
        }
    }

    /// Which wire a refusal is of, by its place among them: of two in each other's way the later, which has the other to go
    /// round. None where it is of a tie, or of them all.
    pub(crate) fn wire_at_fault(t: &loose::Trouble) -> Option<usize> {
        use loose::Trouble as T;
        match *t {
            T::Long { wire: i, .. }
            | T::Far { wire: i, .. }
            | T::Stub(i, _)
            | T::Buried(i, _)
            | T::Short(i, ..)
            | T::Wedged(i, _)
            | T::Bend(i, ..)
            | T::Part(i, ..)
            | T::Free(i, _)
            | T::Restless(i)
            | T::Shape(i, _)
            | T::Turn(i, _)
            | T::Faced { wire: i, .. } => Some(i),
            T::Wires(i, j, _) => Some(i.max(j)),
            T::Tie(..) | T::Beyond(..) | T::Many | T::Missing(_) | T::Stopped => None,
        }
    }

    pub(crate) fn tangled(
        t: loose::Trouble,
        names: &[String],
        gap: Option<f64>,
        bend: &dyn Fn(usize) -> Option<f64>,
        obstacle: &dyn Fn(usize) -> String,
        ties: &[loose::Tie],
    ) -> (String, &'static str) {
        use loose::Trouble;
        let at = |p: V3| format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]);
        let n = |i: usize| names.get(i).map_or("between the plugs", String::as_str);
        let gap = gap.filter(|mm| *mm > 0.0).map_or(String::new(), |mm| format!(" {mm} mm"));
        let limit = |i| bend(i).map_or("its bend limit".into(), |r| format!("its {r:.2} mm bend limit"));
        let tie = |t: usize| {
            format!("the tie round {}", ties[t].wires.iter().map(|&w| format!("wire {}", n(w).split(", from ").next().unwrap_or_default())).collect::<Vec<_>>().join(" and "))
        };
        match t {
            Trouble::Long { wire: i, length, apart, most, meant } => {
                let meant = meant.map_or("it".to_string(), |l| format!("did you mean {}? It", mm(l)));
                (
                    format!(
                        "loose wire {} is not worked out: {meant} is {} long, with its ends {} apart, and the most worked out at its bend radius is {}",
                        n(i),
                        mm(length),
                        mm(apart),
                        mm(most)
                    ),
                    "check the length's units, or give it as shorter wires joined at a connector",
                )
            }
            Trouble::Far { wire: i, way, most } => (
                format!("loose wire {} is not worked out: the way it is to go is {} long, and the most worked out at its bend radius is {}", n(i), mm(way), mm(most)),
                "check the units of what it goes through, or give it as shorter wires joined at a connector",
            ),
            // (What it needs is said to a tenth, and what it lacks is of that.)
            Trouble::Short(i, need, has) => (
                format!(
                    "loose wire {} is too short: it has {} and is pulled straight. By estimate it needs {}, {} more than it has",
                    n(i),
                    exact(has),
                    mm(need),
                    exact((need * 10. - 1e-9).ceil() / 10. - has)
                ),
                "give it a longer (length MM), or that much more (spare MM)",
            ),
            Trouble::Wedged(i, more) => (
                format!("loose wire {} is wedged: it is {} longer than the straight way between its ends, and no way to bow by that was found in the room it has", n(i), mm(more)),
                "make it as long as that way, or give it more room to bow in",
            ),
            Trouble::Bend(i, p, r) => (
                format!("loose wire {} would bend to {r:.2} mm at {}, under {}", n(i), at(p), limit(i)),
                "give it more length or room there, or turn its ends to face where it goes",
            ),
            Trouble::Part(i, p, k, solid) => {
                let part = obstacle(k);
                if solid {
                    (
                        format!("loose wire {} finds no rest{gap} clear of {part}, which is at {}", n(i), at(p)),
                        "lay it another way with (via X Y Z), give it more or less length, or, where that part is what it comes out of, say (out-of SHAPE MM) or (into SHAPE MM)",
                    )
                } else {
                    (
                        format!("loose wire {} is not shown to be{gap} clear of {part} at {}: its field reads 0 there, though it is under 0 nowhere by it", n(i), at(p)),
                        "a cut that ends flush with a face, or two that only meet, leave such a film: run each cut a little past",
                    )
                }
            }
            Trouble::Turn(i, long) => (
                format!("loose wire {} cannot be {} long there: no such length goes from the way its one end faces to the way its other does within {}", n(i), mm(long), limit(i)),
                "turn its ends, or move them farther apart",
            ),
            Trouble::Faced { wire: i, at: p, part, .. } => (
                format!("loose wire {} has no way out: {} is in front of it at {}", n(i), obstacle(part), at(p)),
                "move that part, or turn the end: a wire leaves along its port's z",
            ),
            Trouble::Missing(k) => (format!("the wire drawing needs slider {k}, missing from this pose"), "rebuild the drawing for the current model"),
            Trouble::Stopped => ("the solve was stopped".into(), "try the pose again"),
            Trouble::Many => (
                "there are more loose wires here than are settled at once: some 200 m of AWG 24 in all, and not all in one place".into(),
                "settle them in several goes, each with the wires before it among its obstacles: (min PARTS (cable-shape RUN))",
            ),
            Trouble::Stub(i, free) => (
                format!("loose wire {}'s leads leave it {} between them, too little to bend in", n(i), mm(free)),
                "give it shorter leads or more length, or, if it is straight, exactly its ends' distance",
            ),
            Trouble::Buried(i, k) => {
                (format!("loose wire {} would be in {} all its way", n(i), obstacle(k)), "say how far from its end it is in there: (out-of SHAPE MM), (into SHAPE MM)")
            }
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
                format!("loose wires {} and {} find no rest{gap} clear of each other at {}", n(i), n(j), at(p)),
                "lay one of them another way with (via X Y Z), or give their ends more room",
            ),
            Trouble::Shape(i, p) => (
                format!("loose wire {} finds no rest within {}: it is bent too far at {}", n(i), limit(i), at(p)),
                "give it more length or room, or lay it a simpler way with (via X Y Z)",
            ),
        }
    }

    /// The part an obstacle belongs to, by its path in its assembly.
    pub(super) fn route_named(&self, n: NodeId) -> Option<String> {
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
        let (nodes, ctx) = if self.unwired() {
            (Vec::new(), self.load_ctx())
        } else {
            let f = self.field(obstacles, env)?;
            self.route_obstacles(obstacles, f, Some(16))?
        };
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
        let key = if self.unwired() { None } else { self.route_key("a ribbon", &ribbon, &nodes, &ctx) };
        // That there is no way is kept too: it takes the longest to find.
        let quick = self.quick();
        let parts = kept_route(ink_route::code(), key, || if quick { Err(()) } else { Ok(ribbon.route(self.route_fields(&nodes), &ctx)) });
        let parts = parts.unwrap_or_else(|()| {
            self.guessed_wires(1);
            let mut part = folds::Part::straight(a.point.map(holds::marked), b.point, a.row);
            part.length = holds::marked(part.length);
            Ok(vec![part])
        });
        let parts = parts.map_err(|no| {
            let near = if let folds::No::Blocked(Some(p)) = no { self.route_nearest(&nodes, &ctx, p) } else { None };
            self.route_unfolded(e, &ribbon, no, near)
        })?;
        self.route_held([a, b], [a_live, b_live]);
        let [near, far] = self.route_rows([a, b], [a_live, b_live]);
        Ok(Value::list(vec![near, far, self.route_ribbon(&parts)]))
    }

    /// The obstacles as fields of their own, and where they are read. Check simple obstacles first: a tight
    /// interval near one heat sink must not re-evaluate every wire at every subdivision.
    fn route_obstacles(&mut self, e: &Sexp, f: NodeId, depth: Option<usize>) -> R<(Vec<NodeId>, Ctx)> {
        // An estimate has a shape to go round all the same. How near the wire comes to it is asked of the wire, and is one too.
        if self.inexact_inputs(&[f], &[]).inexact_geometry() {
            self.exact_at_load(e, f)?;
        }
        let ctx = self.load_scope(e, f, "routing around moving obstacles")?;
        Ok((self.route_parts(f, depth), ctx))
    }

    /// What these obstacles' nearest to a point is called.
    fn route_nearest(&mut self, nodes: &[NodeId], ctx: &Ctx, p: V3) -> Option<String> {
        let off: Vec<f64> = self.route_fields(nodes).iter().map(|t| ink_core::eval::eval_point(t, ctx, p)).collect();
        nodes.iter().zip(off).min_by(|a, b| a.1.total_cmp(&b.1)).and_then(|(&n, _)| self.route_named(n))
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

    /// A drawing already holds sliders at load. A coordinate load adds offsets
    /// to the same drives. Put fixed inputs in the same form for the solver and
    /// its key, after recording what the originals read for guards and ranges.
    /// Leave time, solved values and the state of a moving joint alone.
    pub(crate) fn hold_route<'a>(&mut self, ctx: &Ctx, nodes: impl Iterator<Item = &'a mut NodeId>) {
        if !ctx.p_spans.is_empty() {
            return;
        }
        let mut fixed: Vec<_> = (0..ctx.params.len()).filter(|&k| self.is_slider(k)).collect();
        for q in &self.coords {
            if q.jet.is_none() && !self.solved_params.contains(&q.param) && !self.is_slider(q.param) {
                fixed.push(q.param);
            }
        }
        if fixed.is_empty() {
            return;
        }
        let at: Vec<_> = fixed.into_iter().map(|k| (Var::Param(k as u32), self.g.constant(ctx.params[k]))).collect();
        for n in nodes {
            *n = self.g.subst(*n, &at);
        }
    }

    /// What a route depends on, as a key to keep it by: all that is asked, as the solver is given it, and what is in
    /// its way, over as much of the motion as it is read. None where a param of them is read over its band.
    pub(crate) fn route_key(&mut self, kind: &str, asked: &dyn std::fmt::Debug, nodes: &[NodeId], ctx: &Ctx) -> Option<u128> {
        if !ctx.p_spans.is_empty() {
            return None;
        }
        self.route_known(nodes, ctx);
        let mut fp = graph::Fingerprint::default();
        fp.str(kind).str(&format!("{asked:?}")).f64(ctx.t);
        if let Some((a, b)) = ctx.t_span {
            fp.str("over").f64(a).f64(b);
        }
        for n in nodes {
            fp.key(self.route_fps.1[n]);
        }
        Some(fp.value())
    }

    /// Where these are read: only what moves is read over a stretch of the motion.
    fn route_scope(&self, nodes: &[NodeId], ctx: &Ctx) -> Ctx {
        Ctx { t_span: ctx.t_span.filter(|_| nodes.iter().any(|&n| self.g.depends_on_t(n))), ..ctx.clone() }
    }

    /// What is known of the obstacles is so at these values: at others it is worked out anew.
    fn route_values(&mut self, ctx: &Ctx) {
        let mut fp = graph::Fingerprint::default();
        fp.word(ctx.params.len() as u64).f64(ctx.t);
        for &p in &ctx.params {
            fp.f64(p);
        }
        if self.route_fps.0 != fp.value() {
            self.route_fps = (fp.value(), FxMap::default());
            self.route_cells.clear();
        }
    }

    /// What each obstacle is where it is read, by its formula and the values of what it reads (`route_fps`).
    fn route_known(&mut self, nodes: &[NodeId], ctx: &Ctx) {
        self.route_values(ctx);
        let missing: Vec<NodeId> = nodes.iter().copied().filter(|n| !self.route_fps.1.contains_key(n)).collect();
        if !missing.is_empty() {
            let computed = self.g.fingerprint_roots(&missing, &ctx.params, false);
            for (&n, fp_val) in missing.iter().zip(computed) {
                self.route_fps.1.insert(n, fp_val);
            }
        }
    }

    /// Contact order can affect the rest of a loop. Order the solver's obstacles by
    /// their fields, using names only to break ties in which blocker to report.
    pub(crate) fn moving_order(&mut self, fields: &[NodeId], labels: &[String], ctx: &Ctx) -> Vec<usize> {
        self.route_known(fields, ctx);
        let mut order: Vec<_> = (0..fields.len()).collect();
        order.sort_by_key(|&i| (self.route_fps.1[&fields[i]], &labels[i]));
        order
    }

    /// The obstacles' tapes.
    pub(crate) fn route_fields(&mut self, nodes: &[NodeId]) -> Vec<Arc<Tape>> {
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
    pub(crate) fn route_near(&mut self, nodes: &[NodeId], boxes: &[[I; 3]], ctx: &Ctx) -> Vec<bool> {
        use rayon::prelude::*;
        let room = self.route_rooms.as_ref().and_then(|r| {
            // These are borrows of the very same immutable loom, held for all the passes.
            // A registered wire uses its path instead of its field. Check again on every pass.
            (std::ptr::eq(nodes, r.loom.nodes.as_slice()) && std::ptr::eq(ctx, &r.loom.ctx) && !nodes.iter().any(|n| self.route_wires.contains_key(n)))
                .then(|| boxes.iter().map(|b| b.map(|i| [i.lo.to_bits(), i.hi.to_bits()])).collect::<Vec<_>>())
        });
        if let (Some(rooms), Some(key)) = (&self.route_rooms, &room)
            && let Some(near) = rooms.answers.get(key)
        {
            return near.clone();
        }
        let others: Vec<NodeId> = nodes.iter().copied().filter(|n| !self.route_wires.contains_key(n)).collect();
        self.route_fields(&others);
        // Most of a machine is nowhere near one wire, and wires lie side by side: what is shown for one is kept for the next.
        self.route_values(ctx);
        let (wide, rest) = wide_cells(boxes);
        let still = |n: NodeId| ctx.p_spans.is_empty() && (ctx.t_span.is_none() || !self.g.depends_on_t(n));
        let known: Vec<_> = nodes.iter().map(|&n| still(n).then(|| self.route_cells.remove(&n).unwrap_or_default())).collect();
        let near = |(n, mut cells): (&NodeId, Option<FxMap<Cell, bool>>)| {
            let near = match self.route_wires.get(n) {
                Some((path, radius)) => path.iter().any(|p| boxes.iter().any(|b| meet(&p.bounds(*radius), b))),
                None => {
                    let empty = |b: &[I; 3]| ink_core::eval::eval_interval(&self.route_tapes[n], ctx, *b, None).lo > 0.0;
                    match &mut cells {
                        Some(cells) => wide.iter().any(|(cell, boxes)| !empty_at(*cell, boxes, cells, &empty)) || rest.iter().any(|b| !empty(b)),
                        None => boxes.iter().any(|b| !empty(b)),
                    }
                }
            };
            (near, cells)
        };
        let (near, known): (Vec<bool>, Vec<_>) = nodes.par_iter().zip(known).map(near).unzip();
        self.route_cells.extend(nodes.iter().copied().zip(known).filter_map(|(n, k)| Some((n, k.filter(|k| !k.is_empty())?))));
        if let (Some(rooms), Some(key)) = (&mut self.route_rooms, room) {
            let bytes = size_of_val(key.as_slice()) + near.len();
            if rooms.bytes + bytes <= 1 << 20 {
                rooms.answers.insert(key, near.clone());
                rooms.bytes += bytes;
            }
        }
        near
    }
}

/// Each new pass asks again about the rooms of all the jobs before the one that changed.
/// Keep up to 1 MiB of boxes and answers, just while this copy works ahead on this loom.
pub(crate) struct Rooms {
    loom: Arc<holds::Loom>,
    answers: FxMap<Vec<[[u64; 2]; 3]>, Vec<bool>>,
    bytes: usize,
}

/// A cube of space, 2^LEVEL mm wide, and which it is along each axis.
pub(crate) type Cell = (i32, [i32; 3]);

/// The widest cells: a machine is in a few of them. A box more than `ACROSS` of them long is in wider ones, or one about a wire
/// of 500 m is in a thousand million.
const WIDEST: i32 = 9;
const ACROSS: f64 = 8.;

/// The widest cells these boxes lie in, each with those that meet it, and the boxes too far out for any.
pub(crate) fn wide_cells(boxes: &[[I; 3]]) -> (Vec<(Cell, Vec<&[I; 3]>)>, Vec<&[I; 3]>) {
    let (within, rest): (Vec<&[I; 3]>, Vec<_>) = boxes.iter().partition(|b| b.iter().all(|i| i.lo.abs().max(i.hi.abs()) < 1e6));
    let mut cells: std::collections::BTreeMap<Cell, Vec<&[I; 3]>> = Default::default();
    for b in within {
        let long = b.iter().map(|i| i.hi - i.lo).fold(0., f64::max);
        let level = WIDEST.max((long / ACROSS).log2().ceil() as i32);
        let [x, y, z] = b.map(|i| [i.lo, i.hi].map(|end| (end / f64::from(level).exp2()).floor() as i32)).map(|[lo, hi]| lo..=hi);
        for at in x.flat_map(|x| y.clone().map(move |y| (x, y))).flat_map(|(x, y)| z.clone().map(move |z| [x, y, z])) {
            cells.entry((level, at)).or_default().push(b);
        }
    }
    (cells.into_iter().collect(), rest)
}

/// Whether these boxes, as far as they lie in a cell, are shown to be empty: by the widest cell that is, or by what is left
/// of the box in one no wider than it. `known` has the cells asked for before.
fn empty_at((level, at): Cell, boxes: &[&[I; 3]], known: &mut FxMap<Cell, bool>, empty: &impl Fn(&[I; 3]) -> bool) -> bool {
    let wide = f64::from(level).exp2();
    let room = at.map(|k| I::new(f64::from(k) * wide, f64::from(k + 1) * wide));
    let boxes: Vec<_> = boxes.iter().copied().filter(|b| meet(&room, b)).collect();
    if boxes.is_empty() || *known.entry((level, at)).or_insert_with(|| empty(&room)) {
        return true;
    }
    let size = |b: &[I; 3]| b.iter().map(|i| i.hi - i.lo).fold(0.0, f64::max);
    let (large, small): (Vec<&[I; 3]>, Vec<_>) = boxes.into_iter().partition(|b| level == 0 || size(b) >= wide);
    large.iter().all(|b| empty(&std::array::from_fn(|i| I::new(b[i].lo.max(room[i].lo), b[i].hi.min(room[i].hi)))))
        && (small.is_empty() || (0..8).all(|half| empty_at((level - 1, std::array::from_fn(|i| 2 * at[i] + (half >> i & 1))), &small, known, empty)))
}
