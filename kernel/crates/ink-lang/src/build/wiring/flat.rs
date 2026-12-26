//! A flat cable, a ribbon or a flex: `(vec "flat" WIDTH THICKNESS)` in its make. It bends about its width and turns aside by
//! folding, as one is laid by hand (std's `ribbon-cable`, `(folded RADIUS)`), before any wire: those go round it.
use super::*;
use ink_core::v3;

/// Why where it lies is an estimate.
pub(super) const LIES: &str = "a flat cable is laid the shortest clear way, folded flat, and not let go";

/// How much wider than the cable, and what that is kept clear by, what it goes into is open round it, mm.
const OPEN: f64 = 0.05;

impl Doc {
    /// Takes `(folded MM)` out of a wire's steps.
    pub(super) fn folds_at(&mut self, steps: &mut Vec<Sexp>) -> R<Option<f64>> {
        let mut out = None;
        for s in steps.extract_if(.., |s| is(s, "folded")).collect::<Vec<_>>() {
            let Some(("folded", [mm])) = s.head_args() else { return self.wire_err(&s, format!("'{s}' is not (folded MM)")) };
            let f = self.field_of(mm, Quantity::Length, "a fold", &mut self.arg_env())?;
            if out.replace(self.const_of(mm, f)?).is_some() {
                return self.wire_err(&s, "how a cable is folded is said twice");
            }
        }
        Ok(out)
    }

    /// The end of a flat cable of this width that goes to `side`, x across it from its first core's pin to its last's: so
    /// which way it has to be turned and folded follows from the pins at both ends. Its cores lie in one row, evenly across
    /// it, and each has to be on its own pin there.
    pub(super) fn flat_end(&mut self, c: &Sexp, name: &str, side: &Side, at: &Xf, width: f64) -> R<Xf> {
        let port = format!("{}/{}", side[0].1.part, side[0].1.on);
        if self.moves(at) {
            return self.wire_err(c, format!("wire '{name}' is flat, and its port {port} moves with t: a flat cable is laid between ports that stay"));
        }
        let (middle, axes) = self.hold_at(c, at)?;
        let pins = side.iter().map(|(_, _, pin)| Ok(v3::sub(self.numbers(c, pin.at.t)?, middle))).collect::<R<Vec<V3>>>()?;
        let row = v3::sub(pins[pins.len() - 1], pins[0]);
        let across = v3::direction(v3::sub(row, v3::scale(axes[2], v3::dot(row, axes[2])))).unwrap_or(axes[0]);
        let pitch = width / pins.len() as f64;
        for (k, (pin, (core, ..))) in pins.iter().zip(side).enumerate() {
            let place = v3::scale(across, pitch * (k as f64 - 0.5 * (pins.len() - 1) as f64));
            let off = v3::norm(v3::sub(*pin, place));
            if off > 0.499 * pitch {
                return Err(self.err_hint(
                    c,
                    format!("wire '{name}' is flat, and its core '{core}' is {off:.2} mm from its pin at {port}: its cores lie in one row there, {pitch:.2} mm apart, in their order"),
                    Some("say which core goes where in the order the pins are in, (cores (CORE FROM TO) ...), or what it is pressed into, (end from|to PLUG), whose port has them in one row".into()),
                ));
            }
        }
        // (What rounding leaves of a turn is no slope: multiplied on, it leaves the range of numbers.)
        let clean = |v: V3| v.map(|x| if x.abs() < 1e-15 { 0.0 } else { x });
        let (across, out) = (clean(across), clean(axes[2]));
        Ok(self.placed_at(middle, [across, clean(v3::cross(out, across)), out]))
    }

