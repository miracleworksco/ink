//! What a shape takes in that moves, and so what it can jump by. The shape is where its field is at most 0, so a field
//! that goes on may still be a shape that comes and goes: `(max A n)` is A while the number n is at most 0, and nothing
//! after. It does so only where the field stands level at 0 over a region at once. Those levels are followed here through
//! what the field is made of. (Two things of x, y and z added or taken from each other stand level where a branch of the
//! one undoes a branch of the other, as in `(- x (clamp x -5 5))`; those with more branches than are followed are held not
//! to.)
use super::*;

#[derive(Default)]
pub(super) struct Taken {
    /// The numbers it takes in, and those that must be continuous without slack because a step can be scaled up.
    pub numbers: Vec<u32>,
    pub fine: Vec<u32>,
    /// Numbers read only where a coordinate stands level, with the shape as it is read there.
    pub readings: Vec<(u32, Vec<u32>)>,
    /// Count nested readings too. A chain of warps can multiply the choices at each level.
    asked: usize,
    /// On which side of 0 each level that moves is: where one changes, the shape comes or goes.
    pub levels: Vec<u32>,
    /// Why the shape cannot be shown to go on whatever its numbers do.
    pub why: Option<String>,
}

/// The levels a field may stand at over a region. `any`: every whole number too, with whatever moves added to it.
#[derive(Clone, Default)]
struct Levels {
    at: Vec<u32>,
    any: Option<bool>,
}

/// The most levels of one field that are followed.
const LEVELS: usize = 16;
/// The most branches followed of what a sum is made of.
const BRANCHES: usize = 64;
/// The most switches on where a point is that are held against each other.
const SETTLED: usize = 32;
/// A coordinate read at under this much of its length sweeps a part a thousand times faster than what turns or scales it.
const FLATTEST: f64 = 1e-3;
/// How far from a whole number of its periods a loop may be long, of a period.
const ROUND_OFF: f64 = 0.01;
/// Pieces of the span a number is bounded over to show it is never 0.
const NEVER_PIECES: usize = 256;

struct Taking<'a> {
    v: &'a mut ModelView,
    follow: &'a [u32],
    over: &'a Ctx,
    solid: bool,
    /// Nodes whose values matter beyond which side of 0 they are on, or which are in another frame.
    fields: std::collections::HashSet<u32>,
    open: &'a [u32],
    levels: std::collections::HashMap<u32, Levels>,
    /// The factors of x, y and z in what is made of them by sums and numbers alone.
    lines: std::collections::HashMap<u32, [u32; 3]>,
    /// The offset and squared slope of lines that may stand level at some moment.
    flat: std::collections::HashMap<u32, (u32, u32)>,
    branched: std::collections::HashMap<u32, Vec<u32>>,
    numbers: Vec<u32>,
    out: &'a mut Taken,
}

/// `solid`: whether it is asked where the shape is, not what its field is.
pub(super) fn taken(v: &mut ModelView, root: u32, over: &Ctx, solid: bool) -> Taken {
    let follow = followed(v);
    let mut out = Taken::default();
    let mut of = Taking::new(v, &follow, over, solid, &[], &mut out);
    if of.moving(root) {
        let root = if of.number(root) { root } else { of.settled(root) };
        of.ask(root);
    }
    out.numbers = of.numbers;
    out.readings.sort_unstable();
    out.readings.dedup();
    for numbers in [&mut out.numbers, &mut out.fine, &mut out.levels] {
        numbers.sort_unstable();
        numbers.dedup();
    }
    out
}

impl<'a> Taking<'a> {
    fn new(v: &'a mut ModelView, follow: &'a [u32], over: &'a Ctx, solid: bool, open: &'a [u32], out: &'a mut Taken) -> Self {
        Self {
            v,
            follow,
            over,
            solid,
            open,
            out,
            fields: Default::default(),
            levels: Default::default(),
            lines: Default::default(),
            flat: Default::default(),
            branched: Default::default(),
            numbers: Vec::new(),
        }
    }

