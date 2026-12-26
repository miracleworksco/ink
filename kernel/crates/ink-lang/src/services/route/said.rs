//! What `ink_route` lays, as std takes it: lists of numbers and formulas; and how it is put in words. Here, and not in
//! that crate, whose code settled wires are kept by.
use super::*;

/// A length a cable needs, rounded up to a tenth.
pub(super) fn mm(x: f64) -> String {
    if x < 1e12 { format!("{:.1} mm", (x * 10.0 - 1e-9).ceil() / 10.0 + 0.0) } else { format!("{x:e} mm") }
}

/// The length a cable was given, in the fewest decimals that say it to the nanometre and as less than what it needs.
pub(super) fn given(x: f64, need: f64) -> String {
    let says = |s: &String| s.parse().is_ok_and(|v: f64| (v - x).abs() < 1e-6 && v < need);
    if x < 1e12 { (1..=17).map(|d| format!("{x:.d$}")).find(says).unwrap_or_else(|| x.to_string()) + " mm" } else { format!("{x:e} mm") }
}

/// A length as it is, in the fewest decimals that say it to the nanometre.
pub(crate) fn exact(x: f64) -> String {
    given(x, f64::INFINITY)
}

fn one(n: NodeId) -> Value {
    Value::Field(n, None)
}

fn three(p: [NodeId; 3]) -> Value {
    Value::list(p.map(one).to_vec())
}

impl Doc {
    fn route_one(&mut self, x: f64) -> Value {
        one(self.g.constant(x))
    }

    fn route_three(&mut self, p: V3) -> Value {
        three(p.map(|x| self.g.constant(x)))
    }

    /// A path as std has it: its pieces that have a length (a lead of nothing has none, and so no way it runs), each (vec 0 LENGTH FROM TO), or (vec 1 LENGTH CENTRE AXIS RADIUS OUT ANGLE RADIUS).
    pub(super) fn route_path(&mut self, path: &[Piece]) -> Value {
        let piece = |p: &Piece| {
            let [kind, long] = [p.arc.is_some() as usize as f64, p.length()].map(|x| self.route_one(x));
            Value::list(match p.arc {
                None => vec![kind, long, self.route_three(p.a), self.route_three(p.b)],
                Some((c, axis, r, angle)) => {
                    let [r, angle] = [r, angle].map(|x| self.route_one(x));
                    vec![kind, long, self.route_three(c), self.route_three(axis), r.clone(), self.route_three(unit(sub(p.a, c))), angle, r]
                }
            })
        };
        Value::list(path.iter().filter(|p| p.length() > 1e-9).map(piece).collect())
    }

    /// A folded ribbon as std has it: a path (`route_path`) whose pieces may be folds, (vec 2 LENGTH CENTRE AXIS RADIUS OUT ANGLE CLIMB).
    pub(super) fn route_ribbon(&mut self, parts: &[folds::Part]) -> Value {
        let part = |p: &folds::Part| {
            let long = self.route_one(p.length);
            Value::list(match p.turn {
                None => vec![self.route_one(0.), long, self.route_three(p.a), self.route_three(p.end().0)],
                Some(k) => {
                    let (kind, last) = if k.climb != 0. { (2., k.climb) } else { (1., k.radius) };
                    let [kind, radius, angle, last] = [kind, k.radius, k.angle, last].map(|x| self.route_one(x));
                    vec![kind, long, self.route_three(k.centre), self.route_three(k.axis), radius, self.route_three(unit(sub(p.a, k.centre))), angle, last]
                }
            })
        };
        Value::list(parts.iter().map(part).collect())
    }

    /// A tie as std has it, (vec AT ALONG RADIUS ACROSS).
    pub(super) fn route_tie(&mut self, t: &loose::Tied) -> Value {
        Value::list(vec![self.route_three(t.at), self.route_three(t.along), self.route_one(t.radius), self.route_three(t.across)])
    }