    /// Lays every flat cable, each among those before it. One that finds no way so is laid before the others, once each.
    pub(super) fn flats_laid(&mut self, loom: &Loom, near: &[Near], gaps: &[f64]) -> R<Vec<(usize, Laid)>> {
        let mut order: Vec<usize> = (0..loom.runs.len()).filter(|&w| loom.runs[w].make.flat.is_some()).collect();
        let Some(&w) = order.first() else { return Ok(Vec::new()) };
        let on = |r: &Run| r.cores.iter().flat_map(|c| c.ends.iter().flatten().cloned()).collect::<Vec<_>>();
        for &w in &order {
            let mine = on(&loom.runs[w]);
            if let Some((o, end)) = loom.runs.iter().enumerate().filter(|(k, _)| *k != w).find_map(|(_, o)| Some((o, on(o).into_iter().find(|e| mine.contains(e))?))) {
                let (name, other) = (&loom.runs[w].name, &o.name);
                return self.wire_err(&loom.runs[w].c, format!("wire '{name}' is flat, and wire '{other}' is on its contact {end} too: a flat cable has its contacts to itself"));
            }
        }
        let mut parts = self.near_kept(&loom.runs[w].c, near, None, &[])?;
        if self.drawing.is_some() {
            self.sliders_held(&mut [], &mut [], parts.iter_mut().map(|p| &mut p.1));
        }
        let (mut first, mut trouble) = (Vec::new(), None);
        loop {
            let (mut around, mut out) = (parts.clone(), Vec::new());
            let lost = order.iter().find_map(|&w| match self.flat_laid(&loom.runs[w], &around, gaps[w]) {
                Ok(flat) => {
                    around.push((loom.runs[w].name.clone(), flat.node, gaps[w]));
                    out.push((w, flat));
                    None
                }
                Err(no) => Some((w, no)),
            });
            let Some((w, no)) = lost else { return Ok(out) };
            let alone = order[0] == w;
            let no = trouble.get_or_insert(no).clone();
            if alone || first.contains(&w) {
                return Err(no);
            }
            first.push(w);
            order.retain(|&o| o != w);
            order.insert(0, w);
        }
    }

    /// Lays one among `parts`, `gap` clear of them, or as clear as each asks if that is more.
    fn flat_laid(&mut self, r: &Run, parts: &[(String, NodeId, f64)], gap: f64) -> R<Laid> {
        let c = &r.c;
        let [width, thickness] = r.make.flat.expect("it is flat");
        let mut ends = Vec::new();
        for (at, lead) in &r.ends {
            let (at, axes) = self.hold_at(c, at)?;
            ends.push((at, axes, self.const_of(c, *lead)?));
        }
        // The very body each end goes into is open round it there.
        let mut around = Vec::new();
        for (path, part, theirs) in parts {
            // (Where a wire of a part hangs is an estimate, which shapes no list: where this lies is said to be one, `LIES`.)
            let part = if self.is_estimate(*part) { self.g.untagged(*part) } else { *part };
            let more = self.g.constant((theirs - gap).max(0.0));
            let mut open = self.g.sub(part, more);
            for ((at, axes, lead), _) in ends.iter().zip(&r.into).filter(|(_, into)| into.iter().any(|i| i.body == *path)) {
                let hole = self.flat_hole(*at, axes, [width, thickness], *lead, gap);
                let beyond = self.g.neg(hole);
                open = self.g.max(open, beyond);
            }
            self.placed_labels.entry(open).or_insert_with(|| path.clone());
            around.push(open);
        }
        let around = self.reduce(BinOp::Min, &around);
        let number = |me: &mut Self, x: f64| Value::Field(me.g.constant(x), None);
        let three = |me: &mut Self, v: V3| Value::list(v.map(|x| number(me, x)).to_vec());
        let mut args = Vec::new();
        for (at, axes, lead) in &ends {
            let port = vec![three(self, *at), three(self, axes[2]), number(self, *lead), three(self, axes[0])];
            args.push(Value::list(port));
        }
        args.push(Value::Field(around, None));
        args.extend([width, thickness, gap, r.make.bend].map(|x| number(self, x)));
        args.push(Value::Str(COLORS[0].1.into()));
        let fold = number(self, r.fold.unwrap_or(r.make.bend));
        args.push(Value::list(vec![Value::Str("folded".into()), fold]));
        if let Some(mm) = r.length {
            args.push(Value::list(vec![number(self, mm)]));
        }
        let cable = self.std_call("ribbon-cable", args, c).map_err(|no| flat_said(&r.name, gap, no))?;
        // (vec (vec (vec PIECES ...)) (vec SHAPE) ...): each piece its kind, its length, ... and its radius fifth.
        let first = |v: &Value| if let Value::Vec(v) = v { v.first().cloned() } else { None };
        let Value::Vec(of) = &cable else { return Err(self.err(c, "std's ribbon-cable gives a list")) };
        let (path, shape) = (of.first().and_then(first), of.get(1).and_then(first));
        let (Some(path), Some(Value::Vec(pieces)), Some(Value::Field(shape, _))) = (path.clone(), path.as_ref().and_then(first), shape) else {
            return Err(self.err(c, "std's ribbon-cable gives (vec PATHS SHAPES ...)"));
        };
        let read = |piece: &Value, k: usize| match piece {
            Value::Vec(p) => p.get(k).and_then(|v| if let Value::Field(f, _) = v { self.load_value(*f) } else { None }),
            _ => None,
        };
        let length = pieces.iter().filter_map(|p| read(p, 1)).sum();
        let tightest = pieces.iter().filter(|p| read(p, 0) == Some(1.0)).filter_map(|p| read(p, 4)).fold(f64::INFINITY, f64::min);
        let straight = |(at, axes, lead): &(V3, [V3; 3], f64)| [*at, v3::add(*at, v3::scale(axes[2], *lead))];
        // Each of its wires, and which is the first: by that one sees which way round it goes.
        let color = r.look.first().cloned().unwrap_or_else(|| Value::Str(COLORS[0].1.into()));
        let mut args = vec![path, number(self, width), number(self, thickness), number(self, r.make.cores.len() as f64)];
        for v in [color.clone(), r.look.get(1).cloned().unwrap_or(color)] {
            args.push(crate::look::read(&mut self.g, "color", v).map_err(|m| self.err(c, m))?);
        }
        let paint = self.std_call("folded-paint", args, c)?;
        Ok(Laid::flat(shape, paint, length, tightest, r.make.radius, [straight(&ends[0]), straight(&ends[1])]))
    }

