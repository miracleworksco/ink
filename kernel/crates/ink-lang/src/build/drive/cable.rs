//! `(drive NAME (cable DIAMETER ROPE) STATION ... OPTION ...)`: a cable, wire rope or tendon from wheel to wheel
//! in space (std.ink, a cable from wheel to wheel in space).
//!
//! Each wheel turns about its own frame's z, in its own plane; the cable runs straight between them, tangent to
//! each where it leaves and meets it, and ends on anchors or closes on itself. From the stations' frames come its
//! body (a round section swept along the path, and the same carried), a coupling a run, each free wheel's turn
//! and its claims: that it keeps its length over the motion, that no wheel bends it tighter than its rope allows,
//! that it meets each wheel within the fleet angle, and that a capstan the design holds does not slip.
use super::*;
use ink_core::v3;

const USAGE_CABLE: &str = "usage: (drive NAME (cable DIAMETER ROPE) STATION ... OPTION ...), (tendon DIAMETER ROPE) the same: ROPE a rope's record \
                     (wire-rope-7x19, wire-rope-7x7, wire-rope-7x49, braided-rope, the design's own); STATION (anchor PATH POINT), an end fixed on PATH; \
                     (sheave PATH RADIUS), a wheel free on its mount; (capstan PATH RADIUS), a wheel that grips the cable; (fairlead PATH POINT RADIUS), a \
                     fixed guide it turns round (an eyelet), instances placed above, in the order the cable meets them. A wheel turns about its frame's z, \
                     RADIUS to its groove's tread: above 0 the cable wraps it counter-clockwise about z, below 0 clockwise; (sheave PATH RADIUS FRAME) is \
                     a groove at that frame of its part. OPTION (length MM), (fit MM), \
                     (fleet DEG), (tension T0 MORE ...), (advance MM) for a loop, (attr KEY VALUE). `ink spec --section Drives`";
/// The most turns of taking each end's tangent from the other that a run between two wheels is given.
const MOST_TURNS: usize = 48;
/// The deflection past which a rope turning on a fixed surface needs its record's min-surface-ratio, degrees
/// (Samson's rope manual: "deflected more than 10 degrees").
const DEFLECTED: f64 = 10.0;

#[derive(Clone, Copy, PartialEq)]
enum Node {
    Anchor,
    Sheave,
    Capstan,
    Fairlead,
}

struct Stop {
    kind: Node,
    path: String,
    at: Sexp,
    xf: Xf,
    /// A wheel's centre, an anchor's or a fairlead's point, in the assembly's coordinates.
    o: [NodeId; 3],
    /// A wheel's axis: its frame's z.
    u: [NodeId; 3],
    /// A wheel's tread radius, a fairlead's.
    radius: f64,
    /// 1 wrapped counter-clockwise about its z, -1 clockwise.
    dir: f64,
    /// The frame of its part a wheel's groove is at, where it names one: a drum with a groove a tendon.
    groove: Option<String>,
}

impl Stop {
    fn wheel(&self) -> bool {
        matches!(self.kind, Node::Sheave | Node::Capstan)
    }
}

/// Where a cable is tangent to a wheel (centre c, unit axis u, radius r, wrapped dir) on its way to x (side 1) or
/// from it (side -1): std's cable-tangent-point, in numbers. None where x is not outside the wheel's circle.
fn tangent(c: [f64; 3], u: [f64; 3], r: f64, dir: f64, x: [f64; 3], side: f64) -> Option<[f64; 3]> {
    let q = v3::sub(x, c);
    let along = dot(q, u);
    let qp: [f64; 3] = std::array::from_fn(|i| q[i] - along * u[i]);
    let rho = v3::norm(qp);
    if !(rho > r * (1.0 + 1e-9)) {
        return None;
    }
    let e = qp.map(|v| v / rho);
    let (n, k) = (cross(u, e), r / rho);
    let s = -side * dir * (1.0 - k * k).sqrt();
    Some(std::array::from_fn(|i| c[i] + r * (k * e[i] + s * n[i])))
}

impl Doc {
    fn cable_part(&mut self, path_at: &Sexp) -> R<(String, Xf)> {
        let path = self.name_of(path_at)?;
        let asm = &self.building.as_ref().unwrap().asm;
        self.check_contact_path(asm, &path).map_err(|m| self.err_hint(path_at, m, Some("a drive's stations are instances placed above it".into())))?;
        let (xf, _) = self.frame_of(&path, None).map_err(|m| self.err(path_at, m))?;
        Ok((path, xf))
    }

    fn point_of(&self, v: &Value, at: &Sexp) -> R<[NodeId; 3]> {
        match v {
            Value::Vec(p) if p.len() == 3 => Ok([self.as_field(p[0].clone(), at)?, self.as_field(p[1].clone(), at)?, self.as_field(p[2].clone(), at)?]),
            _ => Err(self.err(at, "a cable's path gave no point")),
        }
    }

