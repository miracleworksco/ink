//! The pieces std's paths and cables are made of (its "paths" section says what each holds): their points and ways, how
//! they join, and what a wire along them fills.
use super::*;
use crate::graph::{bin_f64, un_f64, undefined_bin, undefined_un};

/// A number of a piece. What is worked out of plain floats, as all a settled wire is, is a float, and a node only where a
/// field reads it. Any other (one that reads a param, or is known more exactly than its float) is the graph's to work out.
#[derive(Clone, Copy)]
enum Num {
    Float(f64),
    Node(NodeId),
}
use Num::*;
type Point = [Num; 3];

enum Way {
    Line(Point, Point),
    /// About a point and an axis at a radius, from the direction out to its start, by an angle; and what it climbs per radian.
    Turn {
        about: Point,
        axis: Point,
        radius: Num,
        out: Point,
        angle: Num,
        climb: Option<Num>,
    },
}

struct Part {
    length: Num,
    way: Way,
}

/// The arithmetic of them, by std's own order of it.
impl Doc {
    fn num(&self, n: NodeId) -> Num {
        self.g.float(n).map_or(Node(n), Float)
    }

    fn node(&mut self, n: Num) -> NodeId {
        match n {
            Float(v) => self.g.constant(v),
            Node(n) => n,
        }
    }

    fn un_of(&mut self, op: UnOp, a: Num) -> Num {
        match a {
            Float(x) if undefined_un(op, x).is_none() && !(op == UnOp::Sqrt && x < 0.) => Float(un_f64(op, x)),
            a => {
                let a = self.node(a);
                Node(self.g.un(op, a))
            }
        }
    }

    fn of(&mut self, op: BinOp, a: Num, b: Num) -> Num {
        match (a, b) {
            (Float(x), Float(y)) if undefined_bin(op, x, y).is_none() => Float(bin_f64(op, x, y)),
            _ => {
                let (a, b) = (self.node(a), self.node(b));
                Node(self.g.bin(op, a, b))
            }
        }
    }

    fn each(&mut self, op: BinOp, a: Point, b: Point) -> Point {
        std::array::from_fn(|i| self.of(op, a[i], b[i]))
    }

    fn times(&mut self, a: Point, k: Num) -> Point {
        self.each(BinOp::Mul, a, [k; 3])
    }

    /// Joined two halves at a time, as `reduce` does.
    fn all_of(&mut self, op: BinOp, of: &[Num]) -> Num {
        if let [one] = of {
            return *one;
        }
        let (a, b) = of.split_at(of.len() / 2);
        let (a, b) = (self.all_of(op, a), self.all_of(op, b));
        self.of(op, a, b)
    }

    fn dot_of(&mut self, a: Point, b: Point) -> Num {
        let each = self.each(BinOp::Mul, a, b);
        self.all_of(BinOp::Add, &each)
    }

    fn norm_of(&mut self, a: Point) -> Num {
        let square = self.dot_of(a, a);
        self.un_of(UnOp::Sqrt, square)
    }

    fn cross_of(&mut self, a: Point, b: Point) -> Point {
        [[1, 2], [2, 0], [0, 1]].map(|[i, j]| {
            let (one, other) = (self.of(BinOp::Mul, a[i], b[j]), self.of(BinOp::Mul, a[j], b[i]));
            self.of(BinOp::Sub, one, other)
        })
    }

    fn hypot_of(&mut self, a: Num, b: Num) -> Num {
        let squares = [self.un_of(UnOp::Square, a), self.un_of(UnOp::Square, b)];
        let sum = self.all_of(BinOp::Add, &squares);
        self.un_of(UnOp::Sqrt, sum)
    }

    /// `(cos, sin)` of an angle, in radians.
    fn turned(&mut self, angle: Num) -> [Num; 2] {
        [self.un_of(UnOp::Cos, angle), self.un_of(UnOp::Sin, angle)]
    }

    fn here(&mut self) -> Point {
        [Var::X, Var::Y, Var::Z].map(|v| Node(self.g.var(v)))
    }
}