    /// A conductor that moves as std's moving-path has it: its length and roll, its pieces as any path's, its bows, and
    /// its tightest bend and how fast its row turns.
    pub(crate) fn route_moved(&mut self, cable: &moving::Followed, c: &moving::Conductor) -> Value {
        let lead = |me: &mut Self, (long, [a, b]): (f64, [[NodeId; 3]; 2])| Value::list(vec![me.route_one(0.), me.route_one(long), three(a), three(b)]);
        let mut pieces = vec![lead(self, c.leads[0])];
        for moving::Bowed { arc: a, .. } in &c.bows {
            pieces.push(Value::list(vec![self.route_one(1.), one(a.length), three(a.centre), three(a.axis), one(a.radius), three(a.from), one(a.angle), one(a.radius)]));
        }
        pieces.push(lead(self, c.leads[1]));
        let bow = |b: &moving::Bowed| {
            let [[a, t], [to, u]] = b.ends;
            Value::list([a, t, b.curve, to, u].into_iter().chain(b.row.into_iter().flatten()).map(three).collect())
        };
        let bows = c.bows.iter().map(bow).collect();
        let [length, bend, turn] = [cable.length, cable.bend, cable.turn].map(|x| self.route_one(x));
        Value::list(vec![Value::list(vec![length, one(c.roll)]), Value::list(pieces), Value::list(bows), Value::list(vec![bend, turn])])
    }

    /// Why a ribbon does not fold from port to port, and what to do about it.
    pub(super) fn route_unfolded(&self, e: &Sexp, ribbon: &folds::Ribbon, no: folds::No, by: Option<String>) -> InkError {
        let never = "a folded ribbon never twists: it bends about its width and folds a quarter turn";
        let cut = |need: f64| given(ribbon.length.unwrap_or_default(), need);
        let (message, hint) = match no {
            folds::No::Askew(deg) => (
                format!("the two ports' rows are {deg:.1} degrees apart, neither parallel nor square: {never}"),
                "turn a port so the rows are parallel or square, or leave out (folded ...) and the ribbon twists to meet the far row".into(),
            ),
            folds::No::Opposed => (
                format!("the two ports' rows run opposite ways in one plane, so the ribbon's first pin would land on the last: {never}"),
                "turn one port half round about its exit so pin 1 meets pin 1, or move it across the ribbon so two folds can turn it back".into(),
            ),
            folds::No::Aside(over, need) => (
                format!("the far port is {} to the side, across the ribbon: two folds of {} mm radius need at least {}", mm(over), ribbon.crease, mm(need)),
                "line the ports up across the ribbon, move them further apart, or fold it tighter".into(),
            ),
            folds::No::Blocked(near) => (
                format!(
                    "no clear folded route found with these leads, a {} mm bend radius and folds of {} mm radius{}",
                    ribbon.bend,
                    ribbon.crease,
                    near.map_or(String::new(), |p| format!(": the shortest meets {} near ({:.1}, {:.1}, {:.1})", by.unwrap_or("material".into()), p[0], p[1], p[2]))
                ),
                "check port clearance (omit the mating housings), give the ribbon room to fold (its width and a little more either side of the corner), or use a smaller bend or fold radius".into(),
            ),
            folds::No::Short(need) => (
                format!("cable length {} is too short: the shortest clear folded route found needs {}", cut(need), mm(need)),
                format!("use a ribbon at least {} long, or bring the ports closer", mm(need)),
            ),
            folds::No::Far(best) => (
                format!("cable length {} is too short to reach the far port folded: the shortest clear route found is {}", cut(best), mm(best)),
                "use a longer ribbon, or bring the ports closer".into(),
            ),
            folds::No::Slack(best) => (
                format!(
                    "cable length {} does not lay out folded: its slack would bend tighter than the {} mm bend radius, or meet an obstacle or the ribbon itself, every way tried",
                    cut(f64::INFINITY),
                    ribbon.bend
                ),
                format!("use a shorter ribbon (the shortest clear route found is {}), a smaller bend radius, or give the slack more room", mm(best)),
            ),
        };
        self.err_hint(e, message, Some(hint))
    }
}