    fn ask(&mut self, root: u32) -> Levels {
        if self.number(root) {
            if self.moving(root) {
                self.numbers.push(root);
            }
            return Levels { at: vec![root], any: None };
        }
        let (all, given) = self.made_of(root);
        // A switch in a section can leave its solid unchanged and still move a field that adds it to a distance.
        // Follow each such use down to the warps. Their inputs are in another frame, too.
        if self.solid && self.open.is_empty() && all.iter().any(|n| self.v.doc.warps.contains_key(n)) {
            for &n in all.iter().rev() {
                if !self.fields.contains(&n) && self.warp(n).is_none() && !self.v.doc.drawn.contains_key(&n) {
                    match self.v.doc.g.nodes[n as usize] {
                        Node::Tag(..) | Node::Real(_) | Node::Lipschitz(..) | Node::Bin(BinOp::Min | BinOp::Max | BinOp::Emax, ..) => continue,
                        Node::Select(c, ..) => {
                            self.fields.insert(c);
                            continue;
                        }
                        _ => {}
                    }
                }
                self.fields.extend(self.parts(n));
            }
        }
        // A sum of x, y and z that something else reads: of its parts nothing is asked, one of a turn's is 0 as it goes.
        let mut read = vec![root];
        for &n in &all {
            self.line(n);
            if !self.lines.contains_key(&n) {
                read.extend(self.parts(n));
            }
        }
        read.sort_unstable();
        read.dedup();
        for &n in &all {
            if self.moving(n) {
                self.take(n, self.solid && read.binary_search(&n).is_ok());
            }
            let levels = self.levels_of(n);
            self.levels.insert(n, levels);
        }
        // It is there at 0 as well: a level that leaves 0 either way is asked.
        if self.solid {
            for n in self.open.is_empty().then_some(root).into_iter().chain(given) {
                for e in self.moving_levels(n) {
                    let down = self.v.doc.g.neg(e);
                    let sides = [self.side(e), self.side(down)];
                    self.out.levels.extend(sides);
                }
            }
        }
        self.levels.remove(&root).expect("a spatial root")
    }

    // A level reading can be the same section already placed here or on another segment.
    // Follow the expression itself when its source section is already being read.
    fn warp(&self, n: u32) -> Option<(u32, [u32; 3])> {
        self.v.doc.warps.get(&n).filter(|(shape, _)| !self.open.contains(shape)).copied()
    }

    fn moving(&self, n: u32) -> bool {
        let g = &self.v.doc.g;
        g.depends_on_t(n) || !self.follow.is_empty() && g.depends_on(n, |x| matches!(x, Var::Param(k) if self.follow.contains(&k)))
    }

    fn number(&self, n: u32) -> bool {
        !self.v.doc.g.depends_on_spatial(n)
    }

    /// What `n` is made of: of a warped shape, the shape and the coordinates it is read at; of what std draws along a path,
    /// what it was given.
    fn parts(&self, n: u32) -> Vec<u32> {
        let doc = &self.v.doc;
        if let Some(drawn) = doc.drawn.get(&n) {
            return self.used(n, &drawn.given).unwrap_or_else(|| drawn.given.clone());
        }
        if let Some((shape, at)) = self.warp(n) {
            return [&[shape][..], &at].concat();
        }
        let (args, count) = doc.g.nodes[n as usize].children();
        let mut parts = args[..count].to_vec();
        if let Node::CornerReach(c, ..) = doc.g.nodes[n as usize] {
            let (a, b) = doc.g.corners[c as usize];
            parts.extend([a, b]);
        }
        parts
    }

