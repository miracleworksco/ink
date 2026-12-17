use super::*;
use std::collections::BTreeMap;

/// The share of the accuracy that what is left of the other drives may take.
pub(super) const SMEAR: f64 = 1.0 / 1024.0;

pub(super) struct Writing<'a> {
    pub(super) r: &'a Reading,
    /// The combination's weights on the base atoms, its node, and its atom.
    pub(super) drive: Option<(Vec<(Atom, f64)>, u32, Atom)>,
    pub(super) done: HashMap<u32, Option<u32>>,
    /// Forms to write once the nodes their atoms stand for are written.
    pub(super) planned: HashMap<u32, Form>,
    pub(super) smear: f64,
    pub(super) limit: f64,
}

impl Writing<'_> {
    fn range(&self, a: Atom) -> I {
        match &self.drive {
            Some((weights, _, u)) if *u == a => weights.iter().fold(I::point(0.0), |s, &(b, w)| interval::add_o(s, interval::mul_o(I::point(w), self.r.atoms[b as usize].range))),
            _ => self.r.atoms[a as usize].range,
        }
    }

    /// The form with the first drive written through the combination, and what is
    /// left of the base atoms bounded over their ranges: counted, and refused past
    /// the limit. The combination's own coefficient is one number (the period
    /// reader takes it as a rational), what its bounds leave counted too.
    fn through(&self, f: &Form) -> Option<(Form, f64)> {
        let mut sub = Form::default();
        for (m, &c) in &f.0 {
            let mut term = Form::constant(I::point(1.0));
            let mut c = c;
            for &(a, k) in m {
                let by = match &self.drive {
                    Some((weights, _, u)) if weights[0].0 == a => {
                        // drive_0 = (U - sum of a_i drive_i) / a_0, the term's coefficient divided
                        // once: c / a_0 is 1 where they are the same number.
                        let over = I::point(weights[0].1);
                        let mut by = Form::atom(*u);
                        for &(b, w) in &weights[1..] {
                            by.term(vec![(b, 1)], -I::point(w));
                        }
                        if k == 1 {
                            c = interval::bin(BinOp::Div, c, over).0;
                            by
                        } else {
                            by.scaled(interval::bin(BinOp::Div, I::point(1.0), over).0)
                        }
                    }
                    _ => Form::atom(a),
                };
                for _ in 0..k {
                    term = term.times(&by)?;
                }
            }
            sub = sub.plus(&term.scaled(c), 1.0)?;
        }
        let (mut out, mut smear) = (Form::default(), 0.0);
        let u = self.drive.as_ref().map(|d| d.2);
        for (m, &c) in &sub.0 {
            let (base, rest): (Mono, Mono) = m.iter().partition(|&&(a, _)| self.r.atoms.get(a as usize).is_some_and(|i| i.base));
            let c = base.iter().fold(c, |c, &(a, k)| interval::mul_o(c, power(self.range(a), k)));
            let reach = |w: &Writing, c: I, of: &Mono| of.iter().fold(interval::mag(c), |s, &(a, k)| interval::mul_up(s, interval::mag(power(w.range(a), k))));
            if !base.is_empty() {
                smear = interval::add_up(smear, reach(self, c, &rest));
                out.term(rest, c);
            } else if c.lo != c.hi && rest.iter().any(|&(a, _)| Some(a) == u) {
                // (mid + e) U^k rest: e U^k is bounded over the combination's range. A
                // coefficient that may be 0 is all e: what cancelled, to a rounding.
                let mid = I::point(if c.lo <= 0.0 && 0.0 <= c.hi { 0.0 } else { c.mid() });
                let left = interval::sub_o(c, mid);
                let (drive, other): (Mono, Mono) = rest.iter().partition(|&&(a, _)| Some(a) == u);
                let folded = drive.iter().fold(left, |c, &(a, k)| interval::mul_o(c, power(self.range(a), k)));
                smear = interval::add_up(smear, reach(self, folded, &other));
                out.term(other, folded);
                out.term(rest, mid);
            } else {
                out.term(rest, c);
            }
            if !(interval::add_up(self.smear, smear) <= self.limit) {
                return None;
            }
        }
        Some((out, smear))
    }

    /// A form the period reader and the bounds take as it is: the combination alone
    /// in each term that reads it, to the first power, and no term of two things
    /// that vary across space (a sum of squares written out is no longer a length).
    fn plain(&self, f: &Form) -> bool {
        let u = self.drive.as_ref().map(|d| d.2);
        let spatial = |m: &Mono| m.iter().filter(|x| self.r.atoms.get(x.0 as usize).is_some_and(|i| !i.still)).map(|x| x.1 as u32).sum::<u32>();
        f.0.keys().all(|m| (!m.iter().any(|&(a, _)| Some(a) == u) || matches!(m[..], [(_, 1)])) && spatial(m) <= 1)
    }

    /// The node an atom of a written form stands for, to be written first.
    fn stands_for(&self, g: &ink_core::graph::Graph, a: Atom) -> Option<u32> {
        match self.r.atoms.get(a as usize)?.what {
            What::Node(n) => Some(n),
            What::Frac(n) => match g.nodes[n as usize] {
                Node::Un(UnOp::Floor, of) => Some(of),
                _ => unreachable!("a floor"),
            },
            _ => None,
        }
    }

    fn atom(&self, g: &mut ink_core::graph::Graph, a: Atom) -> Option<u32> {
        if let Some((_, node, u)) = &self.drive
            && *u == a
        {
            return Some(*node);
        }
        match self.r.atoms.get(a as usize)?.what {
            What::Axis(i) => Some(g.var([Var::X, Var::Y, Var::Z][i])),
            What::Node(n) => self.done[&n],
            What::Frac(_) => {
                let e = self.done[&self.stands_for(g, a).expect("a floor's part")]?;
                let whole = g.un(UnOp::Floor, e);
                Some(g.sub(e, whole))
            }
            What::Time => None,
        }
    }

    fn write(&self, g: &mut ink_core::graph::Graph, n: u32, f: &Form) -> Option<u32> {
        let mut terms: Vec<u32> = Vec::with_capacity(f.0.len());
        for (i, (m, &c)) in f.0.iter().enumerate() {
            if !finite(c) {
                return None;
            }
            let mut term = match c.lo == c.hi {
                true => g.constant(c.lo),
                false => g.within(c.lo, c.hi, c.mid().clamp(c.lo, c.hi), seed(("combined", n, i, c.lo.to_bits(), c.hi.to_bits()))),
            };
            for &(a, k) in m {
                let base = self.atom(g, a)?;
                let square = g.un(UnOp::Square, base);
                for _ in 0..k / 2 {
                    term = g.mul(term, square);
                }
                if k % 2 == 1 {
                    term = g.mul(term, base);
                }
            }
            terms.push(term);
        }
        Some(terms.into_iter().reduce(|a, b| g.add(a, b)).unwrap_or_else(|| g.constant(0.0)))
    }

    /// The node written again: itself where it reads no t, built again from its
    /// parts where they are written, else from its form; None where it reads t
    /// some way the combination does not carry.
    pub(super) fn node(&mut self, g: &mut ink_core::graph::Graph, root: u32) -> Option<u32> {
        let mut todo = vec![root];
        while let Some(&n) = todo.last() {
            if self.done.contains_key(&n) {
                todo.pop();
                continue;
            }
            if !self.r.reads_t.contains(&n) {
                self.done.insert(n, Some(n));
                todo.pop();
                continue;
            }
            let (form, kind) = &self.r.forms[&n];
            if let Some(f) = self.planned.get(&n) {
                let waiting: Vec<u32> = f.atoms().filter_map(|a| self.stands_for(g, a)).filter(|m| !self.done.contains_key(m)).collect();
                if !waiting.is_empty() {
                    todo.extend(waiting);
                    continue;
                }
                let out = self.write(g, n, f);
                self.done.insert(n, out);
                todo.pop();
                continue;
            }
            // A form that reads no t, or the combination plainly, is written as it is,
            // whatever its parts read: a root or a quotient read as the number it is, a
            // product of sums with what cancels gone.
            let read = match kind {
                Kind::Form => self.through(form).filter(|x| interval::add_up(self.smear, x.1) <= self.limit),
                _ => None,
            };
            // Some stay the kernel's own operations where their parts are written: degrees
            // turned to radians (its pi is exact), a floor and a remainder, and what reads
            // the fraction a floor takes off (bounded as it is built).
            let built = matches!(g.nodes[n as usize], Node::Un(UnOp::Rad | UnOp::Deg | UnOp::Floor, _))
                || self.r.remainders.contains(&n)
                || form.atoms().any(|a| matches!(self.r.atoms[a as usize].what, What::Frac(_)));
            if let Some((f, smear)) = read.as_ref().filter(|x| !self.r.moves(form) || self.plain(&x.0) && !built) {
                self.smear = interval::add_up(self.smear, *smear);
                self.planned.insert(n, f.clone());
                continue;
            }
            let parts: Vec<u32> = match kind {
                Kind::Same(a) => vec![*a],
                _ => {
                    let (c, k) = g.nodes[n as usize].children();
                    c[..k].to_vec()
                }
            };
            let waiting: Vec<u32> = parts.iter().copied().filter(|p| !self.done.contains_key(p)).collect();
            if !waiting.is_empty() {
                todo.extend(waiting);
                continue;
            }
            let built: Option<HashMap<u32, u32>> = parts.iter().map(|p| self.done[p].map(|w| (*p, w))).collect();
            let again = |g: &mut ink_core::graph::Graph, map: HashMap<u32, u32>| if map.iter().all(|(a, b)| a == b) { n } else { g.replace(n, &map) };
            let out = match (kind, built) {
                (Kind::Same(a), _) => self.done[a],
                (Kind::Form | Kind::Opaque, Some(map)) if !parts.is_empty() => Some(again(g, map)),
                (Kind::Form, _) => match read {
                    Some((f, smear)) => {
                        self.smear = interval::add_up(self.smear, smear);
                        self.planned.insert(n, f);
                        continue;
                    }
                    None => None,
                },
                (Kind::Opaque, _) => None,
            };
            self.done.insert(n, out);
            todo.pop();
        }
        self.done[&root]
    }
}