impl Doc {
    fn part(&mut self, e: &Sexp, v: &Value) -> R<Part> {
        let number = |v: &Value| if let Value::Field(n, _) = v { Some(self.num(*n)) } else { None };
        let point = |v: &Value| {
            let Value::Vec(v) = v else { return None };
            let [a, b, c] = v.as_slice() else { return None };
            Some([number(a)?, number(b)?, number(c)?])
        };
        let read = || {
            let Value::Vec(v) = v else { return None };
            let Some(Value::Field(kind, _)) = v.first() else { return None };
            let way = match (self.g.constant_value(*kind)?, &v[2..]) {
                (0., [a, b]) => Way::Line(point(a)?, point(b)?),
                (kind @ (1. | 2.), [about, axis, radius, out, angle, last]) => {
                    let climb = number(last)?;
                    Way::Turn { about: point(about)?, axis: point(axis)?, radius: number(radius)?, out: point(out)?, angle: number(angle)?, climb: (kind == 2.).then_some(climb) }
                }
                _ => return None,
            };
            Some(Part { length: number(&v[1])?, way })
        };
        read().ok_or_else(|| {
            self.err_hint(e, "this is no piece of a path", Some("a path's pieces are (path-line a b), (path-arc c u r f sweep) and (path-helix c u r f sweep climb)".into()))
        })
    }

    fn piece_start(&mut self, p: &Part) -> Point {
        match p.way {
            Way::Line(a, _) => a,
            Way::Turn { about, radius, out, .. } => {
                let out = self.times(out, radius);
                self.each(BinOp::Add, about, out)
            }
        }
    }

    /// How far from its start it is `along` it.
    fn piece_move(&mut self, p: &Part, along: Num) -> Point {
        match p.way {
            Way::Line(a, b) => {
                let way = self.line_way(p.length, a, b);
                self.times(way, along)
            }
            Way::Turn { axis, radius, out, angle, climb, .. } => {
                let angle = self.angle_at(p.length, angle, along);
                let ([c, s], side) = (self.turned(angle), self.cross_of(axis, out));
                let back = self.of(BinOp::Sub, c, Float(1.));
                let (back, side) = (self.times(out, back), self.times(side, s));
                let round = self.each(BinOp::Add, back, side);
                let round = self.times(round, radius);
                let Some(climb) = climb else { return round };
                let up = self.of(BinOp::Mul, climb, angle);
                let up = self.times(axis, up);
                self.each(BinOp::Add, round, up)
            }
        }
    }

    fn line_way(&mut self, length: Num, a: Point, b: Point) -> Point {
        let way = self.each(BinOp::Sub, b, a);
        self.each(BinOp::Div, way, [length; 3])
    }

    fn angle_at(&mut self, length: Num, angle: Num, along: Num) -> Num {
        let part = self.of(BinOp::Mul, along, angle);
        self.of(BinOp::Div, part, length)
    }

    fn piece_tangent(&mut self, e: &Sexp, p: &Part, along: Num) -> R<Point> {
        Ok(match p.way {
            Way::Line(a, b) => self.line_way(p.length, a, b),
            Way::Turn { axis, radius, out, angle, climb, .. } => {
                let sense = self.un_of(UnOp::Abs, angle);
                let sense = self.of(BinOp::Div, angle, sense);
                let angle = self.angle_at(p.length, angle, along);
                let ([c, s], side) = (self.turned(angle), self.cross_of(axis, out));
                let (side, back) = (self.times(side, c), self.times(out, s));
                let round = self.each(BinOp::Sub, side, back);
                let round = self.times(round, sense);
                let Some(climb) = climb else { return Ok(round) };
                let up = self.of(BinOp::Mul, sense, climb);
                let (round, up) = (self.times(round, radius), self.times(axis, up));
                let way = self.each(BinOp::Add, round, up).map(|n| self.node(n));
                let hint = "a helix has a radius over 0 and an angle that is not 0";
                let way = self.unit(&way, e, "the way along a path's helix", hint, false)?.0;
                std::array::from_fn(|i| self.num(way[i]))
            }
        })
    }

