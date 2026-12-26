use super::*;
use ink_core::interval::I;
use ink_kernel::ranged::{Cmp, Comparison, ProofOptions, Status, value_span};

#[derive(Clone, Copy, Debug)]
pub struct Magnitude {
    pub name: &'static str,
    pub range: (f64, f64),
    pub strict: bool,
    pub zero: bool,
    pub why: fn(f64) -> String,
}

impl Magnitude {
    pub(super) fn covers(self, v: I) -> bool {
        let (lo, hi) = self.range;
        (self.zero && v == I::point(0.0)) || if self.strict { lo < v.lo && v.hi < hi } else { lo <= v.lo && v.hi <= hi }
    }

    pub(super) fn expected(self) -> String {
        let (a, b) = self.range;
        if self.strict {
            format!("({a}, {b})")
        } else if self.zero {
            format!("{a}..{b} or zero")
        } else {
            format!("{a}..{b}")
        }
    }

    pub fn error(self, v: f64) -> Option<String> {
        (!self.covers(I::point(v))).then(|| format!("{} ({} = {v}, expected {})", (self.why)(v), self.name, self.expected()))
    }

    fn margin(self, g: &mut Graph, f: NodeId) -> NodeId {
        let (lo, hi) = (g.constant(if self.zero { 0.0 } else { self.range.0 }), g.constant(self.range.1));
        let (above, below) = (g.sub(f, lo), g.sub(hi, f));
        g.min(above, below)
    }
}

// Same numerical precision as the pitch comparison in a bolt pattern.
pub(super) const THREAD_MISS: Magnitude = Magnitude {
    name: "thread offset in mm",
    range: (-1e-6, 1e-6),
    strict: false,
    zero: false,
    why: |v| format!("the bolt and nut are both held. The grip misses the thread by {:.6} mm. Change the grip by {:.6} mm or let one side turn", v.abs(), -v),
};

const MAGNITUDES: &[Magnitude] = &[materials::CONDUCTIVITY, materials::CAPACITY, materials::DENSITY, THREAD_MISS];

/// Why it is refused is code: found again by its name, where it is one of the language's own.
impl Save for Magnitude {
    fn save(&self, w: &mut Saver) {
        let Magnitude { name, range, strict, zero, why: _ } = self;
        ink_core::saved!(to w; name, range, strict, zero);
        if MAGNITUDES.iter().all(|m| m.name != *name) {
            w.refuse("a plugin's magnitude");
        }
    }
    fn load(r: &mut Loader) -> Option<Magnitude> {
        let (name, range, strict, zero) = Save::load(r)?;
        Some(Magnitude { name, range, strict, zero, why: MAGNITUDES.iter().find(|m| m.name == name)?.why })
    }
}

ink_core::saved! {
#[derive(Clone)]
pub(super) struct Guard {
    rule: Magnitude,
    field: NodeId,
    margin: NodeId,
    material: Option<(NodeId, NodeId)>,
    density_regions: Option<(NodeId, NodeId)>,
    at: InkError,
}
}

impl Doc {
    pub(super) fn guard_magnitude(&mut self, at: &Sexp, field: NodeId, shape: Option<NodeId>, rule: Magnitude) -> R<()> {
        if let Some(guard) = self.make_guard(self.err(at, ""), field, shape, rule)? {
            self.magnitudes.push(guard);
        }
        Ok(())
    }

    pub fn check_density_attribute(&mut self, key: &str, who: &str, attrs: &[(String, Value)], shape: NodeId, field: NodeId, ctx: &Ctx) -> R<()> {
        let site = format!("--density {key} on {who}");
        if let Some((_, Value::Field(_, Some(s)))) = attrs.iter().find(|(name, _)| name == key)
            && let Some(why) = s.misfit(Quantity::Density, &site)
        {
            return Err(InkError::msg(why));
        }
        let at = InkError::msg(&site);
        let guard = self.make_guard(at, field, Some(shape), materials::DENSITY).map_err(|e| InkError::msg(format!("{site}: {}", e.message)))?;
        if let Some(why) = guard.and_then(|g| g.refusal(self, ctx)) {
            return Err(InkError::msg(format!("{site}: {why}")));
        }
        Ok(())
    }