    /// Those of `given` the field `n` reads, where all of it that moves comes to it by them: a wire's bows, say, and not the
    /// centres its path also has. None where something of what else was given may be in it, written another way.
    fn used(&self, n: u32, given: &[u32]) -> Option<Vec<u32>> {
        let g = &self.v.doc.g;
        let given: std::collections::HashSet<u32> = given.iter().copied().collect();
        let (mut used, mut seen, mut todo) = (Vec::new(), std::collections::HashSet::from([n]), vec![n]);
        while let Some(n) = todo.pop() {
            let (args, count) = g.nodes[n as usize].children();
            // t itself, or what follows it. (A corner's two sides are not among its children.)
            if count == 0 || matches!(g.nodes[n as usize], Node::CornerReach(..)) {
                return None;
            }
            for &a in args[..count].iter().filter(|&&a| self.moving(a)) {
                if seen.insert(a) {
                    if given.contains(&a) { &mut used } else { &mut todo }.push(a);
                }
            }
        }
        Some(used)
    }

    /// `root` with no switch in it on where a point is that the side of another it is on has settled: of
    /// `(select (- x 10) a (select (- x 5) b c))`, never b.
    fn settled(&mut self, root: u32) -> u32 {
        let (mut on, mut whole): (Vec<(u32, [f64; 3], f64)>, Vec<u32>) = Default::default();
        for n in self.v.doc.g.reachable(&[root]) {
            if self.v.doc.drawn.contains_key(&n) || self.warp(n).is_some() {
                whole.push(n);
            }
            let Node::Select(c, ..) = self.v.doc.g.nodes[n as usize] else { continue };
            let Some(line) = self.lined(c).filter(|_| !self.number(c)) else { continue };
            let zero = self.v.doc.g.constant(0.0);
            let at = self.v.doc.g.subst(c, &[(Var::X, zero), (Var::Y, zero), (Var::Z, zero)]);
            if let ([Some(x), Some(y), Some(z)], Some(at)) = (line.map(|k| self.v.doc.g.as_const(k)), self.v.doc.g.as_const(at)) {
                on.push((n, [x, y, z], at));
            }
        }
        // (What is known of a shape read at other coordinates, or drawn along a path, is of it as it is.)
        if !(2..=SETTLED).contains(&on.len()) || self.v.doc.g.reachable(&whole).iter().any(|n| on.iter().any(|s| s.0 == *n)) {
            return root;
        }
        let mut map = std::collections::HashMap::new();
        for (k, &(n, line, at)) in on.iter().enumerate() {
            let Node::Select(c, a, b) = self.v.doc.g.nodes[n as usize] else { continue };
            // Under it, what is lower still is under 0 too; not under it, what is higher.
            let mut side = |side: u32, under: bool| {
                let mut held = map.clone();
                for &(m, other, there) in &on[..k] {
                    let Node::Select(_, a, b) = self.v.doc.g.nodes[m as usize] else { continue };
                    let by = if under { at - there } else { there - at };
                    if other == line && by > 1e-9 * (1.0 + at.abs()) {
                        let to = if under { a } else { b };
                        held.insert(m, self.v.doc.g.replace(to, &map));
                    }
                }
                self.v.doc.g.replace(side, &held)
            };
            let (a, b) = (side(a, true), side(b, false));
            let to = self.v.doc.g.select(c, a, b);
            map.insert(n, to);
        }
        self.v.doc.g.replace(root, &map)
    }

    /// Every node of x, y or z that `root` is made of, each after its parts, and the shapes given to what std draws.
    fn made_of(&mut self, root: u32) -> (Vec<u32>, Vec<u32>) {
        let (mut all, mut given, mut seen) = (Vec::new(), Vec::new(), std::collections::HashSet::new());
        let mut todo = vec![(root, false)];
        while let Some((n, done)) = todo.pop() {
            if done {
                all.push(n);
                continue;
            }
            if self.number(n) || !seen.insert(n) {
                continue;
            }
            let parts = self.parts(n);
            if let Some(drawn) = self.v.doc.drawn.get(&n) {
                given.extend(drawn.shape.iter().copied().filter(|&p| !self.number(p)));
            }
            todo.push((n, true));
            todo.extend(parts.into_iter().map(|p| (p, false)));
        }
        (all, given)
    }