    /// A wire's piece: a line's a capsule, an arc's a torus between the radial planes through its ends (the lines either
    /// side round them off).
    fn piece_solid(&mut self, p: &Part, radius: Num) -> Num {
        let here = self.here();
        let far = match p.way {
            Way::Line(a, b) => {
                let (from, way) = (self.each(BinOp::Sub, here, a), self.each(BinOp::Sub, b, a));
                let (on, whole) = (self.dot_of(from, way), self.dot_of(way, way));
                let part = self.of(BinOp::Div, on, whole);
                let part = self.of(BinOp::Max, part, Float(0.));
                let part = self.of(BinOp::Min, part, Float(1.));
                let near = self.times(way, part);
                let off = self.each(BinOp::Sub, from, near);
                self.norm_of(off)
            }
            Way::Turn { about, axis, radius: bend, out, angle, .. } => {
                let from = self.each(BinOp::Sub, here, about);
                let half = self.of(BinOp::Mul, Float(0.5), angle);
                let ([c, s], side) = (self.turned(half), self.cross_of(axis, out));
                let (ahead, aside) = (self.times(out, c), self.times(side, s));
                let middle = self.each(BinOp::Add, ahead, aside);
                let side = self.cross_of(axis, middle);
                let (out, along, up) = (self.dot_of(from, middle), self.dot_of(from, side), self.dot_of(from, axis));
                let round = self.hypot_of(out, along);
                let round = self.of(BinOp::Sub, bend, round);
                let far = self.hypot_of(round, up);
                let solid = self.of(BinOp::Sub, far, radius);
                // Between its ends: within both half spaces, or where it turns more than half round in either.
                let whole = self.un_of(UnOp::Abs, angle);
                let half = self.of(BinOp::Mul, Float(0.5), whole);
                let [c, s] = self.turned(half);
                let back = self.un_of(UnOp::Neg, s);
                let (back, along) = (self.of(BinOp::Mul, back, out), self.of(BinOp::Mul, c, along));
                let ends = [self.of(BinOp::Add, back, along), self.of(BinOp::Sub, back, along)];
                let over = self.of(BinOp::Sub, half, Float(std::f64::consts::FRAC_PI_2));
                // For a short arc the two end planes almost coincide on the far side of the ring.
                // Inside both, out is nonnegative and -out is no larger than their maximum.
                let both = |me: &mut Self| {
                    let behind = me.un_of(UnOp::Neg, out);
                    me.all_of(BinOp::Max, &[behind, ends[0], ends[1]])
                };
                let between = match over {
                    Float(over) if over < 0. => both(self),
                    Float(_) => self.all_of(BinOp::Min, &ends),
                    Node(over) => {
                        let (both, either) = (both(self), self.all_of(BinOp::Min, &ends));
                        let (both, either) = (self.node(both), self.node(either));
                        Node(self.g.select(over, both, either))
                    }
                };
                return self.of(BinOp::Max, solid, between);
            }
        };
        self.of(BinOp::Sub, far, radius)
    }

    /// What `solid` has of an arc's tube, bounded. A shallow arc can have a kilometre-wide supporting circle: its tube is
    /// within the box of its chord, and its sagitta and the section's reach more. This keeps the viewer and the search for
    /// interference local even on long drapes.
    fn arc_within(&mut self, p: &Part, reach: Num, solid: Num) -> Num {
        let Way::Turn { radius, angle, .. } = p.way else { return solid };
        let (from, to) = (self.piece_start(p), self.piece_move(p, p.length));
        let to = self.each(BinOp::Add, from, to);
        let quarter = self.of(BinOp::Mul, Float(0.25), angle);
        let s = self.un_of(UnOp::Sin, quarter);
        let deep = self.all_of(BinOp::Mul, &[Float(2.), radius, s, s]);
        let pad = self.of(BinOp::Add, reach, deep);
        let (low, high) = (self.each(BinOp::Min, from, to), self.each(BinOp::Max, from, to));
        let (low, high) = (self.each(BinOp::Sub, low, [pad; 3]), self.each(BinOp::Add, high, [pad; 3]));
        let here = self.here();
        let sides = [self.each(BinOp::Sub, low, here), self.each(BinOp::Sub, here, high)].concat();
        let sides = self.all_of(BinOp::Max, &sides);
        self.of(BinOp::Max, solid, sides)
    }

    /// The whole wire: its pieces, cut square only at its two free ends.
    fn wire_solid(&mut self, e: &Sexp, parts: &[Part], radius: Num) -> R<Num> {
        let here = self.here();
        let mut solids = Vec::with_capacity(parts.len());
        for (i, p) in parts.iter().enumerate() {
            let mut solid = self.piece_solid(p, radius);
            let Way::Line(a, b) = p.way else {
                // Two arcs that meet share a disc of zeros inside the wire. Its ball, already inside it, keeps the field
                // negative across the joint. A line beside one already does this, and a free end is cut square.
                if i > 0 && matches!(parts[i - 1].way, Way::Turn { .. }) {
                    let start = self.piece_start(p);
                    let off = self.each(BinOp::Sub, here, start);
                    let off = self.norm_of(off);
                    let ball = self.of(BinOp::Sub, off, radius);
                    solid = self.of(BinOp::Min, solid, ball);
                }
                solids.push(self.arc_within(p, radius, solid));
                continue;
            };
            let tangent = self.piece_tangent(e, p, Float(0.))?;
            let mut cuts = vec![solid];
            for (_, from, to) in [(i == 0, a, here), (i + 1 == parts.len(), here, b)].into_iter().filter(|end| end.0) {
                let past = self.each(BinOp::Sub, from, to);
                cuts.push(self.dot_of(past, tangent));
            }
            solids.push(self.all_of(BinOp::Max, &cuts));
        }
        Ok(self.all_of(BinOp::Min, &solids))
    }