    fn make_guard(&mut self, at: InkError, field: NodeId, shape: Option<NodeId>, rule: Magnitude) -> R<Option<Guard>> {
        if let Some(v) = self.g.as_const(field) {
            return rule.error(v).map_or(Ok(None), |message| Err(InkError { message, ..at }));
        }
        let spatial = self.g.value_depends_on(field, |v| matches!(v, Var::X | Var::Y | Var::Z));
        let margin = rule.margin(&mut self.g, field);
        let material = if spatial {
            let shape = shape.ok_or_else(|| InkError { message: format!("{} must be a scalar", rule.name), ..at.clone() })?;
            // Material is the open set shape < 0: for an open interval a zero margin also violates.
            let violation = if rule.strict {
                let inside = self.g.neg(margin);
                let (valid, invalid) = (self.g.constant(1.0), self.g.constant(-1.0));
                self.g.select(inside, valid, invalid)
            } else {
                margin
            };
            Some((shape, self.g.max(shape, violation)))
        } else {
            None
        };
        let density_regions = material.filter(|_| rule.zero).map(|(shape, _)| {
            let floor = self.g.constant(rule.range.0);
            let above = self.g.sub(field, floor);
            let (outside, inside) = (self.g.constant(1.0), self.g.constant(-1.0));
            let reaches = self.g.select(above, outside, inside);
            let neg = self.g.neg(field);
            (self.g.max(shape, reaches), self.g.max(shape, neg))
        });
        Ok(Some(Guard { rule, field, margin, material, density_regions, at }))
    }

    pub(super) fn check_magnitudes(&self, ctx: &Ctx, motion: Option<(f64, f64)>, failed: &[usize], at_load: bool, roots: Option<&[NodeId]>) -> R<()> {
        if self.magnitudes.is_empty() {
            return Ok(());
        }
        let read = roots.map(|roots| {
            let mut fields = roots.to_vec();
            for i in self.solves_read(roots) {
                fields.extend(self.form_inputs(&self.ext[self.solves[i].ext]));
            }
            let mut read: HashSet<_> = self.g.reachable(&fields).into_iter().collect();
            loop {
                let placed = self.placed_fields.iter().map(|(&(f, _), &w)| (f, w));
                let originals: Vec<_> = placed.chain(self.warped.iter().copied()).filter_map(|(f, w)| (read.contains(&w) && !read.contains(&f)).then_some(f)).collect();
                if originals.is_empty() {
                    break;
                }
                read.extend(self.g.reachable(&originals));
            }
            read
        });
        for guard in &self.magnitudes {
            if read.as_ref().is_some_and(|read| !read.contains(&guard.field)) {
                continue;
            }
            let roots: Vec<_> = std::iter::once(guard.field).chain(guard.material.map(|(shape, _)| shape)).collect();
            let solves = self.solves_read(&roots);
            if solves.iter().any(|i| failed.contains(i) || (!self.provided_always(*i) && self.solves[*i].owns.iter().any(|&k| !ctx.params[k].is_finite()))) {
                continue;
            }
            let on_t = solves.iter().any(|&i| self.solves[i].on_t) || roots.iter().any(|&f| self.g.depends_on_t(f));
            if at_load && on_t {
                continue;
            }
            let over = motion.filter(|_| on_t).map(|span| Ctx { t_span: Some(span), t: eval::span_mid(span), ..ctx.clone() });
            let ctx = over.as_ref().unwrap_or(ctx);
            if motion.is_some() && solves.iter().any(|&i| self.solves[i].on_t && self.solves[i].owns.iter().any(|&k| !ctx.p_spans.is_derived(k as u32))) {
                continue;
            }
            if let Some(message) = guard.refusal(self, ctx) {
                return Err(InkError { message, ..guard.at.clone() });
            }
        }
        Ok(())
    }
}

impl Guard {
    fn refusal(&self, doc: &Doc, ctx: &Ctx) -> Option<String> {
        let why = self.outside(doc, ctx)?;
        let inputs: Vec<_> = doc
            .params_read(&[self.field])
            .into_iter()
            .map(|k| {
                let name = &doc.params[k].name;
                match ctx.p_spans.get(k as u32) {
                    Some((lo, hi)) => format!("{name}={lo}..{hi}"),
                    None => format!("{name}={}", ctx.params[k]),
                }
            })
            .collect();
        let message = if inputs.is_empty() { why } else { format!("{why} (from {})", inputs.join(", ")) };
        Some(message)
    }