    fn refuse(&mut self, why: &str) {
        self.out.why.get_or_insert_with(|| why.into());
    }

    fn line(&mut self, n: u32) {
        if self.v.doc.drawn.contains_key(&n) || self.warp(n).is_some() {
            return;
        }
        let zero = self.v.doc.g.constant(0.0);
        let of = |me: &Self, a: u32| if me.number(a) { Some([zero; 3]) } else { me.lines.get(&a).copied() };
        let line = match self.v.doc.g.nodes[n as usize] {
            Node::Var(x) => x.axis().map(|k| {
                let one = self.v.doc.g.constant(1.0);
                std::array::from_fn(|i| if i == k { one } else { zero })
            }),
            Node::Tag(_, a) | Node::Real(a) => of(self, a),
            Node::Un(UnOp::Neg, a) => of(self, a).map(|a| a.map(|a| self.v.doc.g.neg(a))),
            Node::Bin(op @ (BinOp::Add | BinOp::Sub), a, b) => of(self, a).zip(of(self, b)).map(|(a, b)| std::array::from_fn(|i| self.v.doc.g.bin(op, a[i], b[i]))),
            Node::Bin(BinOp::Mul, a, b) if self.number(a) || self.number(b) => {
                let (k, s) = if self.number(a) { (a, b) } else { (b, a) };
                of(self, s).map(|s| s.map(|s| self.v.doc.g.mul(s, k)))
            }
            Node::Bin(BinOp::Div, a, b) if self.number(b) => of(self, a).map(|a| a.map(|a| self.v.doc.g.bin(BinOp::Div, a, b))),
            _ => None,
        };
        if let Some(line) = line {
            self.lines.insert(n, line);
        }
    }

    /// The squared length of a coordinate's slope when it could magnify rounding into a jump.
    fn shallow(&mut self, n: u32) -> Option<u32> {
        let &line = self.lines.get(&n)?;
        let g = &mut self.v.doc.g;
        if line.iter().any(|&k| g.as_const(k).is_some_and(|k| k.abs() > FLATTEST)) {
            return None;
        }
        let squares = line.map(|k| g.un(UnOp::Square, k));
        let sum = squares.into_iter().reduce(|a, b| g.add(a, b)).expect("three");
        (!self.never_under(sum, FLATTEST * FLATTEST, self.over) && !self.about_one(sum, self.over)).then_some(sum)
    }

    /// What is asked of the node itself, given what is asked of all it is made of.
    fn take(&mut self, n: u32, read: bool) {
        let over = self.over;
        let numbers: Vec<u32> = self.parts(n).into_iter().filter(|&a| self.number(a) && self.moving(a)).collect();
        self.numbers.extend(&numbers);
        if let Some(row) = self.v.doc.drawn.get(&n).and_then(|d| d.row) {
            self.row(row, over);
        }
        if self.v.doc.drawn.contains_key(&n) || self.warp(n).is_some() {
            return;
        }
        if let Some(&line) = self.lines.get(&n) {
            if read && let Some(sum) = self.shallow(n) {
                // The offset can be buried in a sum or a product. Ask the whole line as read here.
                let g = &mut self.v.doc.g;
                let zero = g.constant(0.0);
                let rest = g.subst(n, &[(Var::X, zero), (Var::Y, zero), (Var::Z, zero)]);
                self.out.fine.extend(&numbers);
                for k in line.into_iter().chain([rest]) {
                    if self.moving(k) {
                        self.out.fine.push(k);
                    }
                }
                // A shallow slope amplifies steps, but only a zero slope makes a whole region level.
                if !self.never_under(sum, 0.0, over) {
                    self.flat.insert(n, (rest, sum));
                }
            }
            return;
        }
        match self.v.doc.g.nodes[n as usize] {
            Node::Select(c, ..) | Node::Bin(BinOp::Atan2, c, _) => {
                // A switch on a number is one the shape is asked either side of; one of space too, everywhere at once.
                let on_number = self.number(c);
                for e in self.moving_levels(c) {
                    let side = self.side(e);
                    if on_number { self.numbers.push(side) } else { self.out.levels.push(side) }
                }
            }
            Node::Un(UnOp::Floor, a) => {
                for e in self.moving_levels(a) {
                    let step = self.v.doc.g.un(UnOp::Floor, e);
                    self.out.levels.push(step);
                }
            }
            Node::Bin(BinOp::Div, _, k) if numbers.contains(&k) => {
                let square = self.v.doc.g.un(UnOp::Square, k);
                if !self.never_under(square, f64::MIN_POSITIVE, over) {
                    self.refuse("its field is divided by what passes 0");
                }
            }
            _ => {}
        }
    }