    /// (path-piece WORD ...), what std's path and cable words are made of.
    pub(crate) fn route_piece(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let args = args.iter().map(|a| self.eval(a, env)).collect::<R<Vec<_>>>()?;
        let [Value::Str(word), of, rest @ ..] = args.as_slice() else { return Err(self.err(e, "usage: (path-piece WORD PIECES ...)")) };
        let mut rest =
            rest.iter().map(|v| if let Value::Field(n, _) = v { Ok(self.num(*n)) } else { Err(self.err(e, "a path's pieces are read at a number")) }).collect::<R<Vec<_>>>()?;
        rest.resize(2, Float(0.));
        let point = |me: &mut Self, p: Point| Value::list(p.map(|n| Value::Field(me.node(n), None)).to_vec());
        if let "wire" | "joints" = word.as_str() {
            let Value::Vec(pieces) = of else { return Err(self.err(e, "a path is a list of its pieces")) };
            let parts = pieces.iter().map(|p| self.part(e, p)).collect::<R<Vec<_>>>()?;
            if parts.is_empty() {
                return Err(self.err(e, "a path has a piece"));
            }
            if word == "wire" {
                let solid = self.wire_solid(e, &parts, rest[0])?;
                return Ok(Value::Field(self.node(solid), None));
            }
            return self.path_joints(e, &parts, matches!(rest[0], Float(1.)));
        }
        let p = self.part(e, of)?;
        Ok(match word.as_str() {
            "start" => {
                let at = self.piece_start(&p);
                point(self, at)
            }
            "move" => {
                let by = self.piece_move(&p, rest[0]);
                point(self, by)
            }
            "tangent" => {
                let way = self.piece_tangent(e, &p, rest[0])?;
                point(self, way)
            }
            "solid" | "within" => {
                let solid = if word == "solid" { self.piece_solid(&p, rest[0]) } else { self.arc_within(&p, rest[0], rest[1]) };
                Value::Field(self.node(solid), None)
            }
            _ => return Err(self.err(e, format!("path-piece has no word {word}"))),
        })
    }

    /// (vec APART ASKEW STARTS LENGTH): how far any piece ends from where the next starts, in place and in direction (a
    /// loop's last from its first), how far along each starts, and how long all are.
    fn path_joints(&mut self, e: &Sexp, parts: &[Part], closed: bool) -> R<Value> {
        let mut gaps = [vec![Float(0.)], vec![Float(0.)]];
        for (i, p) in parts.iter().enumerate().take(parts.len() - usize::from(!closed)) {
            let q = &parts[(i + 1) % parts.len()];
            let (from, by, to) = (self.piece_start(p), self.piece_move(p, p.length), self.piece_start(q));
            let end = self.each(BinOp::Add, from, by);
            let (out, into) = (self.piece_tangent(e, p, p.length)?, self.piece_tangent(e, q, Float(0.))?);
            for (gaps, [a, b]) in gaps.iter_mut().zip([[end, to], [out, into]]) {
                let apart = self.each(BinOp::Sub, a, b);
                gaps.push(self.norm_of(apart));
            }
        }
        let [apart, askew] = gaps.map(|g| self.all_of(BinOp::Max, &g));
        let mut starts = vec![Float(0.)];
        for p in &parts[..parts.len() - 1] {
            starts.push(self.of(BinOp::Add, starts[starts.len() - 1], p.length));
        }
        let whole = self.all_of(BinOp::Add, &parts.iter().map(|p| p.length).collect::<Vec<_>>());
        let mut one = |n: Num| Value::Field(self.node(n), None);
        let starts = Value::list(starts.into_iter().map(&mut one).collect());
        Ok(Value::list(vec![one(apart), one(askew), starts, one(whole)]))
    }
}