    fn outside(&self, doc: &Doc, ctx: &Ctx) -> Option<String> {
        let field = Tape::new(&doc.g, self.field);
        let b = [if self.material.is_some() { I::ENTIRE } else { I::point(0.0) }; 3];
        let mut range = eval::eval_interval_scope(&field, ctx, b, None);
        if self.rule.covers(range) {
            return None;
        }
        if range.lo == range.hi {
            return self.rule.error(range.lo);
        }
        let margin = Tape::new(&doc.g, self.margin);
        let cmp = Comparison::exact(if self.rule.strict { Cmp::Gt } else { Cmp::Ge }, 0.0);
        let opts = ProofOptions { res: None, finest: 0.0, depth: ink_kernel::scope::PARAM_SPLITS, tol: 0.0, boxes: ink_kernel::query::BOXES };
        let envelope = cmp.holds_on(eval::eval_interval_cases(&margin, ctx, b));
        if let Some((shape, violation)) = self.material {
            if envelope && !self.rule.zero {
                return None;
            }
            let reach = doc.reach(shape, ctx);
            let tape = |f| std::sync::Arc::new(Tape::new(&doc.g, f));
            if !reach.whole
                && envelope
                && range.hi >= self.rule.range.0
                && let Some((reaches, _)) = self.density_regions
                && has_unbounded_density_witness(&tape(reaches), &tape(shape), ctx, doc, &reach)
            {
                return None;
            }
            if reach.whole {
                let (lo, hi, _) = query::bounds_quick(&tape(shape), ctx, reach.lo, reach.hi)?;
                let b = std::array::from_fn(|k| I::new(lo[k], hi[k]));
                range = eval::eval_interval_cases(&field, ctx, b);
                if self.rule.covers(range) {
                    return None;
                }
                let empty = |f| query::prove_empty(&tape(f), ctx, lo, hi, None, doc.finest(), 0.0);
                if envelope || cmp.holds_on(eval::eval_interval_cases(&margin, ctx, b)) || empty(violation).exact() {
                    match self.density_regions {
                        None => return None,
                        Some((reaches, positive)) if (range.hi >= self.rule.range.0 && empty(reaches).disproven()) || empty(positive).exact() => return None,
                        _ => {}
                    }
                }
            }
        } else if ctx.t_span.is_none() && ctx.p_spans.is_empty() {
            // Roundoff can widen the interval even at one setting. There
            // is no parameter or time range for value_span to subdivide.
            if envelope && !self.rule.zero {
                return None;
            }
            if let Some(message) = self.rule.error(doc.scalar(self.field, ctx)) {
                return Some(message);
            }
        } else {
            let status = |field: &Tape, cmp| value_span(field, ctx, [0.0; 3], cmp, &opts).status;
            if (envelope || status(&margin, cmp) == Status::Proven)
                && (!self.rule.zero
                    || status(&field, Comparison::exact(Cmp::Lt, self.rule.range.0)) == Status::Disproven
                    || status(&field, Comparison::exact(Cmp::Le, 0.0)) == Status::Proven)
            {
                return None;
            }
        }
        let peak = if self.rule.zero { " (the positive lower limit applies to the peak)" } else { "" };
        Some(format!(
            "{} has field bounds {}..{}; expected {}{peak}. Check the expression and write its inputs in the documented units",
            self.rule.name,
            range.lo,
            range.hi,
            self.rule.expected()
        ))
    }
}

const UNBOUNDED_WITNESS_BOXES: usize = 4096;
/// Interval evaluations per doubling shell of a ray (51 shells out to 10^15 mm): a 1 mm peak in the farthest shell,
/// [2^49, 10^15], is about 50 halvings deep and takes about 100 to reach, twice that when it straddles a split and
/// both halves stay open all the way down.
const WITNESS_SHELL_BUDGET: usize = 256;

fn has_unbounded_density_witness(reaches: &std::sync::Arc<Tape>, shape: &std::sync::Arc<Tape>, ctx: &Ctx, doc: &Doc, reach: &Reach) -> bool {
    let limit = ink_kernel::stop::Limit::current();
    let finest = doc.finest();
    let probe = |tape: &std::sync::Arc<Tape>, lo: V3, hi: V3, boxes: usize| {
        let floor = finest.max(query::max_extent(lo, hi) * 1e-6);
        query::prove_empty_within(tape, None, ctx, lo, hi, None, floor, 0.0, boxes)
    };
    let max_half = match query::extent(reaches, ctx, doc.domain()) {
        query::Extent::Empty | query::Extent::Stopped => return false,
        query::Extent::Bounded(lo, hi) => {
            let proof = probe(reaches, lo, hi, query::BOXES);
            if proof.disproven() {
                return true;
            }
            if proof.exact() {
                return false;
            }
            (0..3).map(|k| lo[k].abs().max(hi[k].abs())).fold(0.0f64, f64::max).min(query::REACH)
        }
        query::Extent::Unbounded => query::REACH,
    };
    if query::prove_empty(reaches, ctx, reach.lo, reach.hi, None, finest, 0.0).disproven() {
        return true;
    }
    let inside = || probe(shape, reach.lo, reach.hi, UNBOUNDED_WITNESS_BOXES);
    match witness_by_anchored_rays(reaches, ctx, max_half, &inside, &|| limit.reached()) {
        Ray::Witness => return true,
        Ray::Stopped => return false,
        Ray::Missed => {}
    }
    let mut half = (0..3).map(|k| reach.lo[k].abs().max(reach.hi[k].abs())).fold(0.0f64, f64::max).max(500.0);
    while half < max_half && !limit.reached() {
        half = (half * 8.0).min(max_half);
        if probe(reaches, [-half; 3], [half; 3], UNBOUNDED_WITNESS_BOXES).disproven() {
            return true;
        }
    }
    false
}