    /// What a plug is open in round a flat cable, from where that ends: along the straight of it and past its rim, by its width
    /// and thickness.
    pub(crate) fn flat_hole(&mut self, at: V3, axes: &[V3; 3], [width, thickness]: [f64; 2], lead: f64, gap: f64) -> NodeId {
        let (more, past) = (gap + OPEN, ink_route::rim(0.5 * thickness) + gap);
        self.slab(at, axes, [[-0.5 * width - more, 0.5 * width + more], [-0.5 * thickness - more, 0.5 * thickness + more], [-past, lead + past]])
    }

    /// What lies between these, mm along each of three axes, square to each other, from a point.
    fn slab(&mut self, at: V3, axes: &[V3; 3], within: [[f64; 2]; 3]) -> NodeId {
        let mut sides = Vec::new();
        for (axis, [low, high]) in axes.iter().zip(within) {
            let mut along = self.g.constant(-v3::dot(at, *axis));
            for (x, var) in axis.iter().zip([Var::X, Var::Y, Var::Z]) {
                let (x, var) = (self.g.constant(*x), self.g.var(var));
                let share = self.g.mul(x, var);
                along = self.g.add(along, share);
            }
            let (low, high) = (self.g.constant(low), self.g.constant(high));
            sides.extend([self.g.sub(low, along), self.g.sub(along, high)]);
        }
        // (And within the plain box round that: turned, it is not seen to end anywhere by one that asks how far it reaches.)
        for (i, var) in [Var::X, Var::Y, Var::Z].into_iter().enumerate() {
            let [low, high] = [0, 1].map(|end| {
                let reach = (0..3).map(|k| (axes[k][i] * within[k][0], axes[k][i] * within[k][1])).map(|(a, b)| if end == 0 { a.min(b) } else { a.max(b) });
                self.g.constant(at[i] + reach.sum::<f64>())
            });
            let x = self.g.var(var);
            sides.extend([self.g.sub(low, x), self.g.sub(x, high)]);
        }
        self.reduce(BinOp::Max, &sides)
    }
}

/// What std's words for a ribbon say no with, in a wiring's.
fn flat_said(name: &str, gap: f64, mut no: InkError) -> InkError {
    no.message = format!("flat cable '{name}', kept {gap} mm clear: {}", no.message);
    no.hint = no.hint.map(|h| {
        h.replace(", or leave out (folded ...) and the ribbon twists to meet the far row", "")
            .replace("check port clearance (omit the mating housings), give", "give")
            .replace("fold radius", "fold radius, (folded MM), or set its ports farther from what it meets. Not every way is tried: one may be clear yet")
    });
    no
}