    /// Of a row that runs on: the whole periods taken off how far it is are no move of it (`same_a_step_on` its wrap), and
    /// round a closed path it is one row only where that is a whole number of them.
    fn row(&mut self, row: crate::model::Row, over: &Ctx) {
        if !self.moving(row.phase) && !self.moving(row.period) {
            return;
        }
        let run = self.run(row.phase, row.period);
        if run != row.phase {
            self.numbers.retain(|&n| n != row.phase);
            self.numbers.push(run);
        }
        let Some(round) = row.round else { return };
        // Within a hundredth of a period of whole, it is what a drive's closure is claimed to; past that a tooth shows.
        let g = &mut self.v.doc.g;
        let half = g.constant(0.5);
        let near = g.add(round, half);
        let near = g.un(UnOp::Floor, near);
        let off = g.sub(round, near);
        let off = g.un(UnOp::Abs, off);
        let most = g.constant(ROUND_OFF);
        let room = g.sub(most, off);
        if !self.never_under(room, 0.0, over) {
            self.refuse("the row it draws round a loop does not come round to itself: the loop is no whole number of its pitches");
        }
    }

    /// How far on `phase` is, but for whole periods, without the ones it takes off itself. Written two ways, one wrapped and
    /// one not, it is the same run in both.
    fn run(&mut self, phase: u32, period: u32) -> u32 {
        if let Node::Select(_, a, b) = self.v.doc.g.nodes[phase as usize] {
            let a = self.run(a, period);
            return if a == self.run(b, period) { a } else { phase };
        }
        let g = &mut self.v.doc.g;
        let turns = g.bin(BinOp::Div, phase, period);
        let turns = g.un(UnOp::Floor, turns);
        let whole = g.mul(period, turns);
        let wrapped = g.sub(phase, whole);
        less_whole_steps(self.v, &[wrapped], phase).unwrap_or(phase)
    }

    /// Which side of 0 `level` is on, as a select on it goes: 0 under it, 1 not.
    fn side(&mut self, level: u32) -> u32 {
        let g = &mut self.v.doc.g;
        let (zero, one) = (g.constant(0.0), g.constant(1.0));
        g.select(level, zero, one)
    }

    fn moving_levels(&mut self, n: u32) -> Vec<u32> {
        if self.number(n) {
            return if self.moving(n) { vec![n] } else { Vec::new() };
        }
        let levels = self.levels.get(&n).cloned().unwrap_or_default();
        if levels.any == Some(true) {
            self.refuse("it may come and go at more levels of its field than are followed");
        }
        levels.at.into_iter().filter(|&e| self.moving(e)).collect()
    }