#[derive(Debug, PartialEq)]
enum Ray {
    Witness,
    Missed,
    Stopped,
}

const S2: f64 = std::f64::consts::FRAC_1_SQRT_2;
const S3: f64 = 0.577_350_269_189_625_8;
static RAY_DIRS: [V3; 26] = [
    [1.0, 0.0, 0.0],
    [-1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, -1.0, 0.0],
    [0.0, 0.0, 1.0],
    [0.0, 0.0, -1.0],
    [0.0, S2, S2],
    [0.0, S2, -S2],
    [0.0, -S2, S2],
    [0.0, -S2, -S2],
    [S2, 0.0, S2],
    [S2, 0.0, -S2],
    [-S2, 0.0, S2],
    [-S2, 0.0, -S2],
    [S2, S2, 0.0],
    [S2, -S2, 0.0],
    [-S2, S2, 0.0],
    [-S2, -S2, 0.0],
    [S3, S3, S3],
    [S3, S3, -S3],
    [S3, -S3, S3],
    [-S3, S3, S3],
    [-S3, -S3, S3],
    [-S3, S3, -S3],
    [S3, -S3, -S3],
    [-S3, -S3, -S3],
];

/// The rays from the origin and, when the window holds material elsewhere, from a point `inside` finds in it: one that
/// misses the origin's rays (a slab 1 < x < 2) still holds some.
fn witness_by_anchored_rays(reaches: &Tape, ctx: &Ctx, max_half: f64, inside: &dyn Fn() -> query::Proof, stop: &dyn Fn() -> bool) -> Ray {
    if stop() {
        return Ray::Stopped;
    }
    let mut anchors = vec![[0.0; 3]];
    let found = inside().verdict;
    if stop() {
        return Ray::Stopped;
    }
    if let query::Verdict::Disproven { witness, .. } = found
        && witness != [0.0; 3]
    {
        anchors.push(witness);
    }
    witness_by_rays(reaches, ctx, max_half, &anchors, stop)
}

/// Searches the 26 axis and diagonal rays from each anchor for a stretch where `reaches` is certainly negative.
/// Bounded extents (half-width `max_half` about the origin) are crossed from every anchor; unbounded ones are
/// searched to 10^15 mm, past `query::REACH`.
fn witness_by_rays(reaches: &Tape, ctx: &Ctx, max_half: f64, anchors: &[V3], stop: &dyn Fn() -> bool) -> Ray {
    let reach = if max_half >= query::REACH { 1e15 } else { max_half * 2.0 };
    for &from in anchors {
        let max_t = reach + from.iter().map(|c| c.abs()).sum::<f64>();
        for &dir in &RAY_DIRS {
            match search_witness_ray(reaches, ctx, from, dir, max_t, stop) {
                Ray::Missed => {}
                found => return found,
            }
        }
    }
    Ray::Missed
}

