//! What a question reads, worked out before it is asked. A number nobody worked out is evaluated as 0 (docs/IR.md, Value
//! rules), which looks like any other: so whoever evaluates says first what it reads, and is given a pose where all of
//! that has a value, or the reason it has none.

use super::*;

impl Item {
    /// Its shape and where it stands: what any question about it reads.
    pub fn reads(&self) -> Vec<NodeId> {
        std::iter::once(self.shape).chain(self.at()).collect()
    }

    fn at(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.instance.iter().flat_map(|(_, xf)| xf.r.iter().flatten().chain(&xf.t).copied())
    }

    /// Where it stands alone.
    pub fn placement(&self) -> Vec<NodeId> {
        self.at().collect()
    }
}

/// `'root/b' is not available: REASON`.
pub fn not_available(who: &str, e: &InkError) -> InkError {
    InkError { message: format!("'{who}'{NOT_AVAILABLE}{}", e.message), ..e.clone() }
}

const NOT_AVAILABLE: &str = " is not available: ";

/// Is this error `not_available`'s, of one part or a line for each of several? Then nothing is wrong with the question,
/// and nothing was found: it could not be asked.
pub fn says_not_available(error: &str) -> bool {
    error.lines().all(|l| l.starts_with('\'') && l.contains(NOT_AVAILABLE)) && !error.is_empty()
}