    fn levels_of(&mut self, n: u32) -> Levels {
        if let Some(&(rest, sum)) = self.flat.get(&n) {
            // Level where its factors are all 0, at what else is in it: `sum` says when, being 0 as they are. From either side,
            // or one that comes to 0 and goes back would be on one side of it throughout.
            let g = &mut self.v.doc.g;
            return Levels { at: vec![g.add(rest, sum), g.sub(rest, sum)], any: None };
        }
        if self.lines.contains_key(&n) || self.v.doc.drawn.contains_key(&n) {
            return Levels::default();
        }
        if let Some((shape, at)) = self.warp(n) {
            return if self.number(shape) { Levels { at: vec![shape], any: None } } else { self.levels_warped(n, shape, at) };
        }
        let node = self.v.doc.g.nodes[n as usize];
        let of = |me: &Self, a: u32| if me.number(a) { Levels { at: vec![a], any: None } } else { me.levels.get(&a).cloned().unwrap_or_default() };
        let level = |l: &Levels| !l.at.is_empty() || l.any.is_some();
        let any = |a: &Levels, b: &Levels| a.any.max(b.any);
        let out = match node {
            Node::Tag(_, a) | Node::Real(a) | Node::Lipschitz(a, ..) | Node::Read(_, _, a, _) => of(self, a),
            Node::Un(UnOp::Floor, a) => Levels { at: Vec::new(), any: Some(of(self, a).any == Some(true)) },
            Node::Un(op, a) => {
                let a = of(self, a);
                Levels { at: a.at.iter().map(|&e| self.v.doc.g.un(op, e)).collect(), any: a.any }
            }
            Node::Select(_, a, b) | Node::Bin(BinOp::Min | BinOp::Max | BinOp::Emax, a, b) => {
                let (a, b) = (of(self, a), of(self, b));
                Levels { any: any(&a, &b), at: [a.at, b.at].concat() }
            }
            Node::Bin(op, a, b) => {
                let (la, lb) = (of(self, a), of(self, b));
                let product = matches!(op, BinOp::Mul | BinOp::Div);
                // Nothing times anything is level at 0: a moving factor says when, being 0 as that is.
                let nothing: Vec<u32> = match op {
                    BinOp::Mul => [a, b].into_iter().filter(|&n| self.number(n) && self.moving(n)).collect(),
                    BinOp::Div => [a].into_iter().filter(|&n| self.number(n) && self.moving(n)).collect(),
                    // An angle is level at 0, or half a turn, where its first number is 0.
                    BinOp::Atan2 => la.at.iter().copied().filter(|&n| self.moving(n)).collect(),
                    _ => Vec::new(),
                };
                let mut of = if level(&la) && level(&lb) {
                    let moves = [&la, &lb].into_iter().any(|l| l.at.iter().any(|&e| self.moving(e)));
                    let pairs: Vec<(u32, u32)> = la.at.iter().flat_map(|&x| lb.at.iter().map(move |&y| (x, y))).collect();
                    let at = pairs.into_iter().map(|(x, y)| self.v.doc.g.bin(op, x, y)).collect();
                    Levels { at, any: any(&la, &lb).map(|m| m || moves) }
                } else if product && !self.number(a) && !self.number(b) {
                    Levels { any: any(&la, &lb), at: [la.at, lb.at].concat() }
                } else {
                    Levels::default()
                };
                of.at.extend(nothing);
                if matches!(op, BinOp::Add | BinOp::Sub) && !self.number(a) && !self.number(b) {
                    of.at.extend(self.apart(op, a, b));
                }
                of
            }
            // A slope is level wherever what it is of is even.
            Node::Deriv(..) => Levels { at: Vec::new(), any: Some(self.moving(n)) },
            _ => Levels::default(),
        };
        self.at_most(out)
    }