/// Bisects `from + t dir` for t in [0, max_t]. The range is first cut into doubling shells [0, 1], [1, 2], [2, 4], ...
/// and the shells take turns, each refining its own stretches breadth-first up to `WITNESS_SHELL_BUDGET` evaluations:
/// stretches that stay undecided at every split (near t = 0 on a diagonal where y - z reads ambiguous, or across
/// every far shell) use up only their own shells, never a narrow peak's. Every box is rounded outward, so it holds
/// its whole stretch of the ray; a witness is only returned if the deadline has not passed by the time it is read.
fn search_witness_ray(reaches: &Tape, ctx: &Ctx, from: V3, dir: V3, max_t: f64, stop: &dyn Fn() -> bool) -> Ray {
    let mut shells = Vec::new();
    let mut lo = 0.0;
    while lo < max_t {
        let hi = if lo == 0.0 { 1.0 } else { 2.0 * lo }.min(max_t);
        shells.push((std::collections::VecDeque::from([(lo, hi)]), WITNESS_SHELL_BUDGET));
        lo = hi;
    }
    loop {
        let mut active = false;
        for (queue, budget) in &mut shells {
            if *budget == 0 {
                continue;
            }
            let Some((lo, hi)) = queue.pop_front() else { continue };
            if stop() {
                return Ray::Stopped;
            }
            *budget -= 1;
            active = true;
            let b: [I; 3] = std::array::from_fn(|k| ink_core::interval::add_o(I::point(from[k]), ink_core::interval::mul_o(I::new(lo, hi), I::point(dir[k]))));
            if !b.iter().all(|x| x.is_finite()) {
                continue;
            }
            let v = eval::eval_interval(reaches, ctx, b, None);
            if stop() {
                return Ray::Stopped;
            }
            if v.hi < 0.0 {
                return Ray::Witness;
            }
            let mid = 0.5 * (lo + hi);
            if v.lo < 0.0 && lo < mid && mid < hi {
                queue.push_back((lo, mid));
                queue.push_back((mid, hi));
            }
        }
        if !active {
            return Ray::Missed;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::graph::{UnOp, Var};

    static CORE: Registry = Registry::new(&[]);

    /// A diagonal-only peak: the line y = z, y + z = 70000 (0.001 mm thick) that no axis ray meets.
    const DIAGONAL_LINE: &str = "(max (- (abs (- y z)) 0.001) (- (abs (- (+ y z) 70000)) 0.001))";
    /// Never negative, but undecided on every interval stretch [0, t] of the diagonal y = z > 0.
    const DIAGONAL_TRAP: &str = "(max (max (- z y) (- (* 2 y) z)) (max (- y 1) (- 0 z)))";

    /// `reaches` for a density `select(cond, 0.001, 0)` on `shape`, built as `make_guard` builds it.
    fn reaches(shape: impl Fn(&mut Graph, [NodeId; 3]) -> NodeId, cond: impl Fn(&mut Graph, [NodeId; 3]) -> NodeId) -> Tape {
        let mut g = Graph::new();
        let v = [g.var(Var::X), g.var(Var::Y), g.var(Var::Z)];
        let shape = shape(&mut g, v);
        let cond = cond(&mut g, v);
        let (peak, zero) = (g.constant(0.001), g.constant(0.0));
        let field = g.select(cond, peak, zero);
        let floor = g.constant(materials::DENSITY.range.0);
        let above = g.sub(field, floor);
        let (outside, inside) = (g.constant(1.0), g.constant(-1.0));
        let flag = g.select(above, outside, inside);
        let root = g.max(shape, flag);
        Tape::new(&g, root)
    }

    fn half_space(g: &mut Graph, [x, _, _]: [NodeId; 3]) -> NodeId {
        let one = g.constant(1.0);
        g.sub(x, one)
    }

    fn slab(g: &mut Graph, [x, _, _]: [NodeId; 3]) -> NodeId {
        let (one, two) = (g.constant(1.0), g.constant(2.0));
        let (below, above) = (g.sub(one, x), g.sub(x, two));
        g.max(below, above)
    }

    /// abs(a + b - at) - width
    fn band(g: &mut Graph, a: NodeId, b: NodeId, at: f64, width: f64) -> NodeId {
        let (at, width) = (g.constant(at), g.constant(width));
        let sum = g.add(a, b);
        let off = g.sub(sum, at);
        let abs = g.un(UnOp::Abs, off);
        g.sub(abs, width)
    }

    fn diagonal_line(g: &mut Graph, [_, y, z]: [NodeId; 3]) -> NodeId {
        let zero = g.constant(0.0);
        let nz = g.sub(zero, z);
        let across = band(g, y, nz, 0.0, 0.001);
        let along = band(g, y, z, 70000.0, 0.001);
        g.max(across, along)
    }

    fn diagonal_trap(g: &mut Graph, [_, y, z]: [NodeId; 3]) -> NodeId {
        let (zero, one, two) = (g.constant(0.0), g.constant(1.0), g.constant(2.0));
        let a = g.sub(z, y);
        let y2 = g.mul(two, y);
        let b = g.sub(y2, z);
        let c = g.sub(y, one);
        let d = g.sub(zero, z);
        let ab = g.max(a, b);
        let cd = g.max(c, d);
        g.max(ab, cd)
    }

    /// Never negative; on the diagonal y = z it is decided only while y < 2^32 and undecided in every farther shell.
    fn far_trap(g: &mut Graph, [_, y, z]: [NodeId; 3]) -> NodeId {
        let (zero, at) = (g.constant(0.0), g.constant(4294967296.0));
        let a = g.sub(z, y);
        let (yy, zz) = (g.mul(y, y), g.mul(z, z));
        let b = g.sub(yy, zz);
        let c = g.sub(at, y);
        let d = g.sub(zero, z);
        let ab = g.max(a, b);
        let cd = g.max(c, d);
        g.max(ab, cd)
    }

    /// The point y = z = 2^31 within 1 mm: on the diagonal ray at t = 2^31.5, in the shell [2^31, 2^32].
    fn peak_before_far_trap(g: &mut Graph, [_, y, z]: [NodeId; 3]) -> NodeId {
        let zero = g.constant(0.0);
        let nz = g.sub(zero, z);
        let across = band(g, y, nz, 0.0, 1.0);
        let along = band(g, y, z, 4294967296.0, 1.0);
        g.max(across, along)
    }

    const ORIGIN: [V3; 1] = [[0.0; 3]];
    const CTX: Ctx = Ctx::new(0.0, Vec::new());

    fn load_ok(src: &str) -> R<Doc> {
        Doc::load_str_in(&CORE, src, "density.ink", std::path::Path::new("."), &[])
    }

    #[test]
    fn unbounded_body_density_witness_settles_near_and_distant_peaks_and_refuses_invalid() {
        load_ok("(body sheet (shape (- x 1)) (attr density (select (- 200 y) 0.001g/mm3 0)))").unwrap_or_else(|e| panic!("near peak: {e:?}"));
        load_ok("(body sheet (shape (- x 1)) (attr density (select (- 2000 y) 0.001g/mm3 0)))").unwrap_or_else(|e| panic!("2m peak: {e:?}"));
        load_ok("(body sheet (shape (- x 1)) (attr density (select (- 50000 y) 0.001g/mm3 0)))").unwrap_or_else(|e| panic!("50m peak: {e:?}"));
        load_ok("(body sheet (shape (- x 1)) (attr density (select (- (+ (* x x) (* (- y 50000) (- y 50000)) (* z z)) 1) 0.001g/mm3 0)))")
            .unwrap_or_else(|e| panic!("localized 50m peak: {e:?}"));
        load_ok(
            "(body sheet (shape (- x 1)) (attr density (select (min \
                (- (+ (* (+ x 0.37) (+ x 0.37)) (* (- y 1.23) (- y 1.23)) (* (- z 0.66) (- z 0.66))) 0.0025) \
                (- (+ (* (+ x 0.17) (+ x 0.17)) (* (- y 8000000.38) (- y 8000000.38)) (* (- z 0.85) (- z 0.85))) 0.0025)) \
            0.001g/mm3 0)))",
        )
        .unwrap_or_else(|e| panic!("two distant tiny spheres: {e:?}"));

        let refuses_range = |src: &str, why: &str| {
            let err = load_ok(src).err().unwrap_or_else(|| panic!("{why}: unexpectedly accepted"));
            assert!(err.message.contains("density (g/mm^3)") && err.message.contains("0.00000005..0.023"), "{why}: unexpected error: {}", err.message);
        };
        refuses_range("(body sheet (shape (- x 1)) (attr density (select (- 2000 y) 0.001g/mm3 -0.001g/mm3)))", "negative density");
        refuses_range("(body sheet (shape (- x 1)) (attr density (select (- 2000 y) 0.05g/mm3 0)))", "over-range density");
        refuses_range("(body sheet (shape (- x 1)) (attr density (select (- 2000 y) 1e-12g/mm3 0)))", "sub-floor density");
        refuses_range("(body sheet (shape (- x 1)) (attr density (select (- 1 x) 0.001g/mm3 0)))", "peak only outside material");
        load_ok("(body sheet (shape (- x 1)) (attr density 0))").unwrap_or_else(|e| panic!("zero const: {e:?}"));
        load_ok("(body sheet (shape (- x 1)) (attr density (select (- 2000 y) 0g/mm3 0)))").unwrap_or_else(|e| panic!("zero select: {e:?}"));
    }

    #[test]
    fn thin_diagonal_far_peak() {
        load_ok("(body sheet (shape (- x 1)) (attr density (select (- (abs (- (+ y z) 70000)) 0.001) 0.001g/mm3 0)))").unwrap_or_else(|e| panic!("thin diagonal 70m peak: {e:?}"));
    }

    #[test]
    fn peak_past_reach() {
        load_ok("(body sheet (shape (- x 1)) (attr density (select (- (abs (- (+ y z) 2000000000)) 1) 0.001g/mm3 0)))").unwrap_or_else(|e| panic!("peak at 2000 km: {e:?}"));
    }

    #[test]
    fn thin_nonlinear_far_peak() {
        load_ok("(body sheet (shape (- x 1)) (attr density (select (- (abs (- (+ (* y y) z) 70000)) 0.001) 0.001g/mm3 0)))")
            .unwrap_or_else(|e| panic!("nonlinear 70m peak (y^2+z): {e:?}"));
    }

    #[test]
    fn refuses_disjoint_far_thin_sheet() {
        let err = load_ok("(body sheet (shape (- x 1)) (attr density (select (- (abs (- x 70000)) 0.001) 0.001g/mm3 0)))")
            .err()
            .unwrap_or_else(|| panic!("disjoint far thin sheet: unexpectedly accepted"));
        assert!(err.message.contains("density (g/mm^3)"), "unexpected error: {}", err.message);
    }

    #[test]
    fn diagonal_only_peak_is_found_by_a_diagonal_ray() {
        let tape = reaches(half_space, diagonal_line);
        for dir in &RAY_DIRS[..6] {
            assert_eq!(search_witness_ray(&tape, &CTX, [0.0; 3], *dir, 1e15, &|| false), Ray::Missed, "axis ray {dir:?}");
        }
        assert_eq!(search_witness_ray(&tape, &CTX, [0.0; 3], [0.0, S2, S2], 1e15, &|| false), Ray::Witness);
        assert_eq!(witness_by_rays(&tape, &CTX, query::REACH, &ORIGIN, &|| false), Ray::Witness);
        load_ok(&format!("(body sheet (shape (- x 1)) (attr density (select {DIAGONAL_LINE} 0.001g/mm3 0)))")).unwrap_or_else(|e| panic!("diagonal-only 70m peak: {e:?}"));
    }

    #[test]
    fn translated_peak_is_found_from_inside_the_material() {
        let tape = reaches(slab, |g, [_, y, z]| band(g, y, z, 4e9, 1.0));
        assert_eq!(witness_by_rays(&tape, &CTX, query::REACH, &ORIGIN, &|| false), Ray::Missed, "every origin ray misses 1 < x < 2");
        assert_eq!(witness_by_rays(&tape, &CTX, query::REACH, &[[0.0; 3], [1.5, 0.0, 0.0]], &|| false), Ray::Witness);
        load_ok("(body sheet (shape (max (- 1 x) (- x 2))) (attr density (select (- (abs (- (+ y z) 4000000000)) 1) 0.001g/mm3 0)))")
            .unwrap_or_else(|e| panic!("peak at 4e9 mm on a slab off the origin: {e:?}"));
    }

    #[test]
    fn an_undecided_near_stretch_does_not_starve_a_distant_peak() {
        let tape = reaches(half_space, |g, v| {
            let trap = diagonal_trap(g, v);
            let line = diagonal_line(g, v);
            g.min(trap, line)
        });
        let trap_only = reaches(half_space, diagonal_trap);
        assert_eq!(search_witness_ray(&trap_only, &CTX, [0.0; 3], [0.0, S2, S2], 1e15, &|| false), Ray::Missed);
        assert_eq!(search_witness_ray(&tape, &CTX, [0.0; 3], [0.0, S2, S2], 1e15, &|| false), Ray::Witness);
        load_ok(&format!("(body sheet (shape (- x 1)) (attr density (select (min {DIAGONAL_TRAP} {DIAGONAL_LINE}) 0.001g/mm3 0)))"))
            .unwrap_or_else(|e| panic!("distant peak behind an undecided near stretch: {e:?}"));
    }

    #[test]
    fn undecided_far_shells_do_not_starve_a_nearer_peak() {
        let tape = reaches(half_space, |g, v| {
            let peak = peak_before_far_trap(g, v);
            let trap = far_trap(g, v);
            g.min(peak, trap)
        });
        let trap_only = reaches(half_space, far_trap);
        assert_eq!(search_witness_ray(&trap_only, &CTX, [0.0; 3], [0.0, S2, S2], 1e15, &|| false), Ray::Missed);
        assert_eq!(search_witness_ray(&tape, &CTX, [0.0; 3], [0.0, S2, S2], 1e15, &|| false), Ray::Witness);
        load_ok(
            "(body sheet (shape (- x 1)) (attr density (select (min (max (- (abs (- y z)) 1) (- (abs (- (+ y z) 4294967296)) 1)) \
             (max (max (- z y) (- (* y y) (* z z))) (max (- 4294967296 y) (- 0 z)))) 0.001g/mm3 0)))",
        )
        .unwrap_or_else(|e| panic!("peak at 2^31 behind undecided shells out to 2^50: {e:?}"));
    }

    #[test]
    fn a_peak_in_the_farthest_shell_is_found() {
        let tape = reaches(half_space, |g, [_, y, z]| {
            let zero = g.constant(0.0);
            let nz = g.sub(zero, z);
            let across = band(g, y, nz, 0.0, 1.0);
            let along = band(g, y, z, 0.75 * 2f64.powi(50) * 2f64.sqrt(), 1.0);
            g.max(across, along)
        });
        assert_eq!(search_witness_ray(&tape, &CTX, [0.0; 3], [0.0, S2, S2], 1e15, &|| false), Ray::Witness);
    }

    /// A 1 mm peak straddling the first split of the farthest shell, [2^49, 10^15], keeps both halves open down to it:
    /// read at about the 200th evaluation there.
    #[test]
    fn a_peak_straddling_a_split_of_the_farthest_shell_is_found() {
        let tape = reaches(half_space, |g, [_, y, _]| {
            let (at, half) = (g.constant(781474976710656.0), g.constant(0.5));
            let off = g.sub(y, at);
            let abs = g.un(UnOp::Abs, off);
            g.sub(abs, half)
        });
        assert_eq!(search_witness_ray(&tape, &CTX, [0.0; 3], [0.0, 1.0, 0.0], 1e15, &|| false), Ray::Witness);
    }

    /// Every evaluation on rays whose direction has x <= 0 reads undecided, out to 10^15 mm from both anchors.
    #[test]
    fn an_undecided_field_on_every_ray_stays_bounded() {
        let tape = reaches(half_space, |g, [x, y, _]| {
            let one = g.constant(1.0);
            let y1 = g.add(y, one);
            let a = g.mul(x, y1);
            let xy = g.mul(x, y);
            let b = g.add(xy, x);
            g.sub(a, b)
        });
        let checks = std::cell::Cell::new(0);
        let count = || {
            checks.set(checks.get() + 1);
            false
        };
        assert_eq!(witness_by_rays(&tape, &CTX, query::REACH, &[[0.0; 3], [-3.0, 2.0, 1.0]], &count), Ray::Missed);
        // Two checks per evaluation; 328,032 of them on 2026-12-22. The work is what is bounded: its time is the machine's.
        assert!((100_001..400_000).contains(&(checks.get() / 2)), "{} evaluations", checks.get() / 2);
    }

    #[test]
    fn an_impossible_condition_has_no_ray_witness() {
        // abs(y + z - 70000) >= 0 everywhere, so the select never takes the peak.
        let tape = reaches(half_space, |g, [_, y, z]| band(g, y, z, 70000.0, 0.0));
        assert_eq!(witness_by_rays(&tape, &CTX, query::REACH, &[[0.0; 3], [-1.0, 3.0, -2.0]], &|| false), Ray::Missed);
    }

    #[test]
    fn a_passed_deadline_stops_the_ray_search_at_once() {
        let tape = reaches(half_space, diagonal_line);
        assert_eq!(witness_by_rays(&tape, &CTX, query::REACH, &ORIGIN, &|| true), Ray::Stopped);
        let checks = std::cell::Cell::new(0);
        let stop = || {
            checks.set(checks.get() + 1);
            checks.get() > 3
        };
        assert_eq!(witness_by_rays(&tape, &CTX, query::REACH, &ORIGIN, &stop), Ray::Stopped);
        assert_eq!(checks.get(), 4, "the search must stop at the first check past the deadline");
    }

    #[test]
    fn a_witness_read_after_the_deadline_is_no_witness() {
        // Material x < 2 dense everywhere: the first box, x in [0, 1], is a witness.
        let tape = reaches(
            |g, [x, _, _]| {
                let two = g.constant(2.0);
                g.sub(x, two)
            },
            |g, _| g.constant(-1.0),
        );
        let after_first = || {
            let checks = std::cell::Cell::new(0);
            move || {
                checks.set(checks.get() + 1);
                checks.get() > 1
            }
        };
        assert_eq!(search_witness_ray(&tape, &CTX, [0.0; 3], [1.0, 0.0, 0.0], 1e15, &|| false), Ray::Witness);
        assert_eq!(search_witness_ray(&tape, &CTX, [0.0; 3], [1.0, 0.0, 0.0], 1e15, &after_first()), Ray::Stopped, "passed during the evaluation");
    }

    #[test]
    fn a_deadline_passing_during_the_anchor_probe_stops_the_search() {
        let tape = reaches(slab, |g, [_, y, z]| band(g, y, z, 4e9, 1.0));
        let inside = || query::Proof {
            verdict: query::Verdict::Disproven { witness: [1.5, 0.0, 0.0], t: 0.0, value: -0.5, params: Vec::new() },
            res: 1.0,
            tol: 0.0,
            exact: true,
            loose: Vec::new(),
            deepest: None,
        };
        assert_eq!(witness_by_anchored_rays(&tape, &CTX, query::REACH, &inside, &|| false), Ray::Witness);
        let probed = std::cell::Cell::new(false);
        let probe = || {
            probed.set(true);
            inside()
        };
        assert_eq!(witness_by_anchored_rays(&tape, &CTX, query::REACH, &probe, &|| probed.get()), Ray::Stopped);
        assert_eq!(witness_by_anchored_rays(&tape, &CTX, query::REACH, &|| unreachable!("probed past the deadline"), &|| true), Ray::Stopped);
    }

    #[test]
    fn refuses_density_never_reaches_floor_inside() {
        let err =
            load_ok("(body sheet (shape (- x 1)) (attr density (select (- x 1) 0 0.001g/mm3)))").err().unwrap_or_else(|| panic!("density zero inside: unexpectedly accepted"));
        assert!(err.message.contains("density (g/mm^3)"), "unexpected error: {}", err.message);
    }

    #[test]
    fn no_crash_at_extreme_coordinates() {
        let err = load_ok("(body sheet (shape (- x 1)) (attr density (select (- (abs (- (+ y z) 1152921504606846976)) 0.001) 0.001g/mm3 0)))")
            .err()
            .unwrap_or_else(|| panic!("2^60 peak: unexpectedly accepted"));
        assert!(err.message.contains("density (g/mm^3)"), "unexpected error: {}", err.message);
    }
}