/// The first few of these parts, for a line on a picture: each by the end of its path, or by the whole of it where two end alike.
pub fn a_few(paths: &[&str]) -> String {
    const MOST: usize = 4;
    let end = |p: &str| p.rsplit('/').next().unwrap_or_default().to_string();
    let one = |p: &&str| if paths.iter().filter(|q| end(q) == end(p)).count() > 1 { p.to_string() } else { end(p) };
    let named = paths.iter().take(MOST).map(one).collect::<Vec<_>>().join(", ");
    match paths.len().saturating_sub(MOST) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// The model's numbers at one moment, some of which may have been refused. They are read by saying what is read.
#[must_use]
pub struct Pose {
    pub(crate) ctx: Ctx,
    pub(crate) unsolved: Vec<(usize, InkError)>,
}

impl Pose {
    /// This pose, where every solve that always runs gave its values: one that failed leaves others that follow it wrong.
    pub fn solved(self) -> Result<Pose, InkError> {
        match self.unsolved.first() {
            Some((_, e)) => Err(e.clone()),
            None => Ok(self),
        }
    }

    /// The numbers, for one who reads `roots`; or why one of those has no value.
    pub fn reading(mut self, doc: &mut Doc, roots: &[NodeId]) -> Result<Ctx, InkError> {
        doc.settle(roots);
        match doc.work_out(&mut self.ctx, &mut self.unsolved, &[roots.to_vec()]).remove(0) {
            Some(e) => Err(e),
            None => Ok(self.ctx),
        }
    }

    /// The numbers, and of each of `asked` why it cannot be read there, if it cannot: at another moment, for one who has
    /// read the same before (`open`, `reading`).
    pub fn each(mut self, doc: &Doc, asked: &[Vec<NodeId>]) -> (Ctx, Vec<Option<InkError>>) {
        let why = doc.work_out(&mut self.ctx, &mut self.unsolved, asked);
        (self.ctx, why)
    }

    /// The numbers, for one who reads the shape, the place and the `attrs` of `items`: those that can be read, and the
    /// others, each with why not.
    pub fn open(mut self, doc: &mut Doc, items: Vec<Item>, attrs: impl Fn(&Item) -> Vec<NodeId>) -> (Ctx, Vec<Item>, Vec<(String, InkError)>) {
        let (open, refused) = doc.open(&mut self.ctx, &mut self.unsolved, items, attrs);
        (self.ctx, open, refused)
    }

    /// As in `open`, but keep every item in place. Each entry says why that item was refused, if it was.
    pub fn check_items(mut self, doc: &mut Doc, items: &[Item], attrs: impl Fn(&Item) -> Vec<NodeId>) -> (Ctx, Vec<Option<InkError>>) {
        let why = doc.check_items(&mut self.ctx, &mut self.unsolved, items, attrs);
        (self.ctx, why)
    }

    /// A view at this pose. It knows what was refused.
    pub fn view(self, doc: Doc) -> view::ModelView {
        let mut view = view::ModelView::new(doc, self.ctx);
        view.unsolved = self.unsolved;
        view
    }
}

impl Doc {
    /// The first of `hit` among the params `roots` read in `ctx`. The branch a `select` does not take there is not read.
    fn read_in<T: Copy>(&self, roots: &[NodeId], ctx: &Ctx, hit: impl Fn(usize) -> Option<T>) -> Option<T> {
        self.params_read(roots).into_iter().find_map(&hit)?;
        // Nodes come after what they read.
        let mut found: HashMap<NodeId, T> = HashMap::new();
        for n in self.g.reachable(roots) {
            let first = |of: &[NodeId]| of.iter().find_map(|c| found.get(c).copied());
            let hit = match self.g.nodes[n as usize] {
                crate::graph::Node::Var(Var::Param(k)) => hit(k as usize),
                crate::graph::Node::Select(c, a, b) if first(&[c]).is_none() && first(&[a, b]).is_some() && !self.g.depends_on_spatial(c) => {
                    first(&[if self.scalar(c, ctx) < 0.0 { a } else { b }])
                }
                node => {
                    let (of, len) = node.children();
                    first(&of[..len])
                }
            };
            if let Some(hit) = hit {
                found.insert(n, hit);
            }
        }
        roots.iter().find_map(|r| found.get(r).copied())
    }

    /// Whether `n` reads a param with no value in `ctx`: refused there, or never worked out.
    pub(crate) fn reads_none(&self, n: NodeId, ctx: &Ctx) -> bool {
        !self.solves.is_empty() && ctx.params.iter().any(|x| x.is_nan()) && self.read_in(&[n], ctx, |k| ctx.params.get(k).is_some_and(|x| x.is_nan()).then_some(())).is_some()
    }

    /// Why `roots` have no value in `ctx`, where that is a conditional estimate refused there.
    pub fn why_none(&self, roots: &[NodeId], ctx: &Ctx) -> Option<InkError> {
        let none = |s: &Solve| s.owns.iter().any(|&k| ctx.params.get(k).is_some_and(|x| x.is_nan())) && estimate::Estimate::of(&self.ext[s.ext]).is_some();
        let refused: HashMap<usize, usize> = self.solves.iter().enumerate().filter(|(_, s)| none(s)).flat_map(|(i, s)| s.owns.iter().map(move |&k| (k, i))).collect();
        if refused.is_empty() {
            return None;
        }
        let i = self.read_in(roots, ctx, |k| refused.get(&k).copied())?;
        let guard = estimate::Estimate::of(&self.ext[self.solves[i].ext])?;
        self.why_none(&[guard.root()], ctx).or_else(|| self.provide_one(i, &mut ctx.params.clone(), ctx.t).err().map(|why| self.solve_error(i, why)))
    }

    /// The refusal among `unsolved` that `roots` read in `ctx`.
    fn refused_in<'a>(&self, roots: &[NodeId], ctx: &Ctx, unsolved: &'a [(usize, InkError)]) -> Option<&'a InkError> {
        let refused: HashMap<usize, &InkError> = unsolved.iter().flat_map(|(i, e)| self.solves[*i].owns.iter().map(move |&k| (k, e))).collect();
        if refused.is_empty() { None } else { self.read_in(roots, ctx, |k| refused.get(&k).copied()) }
    }

    /// Account for sources a full measurement would read, without working out the densities.
    /// With only unconditional file reads, all those inputs are already in the model.
    pub fn settle_mass_sources(&mut self, roots: &[NodeId]) {
        if !self.published.is_empty() && self.may_read_other_files() {
            self.settle(roots);
        }
    }

    /// Finds what the published masses `roots` read are published for, which may be another load of the file.
    fn settle(&mut self, roots: &[NodeId]) {
        if self.solves.iter().all(|s| !s.on_demand) {
            return;
        }
        let under: Vec<usize> = self.solves_behind(roots).into_keys().collect();
        self.settle_masses(&under);
    }

    /// Works out in `ctx`, a pose with every param at one value, all that `asked` reads, upstream first, and says of each
    /// why it is refused, if it is. `unsolved` holds what was refused before, and then what is refused here too.
    fn work_out(&self, ctx: &mut Ctx, unsolved: &mut Vec<(usize, InkError)>, asked: &[Vec<NodeId>]) -> Vec<Option<InkError>> {
        let demand = self.solves.iter().any(|s| s.on_demand);
        if !demand && unsolved.is_empty() {
            return vec![None; asked.len()];
        }
        let mut all = asked.concat();
        all.sort_unstable();
        all.dedup();
        for (i, reads) in self.solves_behind(&all) {
            let (s, was) = (&self.solves[i], unsolved.iter().position(|(j, _)| *j == i));
            let inputs = match estimate::Estimate::of(&self.ext[s.ext]) {
                Some(guard) => vec![guard.root()],
                None => reads.iter().filter_map(|&k| self.g.var_node(Var::Param(k as u32))).collect(),
            };
            let refused = match self.refused_in(&inputs, ctx, unsolved).cloned() {
                None if s.on_demand => self.provide_one(i, &mut ctx.params, ctx.t).err().map(|why| self.solve_error(i, why)),
                None => continue,
                upstream => upstream,
            };
            was.map(|at| unsolved.remove(at));
            if let Some(e) = refused {
                s.owns.iter().filter(|_| s.on_demand).for_each(|&k| ctx.params[k] = f64::NAN);
                unsolved.push((i, e));
            }
        }
        let failed: Vec<usize> = unsolved.iter().map(|u| u.0).collect();
        let wild = demand && self.check_magnitudes(ctx, None, &failed, false, Some(&all)).is_err();
        asked
            .iter()
            .map(|roots| {
                let refused = self.refused_in(roots, ctx, unsolved).cloned();
                refused.or_else(|| wild.then(|| self.check_magnitudes(ctx, None, &failed, false, Some(roots)).err()).flatten())
            })
            .collect()
    }

    fn check_items(&mut self, ctx: &mut Ctx, unsolved: &mut Vec<(usize, InkError)>, items: &[Item], attrs: impl Fn(&Item) -> Vec<NodeId>) -> Vec<Option<InkError>> {
        let asked: Vec<Vec<NodeId>> = items.iter().map(|it| [it.reads(), attrs(it)].concat()).collect();
        self.settle(&asked.concat());
        self.work_out(ctx, unsolved, &asked)
    }

    fn open(&mut self, ctx: &mut Ctx, unsolved: &mut Vec<(usize, InkError)>, items: Vec<Item>, attrs: impl Fn(&Item) -> Vec<NodeId>) -> (Vec<Item>, Vec<(String, InkError)>) {
        let why = self.check_items(ctx, unsolved, &items, attrs);
        let (mut open, mut refused) = (Vec::with_capacity(items.len()), Vec::new());
        for (it, e) in items.into_iter().zip(why) {
            match e {
                None => open.push(it),
                Some(e) => refused.push((it.label, e)),
            }
        }
        (open, refused)
    }
}