    /// The levels of `shape` read at the coordinates `at`: its own, and those it stands at where some of these stand level.
    fn levels_warped(&mut self, n: u32, shape: u32, at: [u32; 3]) -> Levels {
        let mut out = self.levels.get(&shape).cloned().unwrap_or_default();
        let held = at.map(|a| if self.number(a) { Levels { at: vec![a], any: None } } else { self.levels.get(&a).cloned().unwrap_or_default() });
        let mut ways: Vec<Vec<(Var, u32)>> = vec![Vec::new()];
        for (x, h) in [Var::X, Var::Y, Var::Z].into_iter().zip(&held) {
            if h.any.is_none() && h.at.is_empty() || !self.v.doc.g.depends_on(shape, |v| v == x) {
                continue;
            }
            // Combine branches before limiting the distinct levels of the result, as for a sum.
            // A jump may occur only in a combination at the end, so never check just a prefix.
            if h.any.is_some() || ways.len() * (1 + h.at.len()) > BRANCHES {
                let moving = self.moving(n);
                if moving {
                    self.refuse("its coordinates stand at more combinations of levels than are followed");
                }
                return Levels { at: Vec::new(), any: Some(moving) };
            }
            let more: Vec<_> = ways.iter().flat_map(|way| h.at.iter().map(move |&e| [&way[..], &[(x, e)]].concat())).collect();
            ways.extend(more);
        }
        // Even without a plateau, a small scale can turn rounding in a section into a large jump here.
        let contracted = self.moving(shape) && at.iter().any(|&a| self.shallow(a).is_some());
        let open = [self.open, &[shape]].concat();
        for way in ways.into_iter().filter(|way| contracted || !way.is_empty()) {
            if self.out.asked >= STEPS_ASKED || open.len() > LEVELS || self.out.why.is_some() {
                self.refuse("its nested coordinates stand at more combinations of levels than are followed");
                break;
            }
            self.out.asked += 1;
            let there = self.v.doc.g.subst(shape, &way);
            let here = self.v.doc.g.subst(there, &[(Var::X, at[0]), (Var::Y, at[1]), (Var::Z, at[2])]);
            // A fresh traversal: the same nodes may now be read in a different role, e.g. as the whole
            // condition of a switch instead of one term of a sum.
            let mut read = Taking::new(self.v, self.follow, self.over, self.solid, &open, self.out);
            let levels = read.ask(here);
            out.at.extend(levels.at);
            out.any = out.any.max(levels.any);
            let mut numbers = read.numbers;
            if numbers.is_empty() {
                continue;
            }
            numbers.sort_unstable();
            numbers.dedup();
            if !contracted && self.solid && self.open.is_empty() && !self.fields.contains(&n) {
                // Check this reading on its own, in the body's coordinates. Another use of the same switch
                // elsewhere, or a second face jumping at the same instant, must not stand in for it.
                self.out.readings.push((here, numbers));
            } else {
                // The whole field must repeat, not just the solid it draws. A half-turn of a centred
                // rectangle does so even inside another warp. Only use steps actually read here.
                // A contraction magnifies even a step outside a line, e.g. in a circle's radius.
                let uses = self.v.doc.g.reachable(&[here]);
                let check = if contracted { &mut self.out.fine } else { &mut self.out.levels };
                for k in numbers {
                    let run = if uses.contains(&k) { less_whole_steps(self.v, &[here], k).unwrap_or(k) } else { k };
                    check.push(run);
                }
            }
        }
        self.at_most(out)
    }

    /// `levels` with no more than are followed.
    fn at_most(&self, mut levels: Levels) -> Levels {
        levels.at.sort_unstable();
        levels.at.dedup();
        if levels.at.len() > LEVELS {
            let moving = levels.at.iter().any(|&e| self.moving(e));
            levels.any = levels.any.max(Some(moving));
            levels.at.truncate(LEVELS);
        }
        levels
    }

    /// The numbers `a` and `b` come to together where each is one of its branches.
    fn apart(&mut self, op: BinOp, a: u32, b: u32) -> Vec<u32> {
        let (a, b) = (self.branches(a), self.branches(b));
        let mut out = Vec::new();
        for (x, y) in a.iter().flat_map(|&x| b.iter().map(move |&y| (x, y))) {
            if self.number(x) && self.number(y) {
                continue;
            }
            let n = self.v.doc.g.bin(op, x, y);
            if self.number(n) {
                out.push(n);
            } else if let (Some(x), Some(y)) = (self.lined(x), self.lined(y))
                && (0..3).all(|k| {
                    let k = self.v.doc.g.bin(op, x[k], y[k]);
                    self.v.doc.g.as_const(k) == Some(0.0)
                })
            {
                let zero = self.v.doc.g.constant(0.0);
                out.push(self.v.doc.g.subst(n, &[(Var::X, zero), (Var::Y, zero), (Var::Z, zero)]));
            }
        }
        out
    }