/// The combinations to try: the directions the forms read the base atoms along,
/// the commonest first, and among those as common the one a lower node reads:
/// the same ones in the same order however often it is asked.
pub(super) fn directions(r: &Reading, periodic: bool) -> Vec<Vec<(Atom, f64)>> {
    let mut seen: Vec<(Vec<(Atom, f64)>, usize)> = Vec::new();
    let mut nodes: Vec<u32> = r.forms.keys().copied().collect();
    nodes.sort_unstable();
    for n in nodes {
        let (f, kind) = &r.forms[&n];
        if *kind != Kind::Form {
            continue;
        }
        let mut by: BTreeMap<Mono, Vec<(Atom, f64)>> = BTreeMap::new();
        for (m, c) in &f.0 {
            let base: Vec<&(Atom, u8)> = m.iter().filter(|x| r.atoms[x.0 as usize].base).collect();
            if let [&(a, 1)] = base[..] {
                let rest: Mono = m.iter().copied().filter(|x| x.0 != a).collect();
                by.entry(rest).or_default().push((a, c.mid()));
            }
        }
        for (_, mut dir) in by {
            // What a rounding left of another drive is no part of the combination.
            let most = dir.iter().map(|x| x.1.abs()).fold(0.0, f64::max);
            dir.retain(|x| x.1.is_finite() && x.1.abs() > 1e-9 * most);
            if dir.iter().any(|x| matches!(r.atoms[x.0 as usize].what, What::Frac(_))) {
                continue;
            }
            dir.sort_by_key(|x| x.0);
            let Some(&(_, lead)) = dir.first() else { continue };
            let same = |o: &Vec<(Atom, f64)>| {
                o.len() == dir.len() && o.iter().zip(&dir).all(|(x, y)| x.0 == y.0 && (x.1 / o[0].1 - y.1 / lead).abs() <= 1e-9 * (1.0 + (y.1 / lead).abs()))
            };
            match seen.iter_mut().find(|s| same(&s.0)) {
                Some(s) => s.1 += 1,
                None => seen.push((dir, 1)),
            }
        }
    }
    // t alone is the claim as it stands, to a search over a period.
    seen.retain(|s| !periodic || !matches!(s.0[..], [(a, _)] if r.atoms[a as usize].what == What::Time));
    seen.sort_by_key(|s| std::cmp::Reverse(s.1));
    seen.into_iter().map(|s| s.0).take(8).collect()
}