    pub(super) fn drive_cable(&mut self, c: &Sexp, parts: &[Sexp], name: String, member: &[Sexp]) -> R<()> {
        let bad = |me: &Self, at: &Sexp, msg: &str| me.err_hint(at, msg, Some(USAGE_CABLE.into()));
        let asm = self.building.as_ref().unwrap().asm.name.clone();
        let [d_at, rope_at] = member else { return Err(bad(self, &parts[2], "a cable is (cable DIAMETER ROPE)")) };
        let d = self.drive_number(d_at, "a cable's diameter")?;
        let Some(d) = self.g.as_const(d).filter(|v| *v > 0.0 && v.is_finite()) else {
            return Err(self.err(d_at, "a cable's diameter is a number above 0 fixed when the model loads"));
        };
        let rope = self.eval(rope_at, &mut self.arg_env())?;
        let Some(ratio) = self.record_number(&rope, "min-sheave-ratio").filter(|v| *v > 0.0) else {
            let hint = "a rope is a record of what it may be bent round: wire-rope-7x19, wire-rope-7x7, wire-rope-7x49, braided-rope, or the design's own, \
                        (data name \"...\" min-sheave-ratio 25 max-fleet-angle 4) from its maker's sheet";
            return Err(self.err_hint(rope_at, "a cable's ROPE is a record with min-sheave-ratio, the least sheave diameter over the rope's", Some(hint.into())));
        };
        let surface_ratio = self.record_number(&rope, "min-surface-ratio").filter(|v| *v > 0.0);
        let rope_name = match &rope {
            Value::Data(r) => r.get("name").and_then(|v| v.value().as_str().map(str::to_string)),
            _ => None,
        };
        let half = 0.5 * d;

        // The stations and options, in the order written.
        let (mut stops, mut attrs): (Vec<Stop>, Vec<Sexp>) = (Vec::new(), Vec::new());
        let (mut length, mut fit, mut tension, mut advance, mut fleet) = (None, None, None, None, None);
        for s in &self.expand_for(&parts[3..])? {
            let Some((head, args)) = s.head_args() else { return Err(bad(self, s, "bad drive clause")) };
            let one = |me: &mut Self, slot: &mut Option<NodeId>, what: &str| -> R<()> {
                let [e] = args else { return Err(bad(me, s, &format!("usage: ({head} VALUE)"))) };
                if slot.is_some() {
                    return Err(me.err(s, format!("one ({head} ...) per drive")));
                }
                *slot = Some(me.drive_number(e, what)?);
                Ok(())
            };
            let zero = self.g.constant(0.0);
            match head {
                "anchor" => {
                    let [path_at, point] = args else { return Err(bad(self, s, "an end is (anchor PATH POINT)")) };
                    let (path, xf) = self.cable_part(path_at)?;
                    let o = self.station_point(&path, path_at, &xf, point, "an anchor's POINT", USAGE_CABLE)?;
                    stops.push(Stop { kind: Node::Anchor, path, at: path_at.clone(), xf, o: o.map(|f| self.still(f)), u: [zero; 3], radius: 0.0, dir: 0.0, groove: None });
                }
                "sheave" | "capstan" => {
                    let (path_at, radius, groove) = match args {
                        [path_at, radius] => (path_at, radius, None),
                        [path_at, radius, groove] => (path_at, radius, Some(groove)),
                        _ => return Err(bad(self, s, &format!("a wheel is ({head} PATH RADIUS), or ({head} PATH RADIUS FRAME) at a frame of its part"))),
                    };
                    let (path, mut xf) = self.cable_part(path_at)?;
                    // A groove of its own: the part's frame there, its origin the groove's centre and its z the axis.
                    let groove = match groove {
                        Some(g) => {
                            let Some(n) = g.sym() else { return Err(bad(self, g, "a wheel's FRAME is the name of a frame of its part, the groove's centre and axis")) };
                            xf = self.frame_of(&path, Some(n)).map_err(|m| self.err(g, m))?.0;
                            Some(n.to_string())
                        }
                        None => None,
                    };
                    let r = self.drive_number(radius, "a wheel's radius")?;
                    let Some(r) = self.g.as_const(r).filter(|v| *v != 0.0 && v.is_finite()) else {
                        let msg = "a wheel's RADIUS is its groove's tread radius, fixed when the model loads: above 0 wrapped counter-clockwise about its z, below 0 clockwise";
                        return Err(self.err(radius, msg));
                    };
                    let kind = if head == "sheave" { Node::Sheave } else { Node::Capstan };
                    let u = [xf.r[0][2], xf.r[1][2], xf.r[2][2]].map(|f| self.still(f));
                    stops.push(Stop { kind, path, at: path_at.clone(), xf, o: xf.t.map(|f| self.still(f)), u, radius: r.abs(), dir: r.signum(), groove });
                }
                "fairlead" | "eyelet" => {
                    let [path_at, point, radius] = args else { return Err(bad(self, s, &format!("a guide is ({head} PATH POINT RADIUS)"))) };
                    let (path, xf) = self.cable_part(path_at)?;
                    let o = self.station_point(&path, path_at, &xf, point, "a fairlead's POINT", USAGE_CABLE)?;
                    let r = self.drive_number(radius, "a fairlead's radius")?;
                    let Some(r) = self.g.as_const(r).filter(|v| *v > 0.0 && v.is_finite()) else {
                        return Err(self.err(radius, "a fairlead's RADIUS is the radius it turns the cable round, above 0 and fixed when the model loads"));
                    };
                    stops.push(Stop { kind: Node::Fairlead, path, at: path_at.clone(), xf, o: o.map(|f| self.still(f)), u: [zero; 3], radius: r, dir: 0.0, groove: None });
                }
                "pulley" | "idler" | "sprocket" | "clamp" => {
                    let msg = format!("a cable's wheels are (sheave PATH RADIUS) and (capstan PATH RADIUS), its ends (anchor PATH POINT): ({head} ...) is a belt's or a chain's");
                    return Err(bad(self, s, &msg));
                }
                "length" => one(self, &mut length, "a cable's length")?,
                "fit" => one(self, &mut fit, "a drive's fit")?,
                "advance" => one(self, &mut advance, "a cable's advance")?,
                "fleet" => one(self, &mut fleet, "a cable's fleet angle")?,
                "tension" if tension.is_none() && !args.is_empty() => {
                    let mut env = self.arg_env();
                    tension = Some(args.iter().map(|a| self.eval(a, &mut env)).collect::<R<Vec<Value>>>()?);
                }
                "attr" if args.len() == 2 => attrs.push(s.clone()),
                _ => return Err(bad(self, s, &format!("'{head}' is not a cable's station or option, or is given twice"))),
            }
        }
        let n = stops.len();
        let anchors = stops.iter().filter(|s| s.kind == Node::Anchor).count();
        let open = n >= 2 && stops[0].kind == Node::Anchor && stops[n - 1].kind == Node::Anchor;
        if (open && anchors != 2) || (!open && anchors != 0) {
            return Err(bad(self, c, "a cable ends on two anchors, written first and last, or closes on itself with none"));
        }
        if !open && stops.iter().filter(|s| s.wheel()).count() < 2 {
            return Err(bad(self, c, "a cable runs from an (anchor ...) to an (anchor ...), or is a loop round two wheels or more"));
        }
        if let Some((_, w)) =
            stops.iter().enumerate().find(|(i, s)| s.kind != Node::Anchor && stops[..*i].iter().any(|e| e.kind != Node::Anchor && e.path == s.path && e.groove == s.groove))
        {
            return Err(self.err(&w.at, format!("'{}' is a station of this drive twice: a wheel it meets again has a groove for each, (sheave PATH RADIUS FRAME)", w.path)));
        }
        if open && advance.is_some() {
            return Err(bad(self, c, "its anchors hold an open cable's material, so it has no (advance ...): it follows them"));
        }
        // An end on the wheel it is written beside is fixed to that wheel: the cable's wrap starts there.
        let seated_first = open && n > 2 && stops[1].wheel() && stops[1].path == stops[0].path;
        let seated_last = open && n > 2 && stops[n - 2].wheel() && stops[n - 2].path == stops[n - 1].path;

        // Where everything is as the model loads: what each run's tangent is found from, and whether it has one.
        let at_load = |me: &Self, f: [NodeId; 3]| f.map(|x| me.load_eval(x));
        let o_load: Vec<[f64; 3]> = stops.iter().map(|s| at_load(self, s.o)).collect();
        let u_load: Vec<[f64; 3]> = stops
            .iter()
            .map(|s| {
                let u = at_load(self, s.u);
                let l = v3::norm(u);
                if l > 0.0 { u.map(|v| v / l) } else { u }
            })
            .collect();
        let fld = |f: NodeId| Value::Field(f, None);
        let num = |me: &mut Self, v: f64| Value::Field(me.g.constant(v), None);
        let vec3 = |f: [NodeId; 3]| Value::list(f.map(|x| Value::Field(x, None)).to_vec());
        let mut nodes = Vec::new();
        for s in &stops {
            let (o, u, r, dir, wheel, at) = (s.o, s.u, s.radius + half, s.dir, s.wheel(), s.at.clone());
            nodes.push(match wheel {
                true => {
                    let (r, dir) = (num(self, r), num(self, dir));
                    self.std_call("cable-wheel", vec![vec3(o), vec3(u), r, dir], &at)?
                }
                false => self.std_call("cable-point", vec![vec3(o)], &at)?,
            });
        }
        // The runs: from each station to the next, (p, q) where it leaves the one and meets the other.
        let pairs: Vec<(usize, usize)> = if open { (0..n - 1).map(|i| (i, i + 1)).collect() } else { (0..n).map(|i| (i, (i + 1) % n)).collect() };
        let seated = |k: usize| (k == 0 && seated_first) || (open && k == n - 2 && seated_last);
        let mut runs: Vec<[[NodeId; 3]; 2]> = Vec::new();
        for (k, &(i, j)) in pairs.iter().enumerate() {
            let (a, b) = (&stops[i], &stops[j]);
            if seated(k) {
                let (w, x) = if a.wheel() { (i, j) } else { (j, i) };
                let seat = self.std_call("cable-seat", vec![nodes[w].clone(), vec3(stops[x].o)], &stops[x].at)?;
                let seat = self.point_of(&seat, &stops[x].at)?;
                runs.push([seat; 2]);
                continue;
            }
            let outside = |me: &Self, w: usize, x: usize| {
                let (s, e) = (&stops[w], &stops[x]);
                let msg = format!("the cable cannot run between '{}' and '{}': '{}' is inside the circle the cable wraps on '{}'", s.path, e.path, e.path, s.path);
                me.err_hint(&e.at, msg, Some("move it outside the wheel, or give the wheel the radius it has".into()))
            };
            let (ra, rb) = (a.radius + half, b.radius + half);
            let turns = match (a.wheel(), b.wheel()) {
                (true, true) => {
                    // Each end the tangent from the other, in turn from the centres, until neither moves.
                    let (mut p, mut q, mut turns) = (o_load[i], o_load[j], None);
                    for k in 1..=MOST_TURNS {
                        let Some(p1) = tangent(o_load[i], u_load[i], ra, a.dir, q, 1.0) else { return Err(outside(self, i, j)) };
                        let Some(q1) = tangent(o_load[j], u_load[j], rb, b.dir, p1, -1.0) else { return Err(outside(self, j, i)) };
                        let moved = v3::norm(v3::sub(p1, p)) + v3::norm(v3::sub(q1, q));
                        (p, q) = (p1, q1);
                        if moved <= 1e-13 * (1.0 + v3::norm(v3::sub(o_load[j], o_load[i]))) {
                            turns = Some(k);
                            break;
                        }
                    }
                    let Some(turns) = turns else {
                        let msg =
                            format!("no tangent was found from '{}' to '{}' in {MOST_TURNS} turns: the wheels are too near for the cable to run between them", a.path, b.path);
                        return Err(self.err(&b.at, msg));
                    };
                    // Twice what the pose it loads in takes: the motion may bring them nearer.
                    (2 * turns + 2).min(MOST_TURNS)
                }
                (true, false) if tangent(o_load[i], u_load[i], ra, a.dir, o_load[j], 1.0).is_none() => return Err(outside(self, i, j)),
                (false, true) if tangent(o_load[j], u_load[j], rb, b.dir, o_load[i], -1.0).is_none() => return Err(outside(self, j, i)),
                (false, false) if v3::norm(v3::sub(o_load[j], o_load[i])) <= 1e-9 => {
                    return Err(self.err(&b.at, format!("'{}' and '{}' hold the cable at one point: it has no run between them", a.path, b.path)));
                }
                _ => 1,
            };
            let turns = num(self, turns as f64);
            let Value::Vec(pq) = self.std_call("cable-run", vec![nodes[i].clone(), nodes[j].clone(), turns], c)? else { unreachable!("cable-run gives two points") };
            let (p, q) = (self.point_of(&pq[0], c)?, self.point_of(&pq[1], c)?);
            if a.wheel() && b.wheel() {
                // The final iteration constructs q tangent from p. Check the other end too:
                // convergence at load does not imply convergence when the wheels move closer.
                let miss = self.std_field("cable-tangent-miss", vec![nodes[i].clone(), vec3(p), vec3(q)], c)?;
                if self.g.as_const(miss).is_none() {
                    let (lo, hi) = (self.g.constant(-MESH), self.g.constant(MESH));
                    self.drive_within(c, format!("drive:{asm}/{name}/tangent-{}", k + 1), "radial miss (mm)", miss, lo, hi)?;
                }
            }
            runs.push([p, q]);
        }
        // The run that meets station i, and the one that leaves it.
        let into = |i: usize| if open { i.checked_sub(1) } else { Some((i + n - 1) % n) };
        let from = |i: usize| if open { (i + 1 < n).then_some(i) } else { Some(i) };

        // A fairlead rounds the corner the path makes at it: where its arc starts and ends, and the arc.
        let mut bends: Vec<Option<([NodeId; 3], [NodeId; 3], Value)>> = Vec::new();
        for (i, s) in stops.iter().enumerate() {
            if s.kind != Node::Fairlead {
                bends.push(None);
                continue;
            }
            let (Some(k_in), Some(k_out)) = (into(i), from(i)) else { unreachable!("a fairlead is no end") };
            let (a, b) = (runs[k_in][0], runs[k_out][1]);
            let (al, bl) = (at_load(self, a), at_load(self, b));
            let (d1, d2) = (v3::sub(o_load[i], al), v3::sub(bl, o_load[i]));
            if v3::norm(cross(d1, d2)) <= 1e-9 * v3::norm(d1) * v3::norm(d2) {
                let hint = "a fairlead turns the cable; where it only passes through, leave it out of the drive, or move it off the straight line";
                return Err(self.err_hint(&s.at, format!("the cable runs straight through '{}', or doubles back at it: it has no bend to round", s.path), Some(hint.into())));
            }
            let (e, r, at) = (s.o, s.radius + half, s.at.clone());
            let r = num(self, r);
            let Value::Vec(v) = self.std_call("cable-bend-arc", vec![vec3(e), vec3(a), vec3(b), r], &at)? else { unreachable!("cable-bend-arc gives a vec") };
            bends.push(Some((self.point_of(&v[0], &at)?, self.point_of(&v[1], &at)?, v[2].clone())));
        }
        // A run's line: between the wheels' tangent points, cut back to a fairlead's arc.
        let line_of = |k: usize| -> [[NodeId; 3]; 2] {
            let (i, j) = pairs[k];
            [bends[i].as_ref().map_or(runs[k][0], |b| b.1), bends[j].as_ref().map_or(runs[k][1], |b| b.0)]
        };

        // The path's pieces: each station's arc, then the run to the next.
        let (mut pieces, mut arc_at) = (Vec::new(), vec![None; n]);
        for i in 0..n {
            if stops[i].wheel() {
                let (Some(k_in), Some(k_out)) = (into(i), from(i)) else { unreachable!("a wheel is no end") };
                arc_at[i] = Some(pieces.len());
                pieces.push(self.std_call("cable-wrap", vec![nodes[i].clone(), vec3(runs[k_in][1]), vec3(runs[k_out][0])], &stops[i].at.clone())?);
            } else if let Some((_, _, arc)) = &bends[i] {
                arc_at[i] = Some(pieces.len());
                pieces.push(arc.clone());
            }
            if let Some(k) = from(i).filter(|&k| !seated(k)) {
                let [p, q] = line_of(k);
                if bends[i].is_some() || bends[pairs[k].1].is_some() {
                    // An unsigned path-line length hides a reversal when the two setbacks overlap.
                    let [a, b] = runs[k];
                    let room = self.std_field("cable-run-room", vec![vec3(a), vec3(b), vec3(p), vec3(q)], c)?;
                    if !(self.load_eval(room) > 0.0) {
                        return Err(self.err(c, format!("the fairlead bend leaves no straight run between '{}' and '{}'", stops[i].path, stops[pairs[k].1].path)));
                    }
                    if self.g.as_const(room).is_none() {
                        self.drive_claim(c, format!("drive:{asm}/{name}/run-{}", k + 1), "the fairlead bends fit on the run".into(), room, vec![("remaining-mm".into(), room)])?;
                    }
                }
                pieces.push(self.std_call("path-line", vec![vec3(p), vec3(q)], c)?);
            }
        }
        // Up: a wheel's axis, else the assembly's axis furthest from where the cable starts out.
        let up = match stops.iter().position(|s| s.wheel()) {
            Some(w) => u_load[w],
            None => {
                let t = v3::sub(o_load[1], o_load[0]);
                let k = (0..3).min_by(|&a, &b| t[a].abs().total_cmp(&t[b].abs())).unwrap();
                std::array::from_fn(|i| if i == k { 1.0 } else { 0.0 })
            }
        };
        let up = Value::list(up.iter().map(|&v| Value::Field(self.g.constant(v), None)).collect());
        let closed = num(self, if open { 0.0 } else { 1.0 });
        let route = self.std_call("cable-path", vec![Value::list(pieces), up, closed], c)?;
        let path_length = self.std_field("path-length", vec![route.clone()], c)?;
        let routed = self.load_eval(path_length);
        if !routed.is_finite() {
            return Err(self.err(c, "the cable's path has no length where the model loads: a wheel's frame or an anchor's point is not a number there"));
        }
        // Its length: as stated, else as routed where the model loads.
        let nominal = match length {
            Some(f) => {
                let fixed = self.still(f);
                if !self.g.as_const(fixed).is_some_and(|l| l.is_finite() && l > 0.0) {
                    return Err(bad(self, c, "a cable's (length MM) is a positive cut length fixed when the model loads"));
                }
                fixed
            }
            None => self.g.constant(routed),
        };
        let fit = fit.unwrap_or_else(|| self.g.constant(0.01));
        let zero = self.g.constant(0.0);
        let shift = advance.unwrap_or(zero);

        // The body: its shape, and the same section carried along the same path.
        let d_at = num(self, d);
        let shape = self.std_call("cable-along", vec![d_at.clone(), route.clone()], c)?;
        let carried = self.std_call("cable-carried", vec![d_at, route.clone(), fld(nominal), fld(shift)], c)?;
        let body = format!("{asm}/{name}");
        let sym = |k: &str| Sexp { k: SK::Sym(k.to_string()), line: c.line, col: c.col };
        let list = |items: Vec<Sexp>| Sexp { k: SK::List(items.into()), line: c.line, col: c.col };
        let mut clauses = vec![list(vec![sym("shape"), sym("drive.shape")]), list(vec![sym("attr"), sym("carried"), sym("drive.carried")])];
        {
            // What the cable is bought as, unless the design says: rope of its diameter, cut to its length.
            let says = |k: &[&str]| attrs.iter().any(|a| a.list().is_some_and(|l| l.get(1).and_then(Sexp::sym).is_some_and(|key| k.contains(&key))));
            // To the micron: what a cut can be measured to and more.
            let cut = (self.load_eval(nominal) * 1e3).round() / 1e3;
            let mut ours = Vec::new();
            if !says(&["cut-length-mm", "cut-length"]) {
                ours.push(format!("(attr cut-length-mm {cut})"));
            }
            if !says(&["process", "fabrication"]) {
                ours.push("(attr process \"buy\")".to_string());
            }
            if !says(&["description"]) {
                let rope = rope_name.clone().unwrap_or_else(|| "rope".to_string());
                let description = format!("{rope}, {d} mm, cut {cut:.1} mm{}", if open { "" } else { " and joined in a loop" });
                clauses.push(list(vec![sym("attr"), sym("description"), Sexp { k: SK::Str(description), line: c.line, col: c.col }]));
            }
            clauses.extend(crate::sexp::parse(&ours.join("\n")).expect("the cable's attributes parse"));
        }
        clauses.extend(attrs);
        let mut built = self.drive_body(&body, shape, carried, &clauses, c)?;
        // In the assembly's own coordinates.
        let place = self.identity();
        self.drive_instance(&name, &body, place);

        // The fleet angle it may meet a wheel at: the design's, else its rope's.
        let has_wheel = stops.iter().any(Stop::wheel);
        let fleet = match (fleet.map(|f| self.g.as_const(f)), self.record_number(&rope, "max-fleet-angle")) {
            (Some(Some(deg)), _) | (None, Some(deg)) if deg > 0.0 && deg < 90.0 => Some(deg),
            (Some(_), _) => return Err(bad(self, c, "(fleet DEG) is an angle strictly between 0 and 90 degrees, fixed when the model loads")),
            (None, _) if has_wheel => {
                let hint = "state (fleet DEG), the most its maker lets it run out of a sheave's plane (wire rope: 4 degrees, ISO 16625)";
                return Err(self.err_hint(rope_at, "this rope's record gives no max-fleet-angle", Some(hint.into())));
            }
            (None, _) => None,
        };

        // The wheels: a sheave turns on its mount with the cable; a capstan the design leaves still is turned
        // by it, and one the design holds is claimed not to slip.
        let (mut record, mut turned) = (Vec::new(), Vec::new());
        for i in 0..n {
            let s = &stops[i];
            let (kind, path, at, r, dir, xf, u) = (s.kind, s.path.clone(), s.at.clone(), s.radius + half, s.dir, s.xf, s.u);
            let said = match kind {
                Node::Anchor => "anchor",
                Node::Sheave => "sheave",
                Node::Capstan => "capstan",
                Node::Fairlead => "fairlead",
            };
            let mut row = serde_json::json!({"kind": said, "part": path});
            if kind == Node::Anchor {
                record.push(row);
                continue;
            }
            let (Some(k_in), Some(k_out)) = (into(i), from(i)) else { unreachable!("only an anchor is an end") };
            // What it bends the cable round, over the cable's diameter.
            let bend = 2.0 * s.radius / d;
            let least = if kind == Node::Fairlead { surface_ratio.unwrap_or(ratio) } else { ratio };
            let (bend_at, least_at) = (self.g.constant(bend), self.g.constant(least));
            let room = self.g.sub(bend_at, least_at);
            row["radius"] = serde_json::json!(s.radius);
            row["bend_ratio"] = serde_json::json!(bend);
            row["least_bend_ratio"] = serde_json::json!(least);
            if kind == Node::Fairlead {
                let turn = self.std_field("cable-turn", vec![vec3(stops[i].o), vec3(runs[k_in][0]), vec3(runs[k_out][1])], &at)?;
                let k = self.g.constant(180.0 / std::f64::consts::PI);
                let turn = self.g.mul(turn, k);
                row["turn_deg"] = serde_json::json!(self.load_eval(turn));
                // A fixed surface's ratio is for a rope turned more than a little on it.
                let (value, text) = match surface_ratio {
                    Some(_) if bend < least => {
                        let slight = self.g.constant(DEFLECTED);
                        let slight = self.g.sub(slight, turn);
                        (
                            self.g.max(room, slight),
                            format!(
                                "the fairlead's diameter over the cable's is the rope's least or more, or it turns the cable {DEFLECTED} degrees or less: value = max(D/d - least, {DEFLECTED} - turn) >= 0"
                            ),
                        )
                    }
                    _ => (room, "the fairlead's diameter over the cable's is the rope's least or more: value = D/d - least >= 0".to_string()),
                };
                self.drive_claim(c, format!("drive:{asm}/{name}/bend-{path}"), text, value, vec![("D/d".into(), bend_at), ("least".into(), least_at), ("turn".into(), turn)])?;
                record.push(row);
                continue;
            }
            let text = "the wheel's tread diameter over the cable's is the rope's least or more: value = D/d - least >= 0".to_string();
            self.drive_claim(c, format!("drive:{asm}/{name}/bend-{path}"), text, room, vec![("D/d".into(), bend_at), ("least".into(), least_at)])?;
            // It meets and leaves the wheel within the fleet angle of its plane.
            let mut sines = Vec::new();
            for k in [k_in, k_out] {
                if !seated(k) {
                    let [p, q] = line_of(k);
                    sines.push(self.std_field("cable-fleet", vec![vec3(u), vec3(p), vec3(q)], &at)?);
                }
            }
            if let (Some(deg), false) = (fleet, sines.is_empty()) {
                let worst = self.reduce(BinOp::Max, &sines);
                let most = self.g.constant(deg.to_radians().sin());
                let value = self.g.sub(most, worst);
                let text = format!("the cable meets and leaves the wheel within {deg} degrees of its plane: value = sin(fleet) - sin(angle) >= 0");
                self.drive_claim(c, format!("drive:{asm}/{name}/fleet-{path}"), text, value, vec![("sin(angle)".into(), worst), ("sin(fleet)".into(), most)])?;
                row["fleet_deg"] = serde_json::json!(self.load_eval(worst).asin().to_degrees());
            }
            // Where the cable meets it, as an angle about its axis, less the cable that has passed: what a
            // wheel that does not slip keeps. Read in the frame a free wheel is mounted on it is its turn.
            let arc_k = num(self, arc_at[i].unwrap() as f64);
            let station = self.std_field("cable-station", vec![route.clone(), arc_k], &at)?;
            let (fx, fy) = ([xf.r[0][0], xf.r[1][0], xf.r[2][0]], [xf.r[0][1], xf.r[1][1], xf.r[2][1]]);
            let met = self.std_field("cable-wheel-angle", vec![nodes[i].clone(), vec3(fx), vec3(fy), vec3(runs[k_in][1])], &at)?;
            let passed = self.g.sub(station, shift);
            let per = self.g.constant(dir / r);
            let passed = self.g.mul(passed, per);
            let angle = self.g.sub(met, passed);
            let angle0 = self.load_eval(angle);
            row["wrap_deg"] = {
                let arc_k = num(self, arc_at[i].unwrap() as f64);
                let sweep = self.std_field("cable-sweep", vec![route.clone(), arc_k], &at)?;
                serde_json::json!(self.load_eval(sweep).to_degrees())
            };
            // A cable ending on a wheel is fixed to it: nothing passes, and the wheel is its part's.
            let holds_end = seated(k_in) || seated(k_out);
            let moves = fx.iter().any(|&f| self.g.constant_value(f).is_none());
            let asm_now = &self.building.as_ref().unwrap().asm;
            let anchored = stops.iter().any(|e| e.kind == Node::Anchor && e.path == path);
            let own = asm_now.instances.iter().position(|x| x.name == path).filter(|&k| asm_now.instances[k].joint.is_none() && !anchored);
            let free = match kind {
                Node::Sheave => own,
                _ => own.filter(|_| !moves && self.rides_a_turn(&path, 0).is_none()),
            };
            if let Some(k) = free {
                self.drive_unridden(&name, &path, &at)?;
                let (a0, to_deg) = (self.g.constant(angle0), self.g.constant(180.0 / std::f64::consts::PI));
                let rad = self.g.sub(angle, a0);
                let deg = self.g.mul(rad, to_deg);
                self.drive_turns(k, &name, deg, c)?;
                turned.push(path.clone());
            } else if kind == Node::Capstan && !holds_end {
                let (r_at, a0) = (num(self, r), num(self, angle0));
                let slip = self.std_field("cable-slip", vec![r_at, fld(angle), a0], &at)?;
                let value = self.g.sub(fit, slip);
                let text = "the capstan grips: the cable stays where it met it as the model loads, value = fit - slip >= 0".to_string();
                self.drive_claim(c, format!("drive:{asm}/{name}/grip-{path}"), text, value, vec![("slip".into(), slip), ("fit".into(), fit)])?;
            }
            // The bend above is true given the RADIUS written; this proves it. The rope drawn round the groove where
            // the drive puts it, in its groove's coordinates (the part's, where it names no frame), over the arc it
            // wraps on the wheel at some moment of the motion, read now the drive has turned it, touches the wheel:
            // a pin smaller than written leaves a gap, a wheel larger overlaps it. On a V groove RADIUS is where the
            // rope's inner side runs, so the rope touches its flanks. And the wheel's rim within half the rope's
            // diameter of it, over that arc, is the same every step both ways: one land at RADIUS, the rest of the
            // rim short of it, touches the rope and is held to it nowhere else.
            {
                let wheel = self.end_shape(&path).map_err(|m| self.err(&at, m))?;
                let (wheel, placed) = match &stops[i].groove {
                    Some(g) => {
                        let child = self.end_child(&path).map_err(|m| self.err(&at, m))?;
                        let Some(local) = self.frames_of(&child).iter().find(|(n, _)| n == g).map(|(_, xf)| *xf) else {
                            unreachable!("a groove's frame was found when its station was read")
                        };
                        let back = self.inverse(&local);
                        let Value::Field(w, _) = self.to_world(&Value::Field(wheel, None), &back) else { unreachable!("a placed field is a field") };
                        (w, self.frame_of(&path, Some(g)).ok().map(|f| f.0))
                    }
                    None => (wheel, self.frame_of(&path, None).ok().map(|f| f.0)),
                };
                let (major, minor, wide) = (num(self, r), num(self, half), num(self, 2.0 * half));
                let torus = self.std_field("torus-z", vec![major.clone(), minor], &at)?;
                let band = self.std_field("torus-z", vec![major, wide], &at)?;
                let sweep = {
                    let arc_k = num(self, arc_at[i].unwrap() as f64);
                    let sweep = self.std_field("cable-sweep", vec![route.clone(), arc_k], &at)?;
                    self.load_eval(sweep)
                };
                let [before, entry] = runs[k_in];
                let arc = placed.and_then(|xf| self.loaded_arc(&xf, before, entry, runs[k_out][0], dir > 0.0, sweep));
                let step = match arc {
                    Some((a, b)) => (std::f64::consts::TAU / 13.0).min(0.5 * (b - a)),
                    None => std::f64::consts::TAU / 13.0,
                };
                self.drive_support(c, &format!("drive:{asm}/{name}"), &path, "cable", "step", wheel, torus, band, arc, step)?;
            }
            row["turned_by"] = serde_json::json!(if free.is_some() {
                "drive"
            } else if holds_end {
                "its end"
            } else if moves {
                "design"
            } else {
                "none"
            });
            record.push(row);
        }

        // The runs: each a coupling at the tension given, its ends the tangent points.
        let mut span_lengths = Vec::new();
        for (k, &(i, j)) in pairs.iter().enumerate() {
            if seated(k) {
                continue;
            }
            let [p, q] = line_of(k);
            let (pl, ql) = (at_load(self, p), at_load(self, q));
            span_lengths.push((stops[i].path.clone(), stops[j].path.clone(), v3::norm(v3::sub(ql, pl))));
            let Some(tension) = &tension else { continue };
            // Both ends on one part: its pull stays inside the part.
            if stops[i].path == stops[j].path {
                continue;
            }
            let mut args = vec![Value::list(vec![vec3(p), vec3(q)])];
            args.extend(tension.iter().cloned());
            let Value::Fn(kind) = self.std_call("cable-span", args, c)? else { unreachable!("cable-span gives a relation's kind") };
            self.relate_kind(c, c, USAGE_CABLE, (stops[i].path.clone(), None), (stops[j].path.clone(), None), kind)?;
        }

        // It keeps its length: a tendon's joints move as its wraps and runs let them, and no further.
        let gap = self.g.sub(path_length, nominal);
        let (lo, hi) = (self.g.neg(fit), fit);
        self.drive_within(c, format!("drive:{asm}/{name}/closure"), "gap", gap, lo, hi)?;

        // The solved drive, as data on the cable's body: what a parts list and later proofs read.
        let n_of = |v: f64| serde_json::Number::from_f64(v).map_or(serde_json::Value::Null, serde_json::Value::Number);
        let data = serde_json::json!({
            "member": "cable", "diameter": d, "rope": rope_name, "closed": !open, "length": n_of(routed),
            "nominal_length": n_of(self.load_eval(nominal)), "min_sheave_ratio": ratio, "min_surface_ratio": surface_ratio, "max_fleet_deg": fleet,
            "stations": record, "turns": turned,
            "runs": span_lengths.iter().map(|(a, b, l)| serde_json::json!({"from": a, "to": b, "length": n_of(*l)})).collect::<Vec<_>>(),
            "coupled": tension.is_some(),
        });
        let mut all: Vec<(String, Value)> = built.attrs.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        if all.iter().any(|(k, _)| k == "drive") {
            return Err(self.err(c, "a drive's cable has its own (attr drive ...): the solved drive"));
        }
        all.push(("drive".into(), Value::Data(Data::new(data))));
        built.attrs = Attrs::new(all);
        let idx = self.bodies.len();
        self.body_index.insert(body, idx);
        self.bodies.push(built);
        Ok(())
    }
}