impl view::ModelView {
    /// Those of `items` whose shape, place and `attrs` can be read at this view's pose. The others are kept in `refused`:
    /// the answer says why each is not available.
    pub fn available(&mut self, items: Vec<Item>, attrs: impl Fn(&Item) -> Vec<NodeId>) -> Vec<Item> {
        let (open, refused) = self.doc.open(&mut self.ctx, &mut self.unsolved, items, &attrs);
        self.refused.extend(refused);
        self.now_wanted(&open.iter().flat_map(|it| [it.reads(), attrs(it)].concat()).collect::<Vec<_>>());
        open
    }

    /// All of `items`, for what is one answer of them together: an error where any cannot be read.
    pub fn all_available(&mut self, items: Vec<Item>, attrs: impl Fn(&Item) -> Vec<NodeId>) -> Result<Vec<Item>, InkError> {
        let before = self.refused.len();
        let open = self.available(items, attrs);
        match self.refused.get(before) {
            Some((who, e)) => Err(not_available(who, e)),
            None => Ok(open),
        }
    }

    /// Works out what `roots` read at this view's pose, or why it is refused.
    pub fn read(&mut self, roots: &[NodeId]) -> Result<(), InkError> {
        self.doc.settle(roots);
        match self.doc.work_out(&mut self.ctx, &mut self.unsolved, &[roots.to_vec()]).remove(0) {
            Some(e) => Err(e),
            None => {
                self.now_wanted(roots);
                Ok(())
            }
        }
    }

    /// Why `roots` have no value, at this view's pose or at a moment of the file's motion (`Doc::why_none`).
    pub fn refused_over_motion(&self, roots: &[NodeId]) -> Option<InkError> {
        self.doc.why_none(roots, &self.ctx).or_else(|| self.doc.estimates_apply_over(roots, &self.ctx.params, self.doc.t_span?).err().map(InkError::msg))
    }

    /// Notes what has been worked out for `roots`, so that every later moment has it too. What was refused behind a branch
    /// not taken is not asked again.
    fn now_wanted(&mut self, roots: &[NodeId]) {
        if self.doc.for_weighing() || self.doc.solves.iter().all(|s| !s.on_demand) {
            return;
        }
        let failed = self.unsolved_solves();
        let behind = self.doc.solves_behind(roots).into_keys().filter(|i| self.doc.solves[*i].on_demand && !failed.contains(i));
        let owned: Vec<usize> = behind.flat_map(|i| self.doc.solves[i].owns.clone()).collect();
        self.doc.wanted.extend(owned);
    }
}