    /// `lines` of a node that may be new.
    fn lined(&mut self, n: u32) -> Option<[u32; 3]> {
        if self.number(n) {
            return Some([self.v.doc.g.constant(0.0); 3]);
        }
        // (What is read at other coordinates may be one of those itself.)
        if !self.lines.contains_key(&n)
            && self.warp(n).is_none()
            && matches!(self.v.doc.g.nodes[n as usize], Node::Tag(..) | Node::Real(_) | Node::Un(UnOp::Neg, _) | Node::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, ..))
        {
            for p in self.parts(n) {
                self.lined(p);
            }
        }
        self.line(n);
        self.lines.get(&n).copied()
    }

    /// What `n` is, one or another of: by its mins, maxes, selects and absolutes, and the levels it stands at. Itself alone
    /// where they are more than are followed.
    fn branches(&mut self, n: u32) -> Vec<u32> {
        if self.number(n) || self.lines.contains_key(&n) || self.v.doc.drawn.contains_key(&n) {
            return vec![n];
        }
        if let Some(b) = self.branched.get(&n) {
            return b.clone();
        }
        let mut out = match self.v.doc.g.nodes[n as usize] {
            Node::Tag(_, a) | Node::Real(a) | Node::Lipschitz(a, ..) => self.branches(a),
            Node::Bin(BinOp::Min | BinOp::Max | BinOp::Emax, a, b) | Node::Select(_, a, b) => [self.branches(a), self.branches(b)].concat(),
            Node::Un(op @ (UnOp::Abs | UnOp::Neg), a) => {
                let a = self.branches(a);
                let down: Vec<u32> = a.iter().map(|&a| self.v.doc.g.neg(a)).collect();
                if op == UnOp::Abs { [a, down].concat() } else { down }
            }
            Node::Bin(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div), a, b)
                if matches!(op, BinOp::Add | BinOp::Sub) || self.number(b) || op == BinOp::Mul && self.number(a) =>
            {
                let (a, b) = (self.branches(a), self.branches(b));
                match a.len() * b.len() <= BRANCHES {
                    true => a.iter().flat_map(|&x| b.iter().map(move |&y| (x, y))).map(|(x, y)| self.v.doc.g.bin(op, x, y)).collect(),
                    false => vec![n],
                }
            }
            _ => [&[n][..], self.levels.get(&n).map_or(&[], |l| &l.at)].concat(),
        };
        out.sort_unstable();
        out.dedup();
        if out.len() > BRANCHES {
            out = vec![n];
        }
        self.branched.insert(n, out.clone());
        out
    }

    /// Whether `squares`, of the factors a coordinate is read by, come to one but for rounding, as those of a turn do whatever
    /// its angles: with several of them ranged at once no bound of each factor alone says so.
    fn about_one(&self, squares: u32, over: &Ctx) -> bool {
        ink_kernel::rigid::nearly_constant(&self.v.doc.g, squares, over).is_some_and(|(value, off)| (value - 1.0).abs() + off < 0.5)
    }

    /// Whether `n` is shown over `least` all over the span, at every value of the settings.
    fn never_under(&self, n: u32, least: f64, over: &Ctx) -> bool {
        let tape = Tape::new(&self.v.doc.g, n);
        let Some(span) = over.t_span else { return false };
        let mut todo = vec![span];
        for _ in 0..NEVER_PIECES {
            let Some(s) = todo.pop() else { return true };
            let ctx = Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..over.clone() };
            if ink_core::eval::eval_interval_scope(&tape, &ctx, [interval::I::point(0.0); 3], None).lo > least {
                continue;
            }
            let m = ink_core::eval::span_mid(s);
            if !(s.0 < m && m < s.1) {
                return false;
            }
            todo.extend([(m, s.1), (s.0, m)]);
        }
        todo.is_empty()
    }
}
