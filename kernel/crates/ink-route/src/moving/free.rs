//! Follow a loose wire out from the load pose in each direction. Friction
//! makes the order matter: when a stretch needs dividing, discard its trial
//! rests and advance again from its start, never from a future pose.
use super::travel::Possible;
use super::*;
use crate::loose::{self, Cut, Kind, Loose, Rest, StopAsked, Trouble};
use rayon::prelude::*;

/// A free run or row of equal runs. The row holds at the plugs only.
#[derive(Clone, Copy, Debug)]
pub struct Free {
    pub kind: Kind,
    pub length: f64,
    /// Unit direction of gravity.
    pub down: V3,
    pub gap: f64,
    pub count: usize,
    pub pitch: f64,
}

/// Where a motion could not be followed. A failed proof is inconclusive.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub enum Unsettled {
    Rest(f64, Trouble),
    Port(Lost),
    /// The numerical rest still jumps by more than a radius in a step
    /// at the finest resolution. This need not be a physical instability.
    Jump {
        loaded_at: f64,
        wire: usize,
        from: f64,
        to: f64,
    },
    Unknown {
        at: f64,
        what: Unproven,
    },
}

/// What could not be shown. A clearance left open is not a collision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Unproven {
    Inputs,
    /// A wire whose length or bend could not be bounded, if known.
    Fit(Option<usize>),
    /// A finer walk reached a different rest under friction.
    Rest(usize),
    /// The wire within this walk and the obstacle in the original list.
    Part {
        wire: usize,
        part: usize,
    },
    Wires,
}

#[derive(Clone)]
struct Step {
    u: f64,
    rest: Rest,
    numbers: Vec<Vec<f64>>,
}

type Answer = Result<(Followed, [I; 3]), Unsettled>;

/// Gravity in the frame where the wire is being laid. The frame can be
/// placed by a parent with its own parameters, known only after loading.
#[derive(Clone, Copy)]
pub enum Gravity<'a> {
    Fixed(V3),
    Turning(&'a [Tape; 3], &'a Ctx),
}

impl From<V3> for Gravity<'_> {
    fn from(down: V3) -> Self {
        Self::Fixed(down)
    }
}

impl Gravity<'_> {
    fn at(self, drive: &Drive, u: f64) -> Result<V3, Unsettled> {
        let down = match self {
            Self::Fixed(down) => (norm(down) > 0. && norm(down).is_finite()).then_some(down),
            Self::Turning(axes, ctx) => {
                let at = drive.at(ctx, u);
                direction(axes.each_ref().map(|t| eval_point(t, &at, [0.; 3])))
            }
        };
        down.ok_or(Unsettled::Unknown { at: u, what: Unproven::Inputs })
    }

    // Bound the input between consecutive poses too. A short turn and
    // return can otherwise evade every node of a stretch. The distance
    // from either clamp is at most half the cut for the nearer one; use
    // one wire radius at that lever as the resolution of the walk.
    // This resolves the load, not a proof of mechanical equilibrium.
    fn local(self, drive: &Drive, a: f64, b: f64, resolution: f64) -> bool {
        let Self::Turning(axes, ctx) = self else {
            return true;
        };
        (0..DEGREE).all(|j| {
            let (lo, hi) = (Stretch::node(a, b, j + 1), Stretch::node(a, b, j));
            let (Ok(p), Ok(q)) = (self.at(drive, lo), self.at(drive, hi)) else {
                return false;
            };
            if norm(sub(p, q)) >= 1. {
                return false;
            }
            // Compare the enclosed directions with the line between
            // the two inputs, splitting the comparison before adding a
            // costly rest to the walk.
            let mut work = vec![(lo, hi, p, q, 0)];
            while let Some((l, h, x, y, depth)) = work.pop() {
                let over = drive.over(ctx, l, h);
                let error = std::array::from_fn(|k| {
                    let v = eval::eval_interval(&axes[k], &over, [I::point(0.); 3], None);
                    (v.hi - x[k].min(y[k])).max(x[k].max(y[k]) - v.lo)
                });
                if norm(error) <= resolution {
                    continue;
                }
                let (m, _, more) = halved(l, h);
                if !more || depth == 12 {
                    return false;
                }
                let z = scale(add(x, y), 0.5);
                work.push((l, m, x, z, depth + 1));
                work.push((m, h, z, y, depth + 1));
            }
            true
        })
    }
}

struct Walk<'a> {
    loaded: Option<&'a loose::Clamped>,
    proof: Proof<'a>,
    kinds: Vec<Kind>,
    down: Gravity<'a>,
    arcs: usize,
    stop: StopAsked<'a>,
}

/// An estimated rest reached through the slider poses seen so far.
pub struct Live {
    runs: Vec<(Free, [End; 2])>,
    router: Router,
    down: V3,
    last: loose::History,
    dragging: bool,
    slider: Option<u32>,
}

/// Keep one live history for stretches laid together. Fields must
/// include all obstacles over the travel, with their motion intact.
pub fn live_runs(runs: &[Run], fields: Vec<Arc<Tape>>, down: V3, gap: f64) -> Live {
    let runs = runs.iter().map(|r| (Free { kind: r.kind, length: r.length, count: 1, pitch: 0., down, gap }, r.ends.map(Clone::clone))).collect();
    Live::new(runs, fields, down, gap)
}

impl Live {
    fn new(runs: Vec<(Free, [End; 2])>, fields: Vec<Arc<Tape>>, down: V3, gap: f64) -> Self {
        let sliders = runs.iter().flat_map(|(_, ends)| ends.iter().flat_map(|e| &e.tapes)).chain(fields.iter().map(AsRef::as_ref));
        let slider = sliders.flat_map(Tape::params_read).max();
        Self { runs, router: router(fields, &Ctx::new(0., vec![]), gap), down, last: loose::History::default(), dragging: false, slider }
    }

    /// Large steps in the last successful estimate, by path index and
    /// distance in mm. A move over a twelfth of the length after allowing
    /// for clamp motion can also mean the slider took a large step.
    /// [Self::drag] clears this list, since it can still be settling.
    /// Only [Free::follow] refines the step to locate a numerical snap.
    pub fn large_steps(&self) -> &[(usize, f64)] {
        &self.last.large_steps
    }

    /// In the order of the paths from [Self::estimate].
    pub fn radii(&self) -> impl Iterator<Item = f64> + '_ {
        self.runs.iter().flat_map(|(f, _)| std::iter::repeat_n(f.kind.radius, f.count))
    }

    /// Estimate the next rest and record [Self::large_steps]: from the last,
    /// or afresh where that leads to none. World arcs are for drawing
    /// only, never evidence for clearance, bend or motion claims.
    /// Synchronous. Call inside `rayon::ThreadPool::install` to keep the
    /// solve and its parallel work on the caller's own pool.
    pub fn estimate(&mut self, ctx: &Ctx, stop: StopAsked) -> Result<Vec<Vec<Piece>>, Trouble> {
        self.rest(ctx, stop).map_err(|no| no.trouble)
    }

    /// As [Self::estimate], with what is seen of the trouble where there is one.
    pub fn rest(&mut self, ctx: &Ctx, stop: StopAsked) -> Result<Vec<Vec<Piece>>, loose::Refusal> {
        if stop() {
            return Err(Trouble::Stopped.into());
        }
        let ctx = ctx.point();
        let wires = self.wires(&ctx)?;
        if wires.is_empty() {
            return Ok(vec![]);
        }
        let router = self.router.held(ctx);
        if !self.dragging {
            let first = self.last.points.is_empty();
            match loose::estimate(&router, &wires, self.down, &mut self.last, stop) {
                // A pose far from the last may not be reached from it, nor any after it from what is lost there.
                Err(_) if !first && !stop() => self.dragging = true,
                done => return done,
            }
        }
        // A skipped pose can carry the wire through a wall. Discard
        // the drag history on release and thread it as at load.
        let mut fresh = loose::History::default();
        let paths = loose::estimate(&router, &wires, self.down, &mut fresh, stop)?;
        self.last = fresh;
        self.dragging = false;
        Ok(paths)
    }

    /// Advance the drawing directly to the newest pose until `stop` asks
    /// for the frame. Start with [Self::estimate] at load. A false flag
    /// means the returned shape is still settling. Ask for a full
    /// estimate when the slider stops. It starts afresh at that pose,
    /// so the released wire can lie differently. Never use a frame as proof.
    pub fn drag(&mut self, ctx: &Ctx, stop: StopAsked) -> Result<(Vec<Vec<Piece>>, bool), Trouble> {
        let ctx = ctx.point();
        let wires = self.wires(&ctx)?;
        if wires.is_empty() {
            return Ok((vec![], true));
        }
        self.dragging = true;
        loose::drag(&self.router.held(ctx), &wires, self.down, &mut self.last, stop)
    }

    fn wires(&self, ctx: &Ctx) -> Result<Vec<Loose>, Trouble> {
        if let Some(k) = self.slider.filter(|&k| k as usize >= ctx.params.len()) {
            return Err(Trouble::Missing(k));
        }
        let mut wires = vec![];
        for (free, ends) in &self.runs {
            if free.count > loose::MAX_WIRES - wires.len() {
                return Err(Trouble::Many);
            }
            let ports = ends.each_ref().map(|e| e.port(ctx));
            for p in ports {
                let frame = norm(p.exit) > 0. && norm(p.row) > 0. && dot(p.exit, p.row).abs() <= SQUARE;
                if !(free.valid() && p.point.iter().all(|v| v.is_finite()) && p.lead.is_finite() && frame) {
                    return Err(Trouble::Shape(wires.len(), p.point));
                }
            }
            wires.extend(free.wires(ports));
        }
        Ok(wires)
    }
}

/// Draw the cores of one cable from its centre line, e.g. a path from
/// [Live::estimate]. The offsets in mm are along the pin row and along
/// tangent cross row, always looking from the first plug to the second.
/// Each polyline has `steps + 1` points equally spaced on the centre line.
///
/// Pass the two plugs' row directions and keep `roll` between poses,
/// initially zero. The frame follows each bend without spinning, then
/// spreads the remaining twist evenly between the straight leads.
/// This estimates appearance only. A core need not have the length of
/// the cable's middle, and no twist or clearance limit is checked here.
pub fn cores(path: &[Piece], rows: [V3; 2], roll: &mut f64, offsets: &[[f64; 2]], steps: usize) -> Vec<Vec<V3>> {
    use crate::slack::rotate;
    if path.is_empty() || steps == 0 {
        return vec![];
    }
    let turn = |row, p: &Piece, fraction| match p.arc {
        Some((_, axis, _, angle)) => rotate(row, scale(axis, angle * fraction)),
        None => row,
    };
    let length = path_length(path);
    let last = path.last().unwrap();
    let mut row = unit(rows[0]);
    let end = path.iter().fold(row, |r, p| turn(r, p, 1.));
    let t = match last.arc {
        Some((c, n, _, _)) => unit(cross(n, sub(last.b, c))),
        None => unit(sub(last.b, last.a)),
    };
    let (lead, span) = if path.len() > 2 && path[0].arc.is_none() && last.arc.is_none() { (path[0].length(), path_length(&path[1..path.len() - 1])) } else { (0., length) };

    if !(span > 0.) {
        return vec![];
    }
    *roll = rolled([t, end, cross(t, end)], rows[1], *roll);
    let mut out: Vec<_> = offsets.iter().map(|_| Vec::with_capacity(steps + 1)).collect();
    let (mut i, mut start) = (0, 0.);
    for k in 0..=steps {
        let s = length * (k as f64 / steps as f64);
        while i + 1 < path.len() && start + path[i].length() < s {
            row = turn(row, &path[i], 1.);
            start += path[i].length();
            i += 1;
        }
        let p = &path[i];
        let d = (s - start).clamp(0., p.length());
        let (point, t, u) = if let Some((c, n, r, _)) = p.arc {
            let radius = rotate(sub(p.a, c), scale(n, d / r));
            (add(c, radius), unit(cross(n, radius)), turn(row, p, d / p.length()))
        } else {
            let t = unit(sub(p.b, p.a));
            (add(p.a, scale(t, d)), t, row)
        };
        let angle = *roll * ((s - lead) / span).clamp(0., 1.);
        let v = unit(cross(t, rotate(u, scale(t, angle))));
        let u = cross(v, t);
        for (&[x, y], core) in offsets.iter().zip(&mut out) {
            core.push(add(point, add(scale(u, x), scale(v, y))));
        }
    }
    out
}

impl Free {
    /// Keep across slider changes. Drop on model edits.
    pub fn live(&self, ends: [End; 2], fields: Vec<Arc<Tape>>) -> Live {
        Live::new(vec![(*self, ends)], fields, self.down, self.gap)
    }

    pub(super) fn valid(&self) -> bool {
        let Kind { radius, bend, ei, weight } = self.kind;
        let material = radius > 0. && bend > radius && ei > 0. && weight >= 0.;
        let row = self.count == 1 || self.count > 1 && self.pitch > 2. * radius + self.gap;
        material
            && row
            && self.length > 0.
            && self.gap >= 0.
            && [radius, bend, ei, weight, self.length, self.gap, self.pitch].iter().all(|v| v.is_finite())
            && (norm(self.down) - 1.).abs() < SQUARE
    }

    fn wires(&self, [mut a, mut b]: [Port; 2]) -> Vec<Loose> {
        a.lead = a.lead.max(self.kind.radius);
        b.lead = b.lead.max(self.kind.radius);
        (0..self.count)
            .map(|i| {
                let offset = self.pitch * (i as f64 - (self.count - 1) as f64 / 2.);
                Loose { a: a.beside(offset), b: b.beside(offset), kind: self.kind, length: Cut::To(self.length), stops: vec![], enters: vec![] }
            })
            .collect()
    }

    /// Pass this geometry to [Followed::drawn] with the same drive and ends.
    pub fn cable(&self) -> Cable {
        Cable { radius: self.kind.radius, bend: self.kind.bend, count: self.count, pitch: self.pitch, gap: self.gap, length: Some(self.length), bias: self.down }
    }

    /// The rests are numerical estimates. Length, bend and clearance are
    /// bounded over the entire motion of the drawn arcs, as for [Cable::follow].
    /// Leads are at least one radius long. Obstacles must clear the entire
    /// run, including the leads. Supply the free ends outside their clamps.
    pub fn follow(&self, drive: &Drive, ends: [&End; 2], fields: Vec<Arc<Tape>>, ctx: &Ctx, stop: StopAsked) -> Result<Followed, Unsettled> {
        if self.count > loose::motion_limit(24) {
            return Err(Unsettled::Rest(drive.at, Trouble::Many));
        }
        if self.count == 0 || !self.pitch.is_finite() || self.count > 1 && self.pitch <= 2. * self.kind.radius + self.gap {
            return Err(Unsettled::Unknown { at: drive.at, what: Unproven::Inputs });
        }
        let run = Run { ends, kind: self.kind, length: self.length };
        run.check(drive, ctx)?;
        let router = router(fields, ctx, self.gap);
        Walk::new(&router, drive, &vec![run; self.count], self.down, Some(self.pitch), stop).solve(&[]).map(|(path, _)| path)
    }
}

/// One cut stretch between two holds, with its own ends and material.
#[derive(Clone, Copy)]
pub struct Run<'a> {
    pub ends: [&'a End; 2],
    pub kind: Kind,
    pub length: f64,
}

pub(super) fn supplied(ends: [&End; 2], ctx: &Ctx) -> bool {
    ends.iter().flat_map(|e| &e.tapes).flat_map(Tape::params_read).all(|k| (k as usize) < ctx.params.len())
}

impl Run<'_> {
    fn check(&self, drive: &Drive, ctx: &Ctx) -> Result<(), Unsettled> {
        let bad = Unsettled::Unknown { at: drive.at, what: Unproven::Inputs };
        let valid = match drive.var {
            Var::T => true,
            Var::Param(k) => (k as usize) < ctx.params.len() && !ctx.p_spans.is_derived(k),
            _ => false,
        };
        let Kind { radius, bend, ei, weight } = self.kind;
        let range = drive.lo <= drive.at && drive.at <= drive.hi && (LONG[0]..=LONG[1]).contains(&(drive.hi - drive.lo));
        let material = radius > 0. && bend > radius && ei > 0. && weight >= 0.;
        let finite = [radius, bend, ei, weight, self.length, self.ends[0].lead, self.ends[1].lead].iter().all(|x| x.is_finite());
        if !(valid && range && material && self.length > 0. && finite && supplied(self.ends, ctx)) {
            return Err(bad);
        }
        let over = drive.over(ctx, drive.lo, drive.hi);
        let inputs = eval::Inputs::of(self.ends.iter().flat_map(|end| &end.tapes), &over);
        if inputs.t && drive.var != Var::T || inputs.params.iter().any(|&k| drive.var != Var::Param(k)) {
            return Err(bad);
        }
        if let Some(lost) = (0..2).find_map(|i| leans(self.ends[i], i, drive, ctx)) {
            return Err(Unsettled::Port(lost));
        }
        Ok(())
    }

    /// Draw the corresponding answer from [follow_runs].
    pub fn drawn(&self, g: &mut Graph, drive: &Drive, answer: &Followed) -> Conductor {
        answer.conductors(g, drive, self.ends, self.kind.radius, 1, 0.).remove(0)
    }

    // The sum of distances from any point to the two pins cannot
    // exceed the drawn length. In particular it lies in the ball of
    // half that length about their midpoint, at every pose.
    fn room(&self, over: &Ctx, gap: f64) -> [I; 3] {
        let radius = add_o(add_o(I::point(loose::reach_of(self.kind.radius)), I::point(gap)), mul_o(I::point(0.5), add_o(I::point(self.length), I::point(OFF))));
        std::array::from_fn(|i| {
            let [a, b] = self.ends.map(|e| eval::eval_interval(&e.tapes[i], over, [I::point(0.); 3], None));
            add_o(mul_o(I::point(0.5), add_o(a, b)), I::new(-radius.hi, radius.hi))
        })
    }
}

fn router(fields: Vec<Arc<Tape>>, ctx: &Ctx, gap: f64) -> Router {
    // Each run carries its own radius and bend.
    Router { fields, ctx: ctx.clone(), gap, radius: 0., bend: 0., by_solid: true }
}

/// Failure in a group that can meet. Wire numbers in why index runs,
/// which gives their original input indices.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct RunError {
    pub runs: Vec<usize>,
    pub why: Unsettled,
    pub portions: Vec<Portion>,
}

/// Diagnostics on a single walk. No drawing joins two separated fits.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Portion {
    Fit { from: f64, to: f64, disagreement: Option<Unsettled> },
    Gap { wire: usize, from: f64, to: f64, parts: Vec<usize>, wires: Vec<usize> },
    Left { from: f64, to: f64, why: Unsettled },
}

fn groups(count: usize, together: impl Fn(usize, usize) -> bool) -> Vec<Vec<usize>> {
    let mut jobs: Vec<Vec<usize>> = vec![];
    for i in 0..count {
        let meets = |&j: &usize| together(i, j);
        let mut job = vec![i];
        for previous in jobs.extract_if(.., |job| job.iter().any(meets)) {
            job.extend(previous);
        }
        job.sort_unstable();
        jobs.push(job);
    }
    jobs.sort_unstable_by_key(|job| job[0]);
    jobs
}

// Pins already close at the same pose suggest a joint walk. These samples
// only schedule work. Keeping walks apart requires the proof below.
fn pin_groups(runs: &[Run], drive: &Drive, ctx: &Ctx, gap: f64) -> Vec<Vec<usize>> {
    if runs.len() == 1 {
        return vec![vec![0]];
    }
    let pins: Vec<_> = (0..=DEGREE)
        .map(|j| {
            let at = drive.at(ctx, Stretch::node(drive.lo, drive.hi, j));
            runs.iter().map(|run| run.ends.map(|e| e.port(&at).point)).collect::<Vec<_>>()
        })
        .collect();
    // Start pins within a diameter on each side together.
    let reach = |i: usize| 2. * runs[i].kind.radius + gap;
    groups(runs.len(), |i, j| pins.iter().any(|p| p[i].iter().any(|&x| p[j].iter().any(|&y| norm(sub(x, y)) <= reach(i) + reach(j)))))
}

fn overlaps(a: &[I; 3], b: &[I; 3]) -> bool {
    !(0..3).any(|k| a[k].hi < b[k].lo || b[k].hi < a[k].lo)
}

// Two paths can pass through the same place at different times. Compare
// their fits on the common refinement of their stretches, enclosing each
// arc as in the clearance proof, with room for contact and fit error too.
fn separate(paths: [(&Proof, &Followed); 2], stop: StopAsked) -> bool {
    fn apart_over(pair: [(&Proof, &Stretch); 2], a: f64, b: f64, depth: usize, stop: StopAsked) -> bool {
        if depth == 0 || stop() {
            return false;
        }
        let (mid, half, more) = halved(a, b);
        let [x, y] = pair.map(|(proof, s)| {
            let over = proof.drive.over(&proof.router.ctx, a, b);
            let mut boxes = Vec::new();
            for (d, line) in proof.drawn(s, mid, half, &over).into_iter().zip(&proof.lines) {
                if !d.off.v.is_finite() || !d.curve.v.is_finite() {
                    return vec![[I::ENTIRE; 3]];
                }
                let reach = add_o(I::point(loose::reach_of(line.radius)), I::point(proof.router.gap)).hi;
                for (piece, stray) in d.pieces.into_iter().zip(d.stray) {
                    let bounds = piece.bounds(add_o(I::point(reach), I::point(stray)).hi);
                    if !bounds.iter().all(|v| v.is_finite()) {
                        return vec![[I::ENTIRE; 3]];
                    }
                    boxes.push(bounds);
                }
            }
            boxes
        });
        !x.iter().any(|p| y.iter().any(|q| overlaps(p, q))) || more && apart_over(pair, a, mid, depth - 1, stop) && apart_over(pair, mid, b, depth - 1, stop)
    }
    let [mut x, mut y] = paths.map(|(_, f)| f.stretches.as_slice());
    while let ([p, ps @ ..], [q, qs @ ..]) = (x, y) {
        let pair = [(paths[0].0, p), (paths[1].0, q)];
        if !apart_over(pair, p.a.max(q.a), p.b.min(q.b), 12, stop) {
            return false;
        }
        if p.b <= q.b {
            x = ps;
        }
        if q.b <= p.b {
            y = qs;
        }
    }
    x.is_empty() && y.is_empty()
}

/// One job in laying a harness. Split at holds and include previously
/// laid stretches among the moving obstacle fields. Runs that can meet
/// settle together and are checked against each other throughout. The
/// answers are in input order. Contact and friction can select different
/// rests for different listing orders, even with the same load pose.
/// Keep the order stable across updates. At a known change of drive
/// branch, start a new fit from the preceding rest. The same interval
/// checks apply whether or not all such joins are known.
#[allow(clippy::too_many_arguments)]
pub fn follow_runs<'a>(
    runs: &[Run],
    drive: &Drive,
    fields: Vec<Arc<Tape>>,
    ctx: &Ctx,
    down: impl Into<Gravity<'a>>,
    gap: f64,
    joins: &[f64],
    stop: StopAsked,
) -> Result<Vec<Followed>, RunError> {
    follow_groups(runs, drive, fields, ctx, down, gap, joins, stop).map_err(|(_, mut failed)| failed.remove(0))
}

/// When a whole drawing cannot be returned, keep the indices of the runs
/// checked over the entire motion and the failure of each independent group.
/// An input error or interruption before separation proves nothing about the rest.
#[allow(clippy::too_many_arguments)]
pub fn follow_groups<'a>(
    runs: &[Run],
    drive: &Drive,
    fields: Vec<Arc<Tape>>,
    ctx: &Ctx,
    down: impl Into<Gravity<'a>>,
    gap: f64,
    joins: &[f64],
    stop: StopAsked,
) -> Result<Vec<Followed>, (Vec<usize>, Vec<RunError>)> {
    for (i, r) in runs.iter().enumerate() {
        r.check(drive, ctx).map_err(|why| (vec![], vec![RunError { runs: vec![i], why, portions: vec![] }]))?;
    }
    if runs.is_empty() {
        return Ok(vec![]);
    }
    let down = down.into();
    let router = router(fields, ctx, gap);
    let over = drive.over(ctx, drive.lo, drive.hi);
    // Recheck after each merge. A wire pushed aside may reach the next one.
    let mut jobs = pin_groups(runs, drive, ctx, gap);
    let mut answers: Vec<Option<(Answer, Vec<Portion>)>> = vec![None; jobs.len()];
    loop {
        jobs.par_iter().zip(&mut answers).for_each(|(job, answer)| {
            if answer.is_none() {
                let group: Vec<_> = job.iter().map(|&i| runs[i]).collect();
                let mut portions = Vec::new();
                // A restless wire should not keep a check busy finding
                // jumps. After four, report where the rest is unknown.
                const MAX_JUMPS: usize = 4;
                let result = Walk::new(&router, drive, &group, down, None, stop).diagnose(joins, &mut portions, MAX_JUMPS);
                *answer = Some((result, portions));
            }
        });
        let rooms: Vec<_> = answers
            .iter()
            .zip(&jobs)
            .map(|(a, job)| match &a.as_ref().unwrap().0 {
                Ok((_, bounds)) => *bounds,
                Err(_) => job.iter().map(|&i| runs[i].room(&over, gap)).reduce(|a, b| std::array::from_fn(|k| hull(a[k], b[k]))).unwrap(),
            })
            .collect();

        let joined = groups(jobs.len(), |i, j| {
            if !overlaps(&rooms[i], &rooms[j]) {
                return false;
            }
            let [Ok((a, _)), Ok((b, _))] = [i, j].map(|k| &answers[k].as_ref().unwrap().0) else {
                return true;
            };
            let [x, y] = [i, j].map(|k| {
                let group: Vec<_> = jobs[k].iter().map(|&w| runs[w]).collect();
                Walk::new(&router, drive, &group, down, None, stop).proof
            });
            !separate([(&x, a), (&y, b)], stop)
        });
        if joined.len() == jobs.len() {
            break;
        }
        if stop() {
            return Err((vec![], vec![RunError { runs: (0..runs.len()).collect(), portions: vec![], why: Unsettled::Rest(drive.at, Trouble::Stopped) }]));
        }
        answers = joined.iter().map(|j| if j.len() == 1 { answers[j[0]].take() } else { None }).collect();
        jobs = joined
            .iter()
            .map(|j| {
                let mut ids: Vec<_> = j.iter().flat_map(|&i| jobs[i].iter().copied()).collect();
                ids.sort_unstable();
                ids
            })
            .collect();
    }
    // Only now are the groups final. A failed group's whole reach was
    // used in the overlap test, never a partial or guessed trajectory.
    if answers.iter().flatten().any(|(answer, _)| answer.is_err()) {
        let (mut settled, mut failed) = (Vec::new(), Vec::new());
        for (runs, answer) in jobs.into_iter().zip(answers) {
            match answer.unwrap() {
                (Ok(_), _) => settled.extend(runs),
                (Err(why), portions) => failed.push(RunError { runs, why, portions }),
            }
        }
        return Err((settled, failed));
    }
    let mut out = vec![None; runs.len()];
    for (job, answer) in jobs.into_iter().zip(answers) {
        let (followed, _) = answer.unwrap().0.expect("all groups settled");
        for &i in &job {
            out[i] = Some(Followed {
                loaded_at: drive.at,
                length: runs[i].length,
                off: followed.off,
                bend: followed.bend.max(runs[i].kind.bend),
                turn: followed.turn,
                stretches: vec![],
            });
        }
        for Stretch { a, b, wires } in followed.stretches {
            for (&i, wire) in job.iter().zip(wires) {
                out[i].as_mut().unwrap().stretches.push(Stretch { a, b, wires: vec![wire] });
            }
        }
    }
    Ok(out.into_iter().map(Option::unwrap).collect())
}

impl loose::Clamped {
    pub fn ends(&self, g: &mut Graph) -> [End; 2] {
        self.ends.map(|p| {
            let nodes = [p.point, p.exit, p.row].map(|v| v.map(|x| g.constant(x)));
            End::new(g, nodes, p.lead)
        })
    }

    /// Continue the very same rest with the clamps fixed in the link's frame.
    #[allow(clippy::too_many_arguments)]
    pub fn follow(&self, drive: &Drive, fields: Vec<Arc<Tape>>, ctx: &Ctx, down: Gravity, gap: f64, joins: &[f64], stop: StopAsked) -> Result<Followed, Unsettled> {
        let ends = self.ends(&mut Graph::new());
        let run = Run { ends: ends.each_ref(), kind: self.kind, length: self.length };
        run.check(drive, ctx)?;
        let router = router(fields, ctx, gap);
        let mut walk = Walk::new(&router, drive, &[run], down, None, stop);
        walk.loaded = Some(self);
        walk.arcs = self.arc_count();
        walk.solve(joins).map(|(answer, _)| answer)
    }
}

impl<'a> Walk<'a> {
    fn new(router: &'a Router, drive: &'a Drive, runs: &[Run<'a>], down: impl Into<Gravity<'a>>, row: Option<f64>, stop: StopAsked<'a>) -> Self {
        let lines = runs
            .iter()
            .enumerate()
            .map(|(w, r)| Line { ends: r.ends, offset: row.unwrap_or(0.) * (w as f64 - (runs.len() - 1) as f64 / 2.), radius: r.kind.radius, bend: r.kind.bend, length: r.length })
            .collect();
        let proof = Proof { router, drive, lines, rows: row.is_none() || runs.len() == 1 };
        Self { loaded: None, proof, kinds: runs.iter().map(|r| r.kind).collect(), down: down.into(), arcs: 24, stop }
    }

    fn solve(self, joins: &[f64]) -> Answer {
        self.diagnose(joins, &mut vec![], 0)
    }

    fn diagnose(mut self, joins: &[f64], portions: &mut Vec<Portion>, max_gaps: usize) -> Answer {
        let gap = self.proof.router.gap;
        if !gap.is_finite() || gap < 0. {
            return Err(Unsettled::Unknown { at: self.proof.drive.at, what: Unproven::Inputs });
        }
        loop {
            if self.kinds.len() > loose::motion_limit(self.arcs) {
                return Err(Unsettled::Rest(self.proof.drive.at, Trouble::Many));
            }
            portions.clear();
            match self.follow(joins, portions, max_gaps) {
                Err(Unsettled::Rest(_, Trouble::Shape(..))) if self.loaded.is_none() && self.arcs < 48 => self.arcs *= 2,
                result => return result,
            }
        }
    }

    fn load(&self, u: f64) -> (Router, Vec<Loose>) {
        let m = &self.proof;
        (m.router.held(m.drive.around(&m.router.ctx, u, u)), self.wires(u))
    }

    fn wires(&self, u: f64) -> Vec<Loose> {
        let m = &self.proof;
        let ctx = m.drive.at(&m.router.ctx, u);
        m.lines
            .iter()
            .zip(&self.kinds)
            .map(|(line, &kind)| {
                let [mut a, mut b] = self.loaded.map_or_else(|| line.ends.map(|e| e.port(&ctx).beside(line.offset)), |load| load.ends);
                (a.lead, b.lead) = line.lead();
                Loose { a, b, kind, length: Cut::To(line.length), stops: vec![], enters: vec![] }
            })
            .collect()
    }

    fn step(&self, u: f64, last: Option<&Step>) -> Result<Step, Unsettled> {
        let m = &self.proof;
        let (router, wires) = self.load(u);
        // From the rest as a clamp carries it round: only what the other does beside that bends it anew.
        let from = last.map(|s| s.rest.carried(self.carried(&s.rest.points, s.u, &wires)));
        let rest = match (last, self.loaded) {
            (None, Some(load)) => load.rest(),
            _ => loose::follow(&router, &wires, self.down.at(m.drive, u)?, from.as_ref(), self.arcs, self.stop).map_err(|why| Unsettled::Rest(u, why))?,
        };
        let numbers = wires
            .iter()
            .zip(&rest.arcs)
            .enumerate()
            .map(|(i, (w, k))| {
                let span = Span::new(w.a, w.b, 0., (w.a.lead, w.b.lead), m.lines[i].length, 0.);
                let prev = last.map_or(0., |s| *s.numbers[i].last().unwrap());
                let roll = rolled(span.rod.end(k).1, w.b.row, prev);
                numbers(&span, k, roll, m.rows)
            })
            .collect();
        Ok(Step { u, rest, numbers })
    }

    fn follow(&self, joins: &[f64], portions: &mut Vec<Portion>, max_gaps: usize) -> Answer {
        let Drive { lo, hi, at, .. } = *self.proof.drive;
        let first = self.step(at, None)?;
        let pieces: usize = first.rest.arcs.iter().map(|k| k.len() + 2).sum();
        let limit = STRETCHES * loose::MOVING_PIECES / pieces;
        let mut stretches = Vec::new();
        let mut shown = Shown::NONE;
        let mut lost = None;
        let mut gaps = 0;
        for end in [lo, hi] {
            if end == at {
                continue;
            }
            let mut stops: Vec<_> = joins.iter().copied().filter(|&u| at.min(end) < u && u < at.max(end)).collect();
            stops.sort_unstable_by(|a, b| if at < end { a.total_cmp(b) } else { b.total_cmp(a) });
            stops.dedup();
            let mut start = first.clone();
            let mut step = first.clone();
            let mut begin = stretches.len();
            let mut left = None;
            'moves: for target in stops.into_iter().chain([end]) {
                // Each move has its own budget, and the total drawing
                // stays within the old limit even with many joins.
                let until = limit.min(stretches.len() + STRETCHES);
                while step.u != target {
                    let Err(why) = self.advance(&mut step, target, &mut stretches, until, &mut shown) else { break };
                    let Unsettled::Jump { wire, from, to, .. } = why else {
                        left = Some(why);
                        break 'moves;
                    };
                    if gaps == max_gaps || from == to {
                        left = Some(why);
                        break 'moves;
                    }
                    lost.get_or_insert(why);
                    gaps += 1;
                    // The nodes before the jump in this trial have no
                    // proof. Fit them afresh from the last accepted rest.
                    if step.u != from
                        && let Err(e) = self.advance(&mut step, from, &mut stretches, until, &mut shown)
                    {
                        left = Some(e);
                        break 'moves;
                    }
                    self.record(&start, &step, &stretches[begin..], portions);
                    begin = stretches.len();
                    self.gap(wire, from, to, portions);
                    // The far side is one possible continuation. Never
                    // draw across the gap or forget it on success.
                    match self.step(to, Some(&step)) {
                        Ok(next) => step = next,
                        Err(e) => {
                            left = Some(e);
                            break 'moves;
                        }
                    }
                    start = step.clone();
                }
            }
            if let Some(why) = left
                && lost.is_none()
            {
                return Err(why);
            }
            let check = self.record(&start, &step, &stretches[begin..], portions);
            if let Some(why) = check
                && lost.is_none()
            {
                return Err(why);
            }
            if let Some(why) = left {
                portions.push(Portion::Left { from: step.u, to: end, why });
            }
            if (self.stop)() {
                return Err(Unsettled::Rest(step.u, Trouble::Stopped));
            }
        }
        if let Some(jump) = lost {
            return Err(jump);
        }
        stretches.sort_by(|x, y| x.a.total_cmp(&y.a));
        Ok((Followed { loaded_at: at, length: self.proof.lines[0].length, off: shown.off, bend: shown.bend, turn: shown.turn, stretches }, shown.room))
    }

    fn record(&self, start: &Step, last: &Step, path: &[Stretch], portions: &mut Vec<Portion>) -> Option<Unsettled> {
        if path.is_empty() {
            return None;
        }
        let disagreement = self.agrees(start, last, path).err();
        portions.push(Portion::Fit { from: start.u, to: last.u, disagreement });
        disagreement
    }

    fn agrees(&self, start: &Step, last: &Step, path: &[Stretch]) -> Result<(), Unsettled> {
        if !last.rest.touched {
            return Ok(());
        }
        if self.kinds.len() == 1 || last.rest.copies {
            return self.replay(start, last.u, path, 0., self.stop);
        }
        // A vertical stack can balance on edge throughout both walks. Each
        // perturbation has its own friction history, but all start at the load.
        // Report the first disagreement in order and stop later trials.
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        let first = AtomicUsize::new(3);
        let check = |(i, by)| {
            let stop = || first.load(Relaxed) < i || (self.stop)();
            let why = self.replay(start, last.u, path, by, &stop).err()?;
            first.fetch_min(i, Relaxed);
            Some(why)
        };
        [0., -0.01, 0.01].into_par_iter().enumerate().find_map_first(check).map_or(Ok(()), Err)
    }

    fn gap(&self, wire: usize, mut from: f64, to: f64, portions: &mut Vec<Portion>) {
        // Two jumps separated only by a disputed rest on this wire
        // leave one uncertain stretch. Bound its entire reach again.
        if let [
            ..,
            Portion::Gap { wire: earlier, from: first, to: end, .. },
            Portion::Fit { from: a, to: b, disagreement: Some(Unsettled::Unknown { what: Unproven::Rest(i), .. }) },
        ] = &portions[..]
            && *earlier == wire
            && *i == wire
            && end == a
            && *b == from
        {
            from = *first;
            portions.truncate(portions.len() - 2);
        } else if let Some(Portion::Fit { to: end, disagreement: Some(Unsettled::Unknown { at, what: Unproven::Rest(i) }), .. }) = portions.last_mut()
            && *end == from
            && *i == wire
        {
            // The finer walk may already have left this branch.
            // Include its first disagreement in the reach check.
            from = *at;
            *end = from;
        }
        let m = &self.proof;
        let (a, b) = (from.min(to), from.max(to));
        let ctx = m.drive.around(&m.router.ctx, a, b);
        let possible = Possible::of(&m.lines[wire], &ctx, m.router.gap);
        let parts = m.router.fields.iter().enumerate().filter_map(|(i, f)| (!possible.clear(f, &ctx)).then_some(i)).collect();
        let wires = m
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, line)| {
                if i == wire {
                    return None;
                }
                let other = Possible::of(line, &ctx, m.router.gap);
                (0..3).all(|k| possible.room[k].lo <= other.room[k].hi && other.room[k].lo <= possible.room[k].hi).then_some(i)
            })
            .collect();
        portions.push(Portion::Gap { wire, from, to, parts, wires });
    }

    // Contact can hold a wire across a fall that smaller steps reveal.
    // Run a second history from the same load, on a different grid.
    // Agreement is a numerical check on the estimated rest, never part
    // of the interval proof of the drawing.
    fn replay(&self, start: &Step, end: f64, stretches: &[Stretch], by: f64, stop: StopAsked) -> Result<(), Unsettled> {
        let mut last = start.rest.clone();
        last.copies &= by == 0.;
        let mut path = stretches.iter();
        let mut stretch = path.next().unwrap();
        let n = 200.max(2 * DEGREE * stretches.len());
        let mut before = start.u;
        let per = if self.proof.rows { 9 } else { 6 };
        // The check visits the same obstacles at hundreds of poses. At
        // single poses only fields reading the driven input can change.
        // Ranged parameters can depend on one another: hold all as usual.
        let m = &self.proof;
        let point = m.drive.tol == (0., 0.) && m.router.ctx.t_span.is_none() && m.router.ctx.p_spans.is_empty();
        let moving: Vec<_> = m.router.fields.iter().map(|f| !point || f.ssa.iter().any(|i| matches!(i.op, tape::Op::Var(v) if v == m.drive.var))).collect();
        let mut router = Router { fields: m.router.fields.clone(), ctx: m.router.ctx.clone(), ..*m.router };
        for k in 1..=n {
            let u = if k == n { end } else { start.u + (end - start.u) * (k as f64 / n as f64) };
            while u < stretch.a || u > stretch.b {
                stretch = path.next().ok_or(Unsettled::Unknown { at: u, what: Unproven::Fit(None) })?;
            }
            let (t, _) = stretch.basis(u);
            let joints: Vec<Vec<V3>> =
                stretch.wires.iter().map(|w| w.chunks_exact(per).map(|c| std::array::from_fn(|i| c[i].iter().zip(t).map(|(a, b)| a * b).sum())).collect()).collect();
            let wires = self.wires(u);
            let pose = Router { fields: vec![], ctx: m.drive.around(&m.router.ctx, u, u), ..*m.router };
            router.fields.par_iter_mut().enumerate().for_each(|(i, held)| {
                if k == 1 || moving[i] {
                    *held = pose.held_field(&m.router.fields[i]);
                }
            });
            router.ctx = pose.ctx;
            last.points = self.carried(&last.points, before, &wires);
            before = u;
            let down = self.down.at(self.proof.drive, u)?;
            if by != 0. {
                for (line, w) in last.points.iter_mut().zip(&wires) {
                    let axis = cross(down, sub(w.b.point, w.a.point));
                    let side = if norm(axis) > 0. { unit(axis) } else { w.a.row };
                    let n = (line.len() - 1) as f64;
                    for (i, p) in line.iter_mut().enumerate() {
                        let d = by * w.kind.radius * libm::sin(std::f64::consts::PI * i as f64 / n).powi(2);
                        *p = add(*p, scale(side, d));
                    }
                }
            }
            if let Some(wire) = loose::replay(&router, &wires, down, &mut last, &joints, stop).map_err(|why| Unsettled::Rest(u, why))? {
                return Err(Unsettled::Unknown { at: u, what: Unproven::Rest(wire) });
            }
        }
        Ok(())
    }

    /// The wires as they lay at a moment, each carried whole by the clamp that has turned the less since: a clamp that spins about
    /// its own exit leaves the loop where it hangs, and a turn of all it hangs from takes it along.
    fn carried(&self, points: &[Vec<V3>], was: f64, now: &[Loose]) -> Vec<Vec<V3>> {
        let axes = |p: &crate::Port| {
            let (z, x) = (unit(p.exit), unit(p.row));
            [x, cross(z, x), z]
        };
        let one = |((line, old), new): ((&Vec<V3>, Loose), &Loose)| {
            // A round wire has no torsion in the rest solve. The rows
            // can spin independently without turning either tangent.
            // Compare the unit directions and chord up to rounding in
            // their squared differences. Only this starting guess uses
            // that test. Both leads retain their actual poses.
            let by = sub(new.a.point, old.a.point);
            let chord = sub(old.b.point, old.a.point);
            let delta = sub(sub(new.b.point, old.b.point), by);
            let same = |d: V3| dot(d, d) <= f64::EPSILON;
            if same(sub(new.a.exit, old.a.exit)) && same(sub(new.b.exit, old.b.exit)) && dot(delta, delta) <= f64::EPSILON * dot(chord, chord) {
                return line.iter().map(|&p| add(p, by)).collect();
            }
            let ends = [(old.a, new.a), (old.b, new.b)].map(|(a, b)| (a.point, axes(&a), b.point, axes(&b)));
            let alike = |k: usize| ends[k].1.iter().zip(ends[k].3).map(|(a, b)| dot(*a, b)).sum::<f64>();
            let (from, a, to, b) = ends[usize::from(alike(1) > alike(0) + 1e-9)];
            line.iter().map(|&p| a.iter().zip(b).fold(to, |at, (a, b)| add(at, scale(b, dot(sub(p, from), *a))))).collect()
        };
        points.iter().zip(self.wires(was)).zip(now).map(one).collect()
    }

    fn advance(&self, start: &mut Step, end: f64, done: &mut Vec<Stretch>, until: usize, shown: &mut Shown) -> Result<(), Unsettled> {
        loop {
            let result = self.stretch(start, end, done, until, shown);
            let Err(Unsettled::Unknown { what: Unproven::Fit(Some(wire)), .. }) = result else { return result };
            // Retry at most once per wire, from the last accepted rest.
            // Changing an unrelated fit can lose its clearance.
            if start.rest.carry_fit.contains(&wire) || done.len() >= until {
                return result;
            }
            start.rest.carry_fit.push(wire);
        }
    }

    fn stretch(&self, start: &mut Step, end: f64, done: &mut Vec<Stretch>, until: usize, shown: &mut Shown) -> Result<(), Unsettled> {
        let (a, b) = (start.u.min(end), start.u.max(end));
        let (mid, _, more) = halved(a, b);
        let d = self.proof.drive;
        let narrow = !more || b - a <= (d.hi - d.lo) * 2. * NARROW;
        let resolution = self.proof.lines.iter().map(|w| 2. * w.radius / w.length).fold(1., f64::min);
        let trial = || {
            if !self.down.local(d, a, b, resolution) {
                return Err(Unsettled::Unknown { at: mid, what: Unproven::Inputs });
            }
            let mut steps = Vec::new();
            for k in 1..=DEGREE {
                let j = if end == a { k } else { DEGREE - k };
                let u = Stretch::node(a, b, j);
                let last = steps.last().unwrap_or(start);
                let step = self.step(u, Some(last))?;
                // What a clamp carries round whole is no change of its rest, however far it goes.
                let carried = self.carried(&last.rest.points, last.u, &self.wires(u));
                for (wire, (p, q)) in carried.iter().zip(&step.rest.points).enumerate() {
                    let far = p.iter().zip(q).map(|(x, y)| norm(sub(*x, *y))).fold(0., f64::max);
                    // Limit the distance stepped before relaxing again.
                    // Once subdivision runs out, distinguish abrupt motion
                    // of the rest from a mere failure to prove the fit.
                    if far > self.proof.lines[wire].length / 12. || narrow && far > self.proof.lines[wire].radius {
                        return Err(Unsettled::Jump { loaded_at: d.at, wire, from: last.u, to: u });
                    }
                }
                steps.push(step);
            }
            let samples = std::array::from_fn(|j| {
                let k = if end == a { j } else { DEGREE - j };
                if k == 0 { start.numbers.as_slice() } else { steps[k - 1].numbers.as_slice() }
            });
            let stretch = Stretch::fit(a, b, samples);
            // On a coarse fit any miss means subdivide. On a fine fit
            // the first miss determines the retry and the diagnosis.
            if !narrow && let Some(miss) = self.proof.missed_end(&stretch) {
                return Err(Unsettled::Unknown { at: miss.at, what: miss.what });
            }
            let bound = self.proof.prove(&stretch).map_err(|miss| Unsettled::Unknown { at: miss.at, what: miss.what })?;
            Ok((steps.pop().expect("the end pose"), stretch, bound))
        };
        if done.len() >= until || !(1. / (b - a)).is_finite() {
            return Err(Unsettled::Unknown { at: start.u, what: Unproven::Fit(None) });
        }
        let finer = more && b - a > (d.hi - d.lo) * NARROW * NARROW;
        match trial() {
            Ok((last, stretch, bound)) => {
                done.push(stretch);
                *shown = shown.and(bound);
                *start = last;
                return Ok(());
            }
            Err(e @ Unsettled::Rest(_, Trouble::Stopped | Trouble::Short(..) | Trouble::Long { .. } | Trouble::Far { .. } | Trouble::Many)) => return Err(e),
            Err(e @ Unsettled::Rest(_, Trouble::Shape(..))) if self.loaded.is_none() && self.arcs < 48 => return Err(e),
            // A quick turn can still move the whole loop at the usual
            // time resolution. Refine the turn before calling it a snap.
            Err(Unsettled::Jump { from, to, .. }) if narrow && norm(sub(self.down.at(d, from)?, self.down.at(d, to)?)) > resolution => {
                if !finer {
                    return Err(Unsettled::Unknown { at: mid, what: Unproven::Inputs });
                }
            }
            // A miss between solved poses can need a shorter fit even
            // when the rest moves smoothly. Keep the same jump test.
            Err(Unsettled::Unknown { what: Unproven::Fit(_), .. }) if finer => {}
            Err(e) if narrow => return Err(e),
            Err(_) => {}
        }
        self.stretch(start, mid, done, until, shown)?;
        self.stretch(start, end, done, until, shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The same FEP 24 as loose's still-wire tests.
    const FREE: Free = Free { kind: Kind { radius: 0.63, bend: 3.8, ei: 238., weight: 3.97 }, length: 130., down: [0., 0., -1.], gap: 0., count: 1, pitch: 0. };

    fn ends(g: &mut Graph, x: NodeId) -> [End; 2] {
        let mut v = |p: V3| p.map(|x| g.constant(x));
        let row = v([0., 1., 0.]);
        let a = [v([0.; 3]), v([1., 0., 0.]), row];
        let mut b = [a[0], v([-1., 0., 0.]), row];
        b[0][0] = x;
        [a, b].map(|n| End::new(g, n, 4.))
    }

    #[test]
    fn a_core_turns_with_the_bend_and_keeps_its_twist_across_half_a_turn() {
        let x = [1., 0., 0.];
        let y = [0., 1., 0.];
        let z = [0., 0., 1.];
        let path = [
            Piece { a: [10., -2., 0.], b: [10., 0., 0.], arc: None },
            Piece { a: [10., 0., 0.], b: [0., 10., 0.], arc: Some(([0.; 3], z, 10., std::f64::consts::FRAC_PI_2)) },
            Piece { a: [0., 10., 0.], b: [-2., 10., 0.], arc: None },
        ];
        let mut roll = 0.;
        let offsets = [[-1., 0.], [1., 0.], [0., 1.]];
        let paths = cores(&path, [x, y], &mut roll, &offsets, 20);
        for (core, r) in paths.iter().zip([9., 11.]) {
            assert!(norm(sub(core[10], scale(unit(add(x, y)), r))) < 1e-10);
        }
        assert!((paths[2][10][2] + 1.).abs() < 1e-10);
        for angle in [3., 3.2] {
            let end = crate::slack::rotate(y, scale(x, -angle));
            let paths = cores(&path, [x, end], &mut roll, &offsets, 20);
            assert!((angle - roll).abs() < 1e-10);
            assert!(norm(sub(paths[1][20], add(path[2].b, end))) < 1e-10);
            assert!(paths[1][10][2] < -0.99);
        }
    }

    #[test]
    fn a_sliding_plug_leaves_the_wire_resting_on_the_bench() {
        let mut g = Graph::new();
        let drive = Drive { var: Var::Param(0), lo: 98., at: 99., hi: 100., tol: (0., 0.) };
        let x = g.var(drive.var);
        let ends = ends(&mut g, x);
        let z = g.var(Var::Z);
        let height = g.constant(25.);
        let bench = g.add(z, height);
        let followed = FREE.follow(&drive, ends.each_ref(), vec![Arc::new(Tape::new(&g, bench))], &Ctx::new(0., vec![99.]), &|| false).unwrap();
        assert_eq!(followed.loaded_at, drive.at);
        assert!(followed.bend >= FREE.kind.bend && followed.off <= OFF);
        let wire = followed.drawn(&mut g, &drive, ends.each_ref(), FREE.cable()).remove(0);
        let side = wire.bows[wire.bows.len() / 2].ends[0][0][1];
        let lowest = wire.bows.iter().map(|p| p.ends[0][0][2]).reduce(|a, b| g.min(a, b)).unwrap();
        let length = wire.bows.iter().fold(g.constant(8.), |a, p| g.add(a, p.arc.length));
        let at = |n, x| eval_point(&Tape::new(&g, n), &Ctx::new(0., vec![x]), [0.; 3]);
        for x in [98., 98.413, 99., 99.52, 100.] {
            assert!(at(side, x).abs() > 25., "the loop stands on edge at {x}");
            let h = at(lowest, x) + 25.;
            assert!((FREE.kind.radius..1.).contains(&h), "{x}: {h}");
            assert!((at(length, x) - FREE.length).abs() <= followed.off);
            assert_eq!(at(wire.leads[1].1[1][0], x), x);
        }
    }

    /// The usual way to wire a turning axis: along it, straight or with a little to spare, in the open and in a hollow shaft.
    #[test]
    fn a_wire_on_the_line_its_end_turns_about_is_followed() {
        for (hollow, slack) in [(false, 0.), (false, 0.001), (false, 0.02), (false, 1.), (true, 0.), (true, 0.02), (true, 1.)] {
            let mut g = Graph::new();
            let drive = Drive { var: Var::Param(0), lo: -1.5, at: 0., hi: 1.5, tol: (0., 0.) };
            let (turn, far, zero) = (g.var(drive.var), g.constant(100.), g.constant(0.));
            let mut ends = ends(&mut g, far);
            let [cos, sin] = [UnOp::Cos, UnOp::Sin].map(|op| g.un(op, turn));
            let [at, exit, _] = ends[1].nodes;
            ends[1] = End::new(&g, [at, exit, [zero, cos, sin]], 4.);
            let [y, z] = [Var::Y, Var::Z].map(|v| g.var(v));
            let (yy, zz, bore) = (g.mul(y, y), g.mul(z, z), g.constant(1.5));
            let rr = g.add(yy, zz);
            let r = g.un(UnOp::Sqrt, rr);
            let shaft = g.sub(bore, r);
            let fields = if hollow { vec![Arc::new(Tape::new(&g, shaft))] } else { vec![] };
            let free = Free { length: 100. + slack, ..FREE };
            let followed = free.follow(&drive, ends.each_ref(), fields, &Ctx::new(0., vec![0.]), &|| false);
            let followed = followed.unwrap_or_else(|e| panic!("hollow {hollow}, {slack} to spare: {e:?}"));
            assert!(followed.bend >= FREE.kind.bend && followed.off <= OFF);
        }
    }

    // The five together used to move 28 mm when asked again at the
    // same pose. The first rest had stopped in the middle of a fall.
    #[test]
    fn a_row_on_the_bench_stays_put_when_the_plug_stays_put() {
        let mut g = Graph::new();
        let x = g.var(Var::Param(0));
        let z = g.var(Var::Z);
        let height = g.constant(25.);
        let bench = g.add(z, height);
        let free = Free { count: 5, pitch: 2.54, ..FREE };
        let mut live = free.live(ends(&mut g, x), vec![Arc::new(Tape::new(&g, bench))]);
        for x in [98., 98., 98.001] {
            let paths = live.estimate(&Ctx::new(0., vec![x]), &|| false).unwrap();
            assert_eq!(paths.len(), free.count);
            for (i, path) in paths.iter().enumerate() {
                let y = (i as f64 - 2.) * free.pitch;
                assert_eq!(path.last().unwrap().b, [x, y, 0.]);
                assert!(path.iter().any(|p| (p.a[1] - y).abs() > 25.));
                assert!((path_length(path) - free.length).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn two_wires_balanced_one_above_the_other_are_not_a_stable_rest() {
        let mut g = Graph::new();
        let drive = Drive { var: Var::Param(0), lo: 60., hi: 120., at: 120., tol: (0., 0.) };
        let x = g.var(drive.var);
        let upper = ends(&mut g, x);
        let lower = upper.each_ref().map(|e| {
            let mut n = e.nodes;
            n[0][2] = g.constant(-2.54);
            End::new(&g, n, e.lead)
        });
        let runs = [&upper, &lower].map(|p| Run { ends: p.each_ref(), kind: FREE.kind, length: FREE.length });
        let ctx = Ctx::new(0., vec![drive.at]);
        // The pins stay apart, but the upper sag lies over the lower.
        // Checking the swept boxes must still bring the walks together.
        assert_eq!(pin_groups(&runs, &drive, &ctx, 0.), [vec![0], vec![1]]);
        let lost = follow_runs(&runs, &drive, vec![], &ctx, FREE.down, 0., &[], &|| false).unwrap_err();
        assert_eq!(lost.runs, [0, 1]);
        assert!(matches!(lost.why, Unsettled::Unknown { what: Unproven::Rest(_), .. }), "{lost:?}");
    }

    // The plug reaches 100 either on first laying the wire or by
    // sliding there. Static friction holds the first loop further up.
    #[test]
    fn friction_keeps_two_rests_at_the_same_plugs() {
        let mut g = Graph::new();
        let drive = Drive { var: Var::Param(0), lo: 96., hi: 100., at: 96., tol: (0., 0.) };
        let x = g.var(drive.var);
        let ends = ends(&mut g, x);
        let z = g.var(Var::Z);
        let height = g.constant(28.);
        let bench = g.add(z, height);
        let router = Router { fields: vec![Arc::new(Tape::new(&g, bench))], ctx: Ctx::new(0., vec![96.]), radius: FREE.kind.radius, gap: 0., bend: FREE.kind.bend, by_solid: true };
        let run = Run { ends: ends.each_ref(), kind: FREE.kind, length: FREE.length };
        let walk = Walk::new(&router, &drive, &[run], FREE.down, None, &|| false);
        let side = |s: &Step| s.rest.points[0].iter().map(|p| p[1].abs()).fold(0., f64::max);
        let laid = walk.step(100., None).unwrap();
        let mut slid = walk.step(96., None).unwrap();
        for x in [97., 98., 99., 100.] {
            slid = walk.step(x, Some(&slid)).unwrap();
        }
        assert!(side(&slid) - side(&laid) > 5., "laid {}, slid {}", side(&laid), side(&slid));
    }

    // On the larger steps friction holds it up. Finer steps let it
    // fall over, ending more than 20 mm from the first walk.
    #[test]
    fn a_fall_missed_by_large_steps_is_not_drawn_as_a_smooth_rest() {
        let mut g = Graph::new();
        let drive = Drive { var: Var::Param(0), lo: 100., at: 104., hi: 108., tol: (0., 0.) };
        let x = g.var(drive.var);
        let ends = ends(&mut g, x);
        let z = g.var(Var::Z);
        let height = g.constant(32.);
        let bench = g.add(z, height);
        let lost = FREE.follow(&drive, ends.each_ref(), vec![Arc::new(Tape::new(&g, bench))], &Ctx::new(0., vec![104.]), &|| false).unwrap_err();
        assert!(matches!(lost, Unsettled::Unknown { at, what: Unproven::Rest(0) } if (100. ..104.).contains(&at)), "{lost:?}");
    }

    // The whole loop goes round a far axis, five turns in a minute, and keeps its shape: 7 mm at a time in the least steps of so long a motion.
    #[test]
    fn a_loop_carried_round_whole_does_not_jump() {
        let mut g = Graph::new();
        let drive = Drive { var: Var::T, lo: 0., at: 0., hi: 60., tol: (0., 0.) };
        let (t, half, zero) = (g.var(Var::T), g.constant(0.5), g.constant(0.));
        let turned = g.mul(t, half);
        let (cos, sin) = (g.un(UnOp::Cos, turned), g.un(UnOp::Sin, turned));
        let [plus, minus] = [1., -1.].map(|v| g.constant(v));
        let mut end = |r: f64, out: NodeId| {
            let r = g.constant(r);
            let at = [g.mul(r, cos), g.mul(r, sin), zero];
            let exit = [g.mul(out, cos), g.mul(out, sin), zero];
            let less = g.mul(minus, sin);
            End::new(&g, [at, exit, [less, cos, zero]], 5.)
        };
        let ports = [end(400., plus), end(500., minus)];
        let followed = FREE.follow(&drive, ports.each_ref(), vec![], &Ctx::new(0., vec![]), &|| false);
        assert!(followed.is_ok(), "{:?}", followed.err());
    }

    // Told from either end, a wire one clamp of which spins about its own exit is as much work: the spin moves none of the loop.
    #[test]
    fn a_clamp_that_spins_does_not_carry_the_loop() {
        let mut g = Graph::new();
        let drive = Drive { var: Var::T, lo: 0., at: 0., hi: 6., tol: (0., 0.) };
        let (t, zero, one) = (g.var(Var::T), g.constant(0.), g.constant(1.));
        let (cos, sin) = (g.un(UnOp::Cos, t), g.un(UnOp::Sin, t));
        let [far, back] = [100., -1.].map(|v| g.constant(v));
        let spins = End::new(&g, [[zero; 3], [one, zero, zero], [zero, cos, sin]], 5.);
        let still = End::new(&g, [[far, zero, zero], [back, zero, zero], [zero, one, zero]], 5.);
        let work = [[&spins, &still], [&still, &spins]].map(|ports| FREE.follow(&drive, ports, vec![], &Ctx::new(0., vec![]), &|| false).unwrap().stretches.len());
        assert!(work[0] <= work[1] + work[1] / 4, "{work:?}");

        // Both spin about a slanted axis. Turning the exit about
        // itself keeps its direction, up to rounding.
        let rest = g.sub(one, cos);
        let [x, y] = [0.6, 0.8].map(|n| g.constant(n));
        let [u, v] = [x, y].map(|k| {
            let (a, b) = (g.mul(k, cos), g.mul(k, rest));
            g.add(a, b)
        });
        let [p, q] = [60., 80.].map(|n| g.constant(n));
        let vy = g.mul(y, sin);
        let row = [g.neg(vy), g.mul(x, sin), cos];
        let a = End::new(&g, [[zero; 3], [u, v, zero], row], 5.);
        let back = [g.neg(u), g.neg(v), zero];
        let b = End::new(&g, [[p, q, zero], back, row], 5.);
        let both = FREE.follow(&drive, [&a, &b], vec![], &Ctx::new(0., vec![]), &|| false).unwrap();
        assert_eq!(both.stretches.len(), 1);
    }

    #[test]
    fn a_short_slide_starts_and_stops_in_both_directions_from_load() {
        let mut g = Graph::new();
        let drive = Drive { var: Var::T, lo: -1., at: 0., hi: 1., tol: (0., 0.) };
        let t = g.var(Var::T);
        let distance = g.un(UnOp::Abs, t);
        let [at, width, zero, speed, start] = [0.37, 0.025, 0., 160., 100.].map(|x| g.constant(x));
        let u = g.sub(distance, at);
        let u = g.bin(BinOp::Max, u, zero);
        let u = g.bin(BinOp::Min, u, width);
        let dx = g.mul(speed, u);
        let x = g.add(start, dx);
        let ports = ends(&mut g, x);
        let run = Run { ends: ports.each_ref(), kind: FREE.kind, length: FREE.length };
        let ctx = Ctx::new(0., vec![]);
        let joins = [-0.395, -0.37, 0.37, 0.395];
        let path = follow_runs(&[run], &drive, vec![], &ctx, FREE.down, 0., &joins, &|| false).unwrap().remove(0);
        assert!(path.off <= OFF);
        for u in joins {
            assert!(path.stretches.iter().any(|s| s.a == u));
        }

        // Without a known join this short stretch straddles the start
        // of the slide. A single fit misses the length allowance.
        let router = router(vec![], &ctx, 0.);
        let walk = Walk::new(&router, &drive, &[run], FREE.down, None, &|| false);
        let mut start = walk.step(0.3671875, None).unwrap();
        let mut fits = Vec::new();
        let mut shown = Shown::NONE;
        walk.advance(&mut start, 0.375, &mut fits, STRETCHES, &mut shown).unwrap();
        assert!(fits.len() > 1);
        assert!(shown.off <= OFF);
    }

    #[test]
    fn a_gap_counts_every_part_the_wire_can_still_reach() {
        let mut g = Graph::new();
        let x = g.constant(100.);
        let ends = ends(&mut g, x);
        let line = Line { ends: ends.each_ref(), radius: FREE.kind.radius, length: FREE.length, bend: FREE.kind.bend, offset: 0. };
        let ctx = Ctx::new(0., vec![]);
        let possible = Possible::of(&line, &ctx, 0.);
        // A bend through (50, 40, 0) fits in 130 mm. The corner at
        // (108, 33, 0) is inside the box but outside the ellipsoid.
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let (a, b) = (g.constant(108.), g.constant(33.));
        let (end, side) = (g.sub(a, x), g.sub(b, y));
        let corner = g.max(end, side);
        assert!(possible.room[0].hi > 108. && possible.room[1].hi > 40.);
        assert!(possible.clear(&Tape::new(&g, corner), &ctx));
        assert!(!possible.clear(&Tape::new(&g, side), &ctx));
    }

    #[test]
    fn a_disputed_rest_between_two_jumps_leaves_one_gap() {
        let mut g = Graph::new();
        let x = g.constant(100.);
        let ends = ends(&mut g, x);
        let run = Run { ends: ends.each_ref(), kind: FREE.kind, length: FREE.length };
        let drive = Drive { var: Var::T, lo: 0., at: 0., hi: 1., tol: (0., 0.) };
        let router = router(vec![], &Ctx::new(0., vec![]), 0.);
        let walk = Walk::new(&router, &drive, &[run], FREE.down, None, &|| false);
        let fit = |from, to, at| Portion::Fit { from, to, disagreement: Some(Unsettled::Unknown { at, what: Unproven::Rest(0) }) };
        let mut portions = vec![fit(0., 0.25, 0.24)];
        walk.gap(0, 0.25, 0.3, &mut portions);
        portions.push(fit(0.3, 0.35, 0.32));
        walk.gap(0, 0.35, 0.4, &mut portions);
        assert!(matches!(portions[..], [Portion::Fit { to: 0.24, .. }, Portion::Gap { from: 0.24, to: 0.4, .. }]));
    }

    #[test]
    fn a_jump_is_located_instead_of_drawing_across_it() {
        let mut g = Graph::new();
        let drive = Drive { var: Var::T, lo: 0., at: 0., hi: 1., tol: (0., 0.) };
        let t = g.var(Var::T);
        let when = g.constant(0.37);
        let switch = g.sub(t, when);
        let (a, b) = (g.constant(100.), g.constant(97.));
        let x = g.select(switch, a, b);
        let ports = ends(&mut g, x);
        let lost = FREE.follow(&drive, ports.each_ref(), vec![], &Ctx::new(0., vec![]), &|| false).unwrap_err();
        assert!(matches!(lost, Unsettled::Jump { loaded_at, wire: 0, from, to } if loaded_at == drive.at && from <= 0.37 && to >= 0.37 && to - from <= NARROW), "{lost:?}");

        // Knowing the switch must not let the far side start from a fresh rest.
        let run = Run { ends: ports.each_ref(), kind: FREE.kind, length: FREE.length };
        let lost = follow_runs(&[run], &drive, vec![], &Ctx::new(0., vec![]), FREE.down, 0., &[0.37], &|| false).unwrap_err();
        assert!(matches!(lost.why, Unsettled::Jump { from, to, .. } if from <= 0.37 && to >= 0.37 && to - from <= NARROW), "{lost:?}");
        assert!(
            matches!(lost.portions.as_slice(), [
            Portion::Fit {from: 0., to:a, disagreement: None},
            Portion::Gap {wire:0, from:b, to:c, parts, wires},
            Portion::Fit {from:d, to:1., disagreement: None},
        ] if a == b && c == d && a < c && parts.is_empty() && wires.is_empty()),
            "{lost:?}"
        );
    }

    #[test]
    fn the_same_sweep_at_different_times_and_a_crossing_between_fit_nodes() {
        let mut g = Graph::new();
        let drive = Drive { var: Var::T, lo: 0., at: 0., hi: 1., tol: (0., 0.) };
        let ctx = Ctx::new(0., vec![]);
        let router = router(vec![], &ctx, 0.);
        let [x, spacing, across] = [100., 15., 43.].map(|v| g.constant(v));
        let t = g.var(Var::T);
        let y = g.mul(x, t);
        let ports = [y, g.add(y, spacing), g.sub(across, y)].map(|at| {
            ends(&mut g, x).map(|e| {
                let mut n = e.nodes;
                n[0][1] = at;
                End::new(&g, n, e.lead)
            })
        });
        let runs = ports.each_ref().map(|p| Run { ends: p.each_ref(), kind: FREE.kind, length: FREE.length });
        let walk = |i| Walk::new(&router, &drive, &[runs[i]], FREE.down, None, &|| false);
        let (first, room) = walk(0).solve(&[]).unwrap();
        for i in [1, 2] {
            assert_eq!(pin_groups(&[runs[0], runs[i]], &drive, &ctx, 0.).len(), 2);
            let (other, swept) = walk(i).solve(&[0.25, 0.6]).unwrap();
            assert!(overlaps(&room, &swept));
            assert_eq!(separate([(&walk(0).proof, &first), (&walk(i).proof, &other)], &|| false), i == 1);
        }
    }

    #[test]
    fn mixed_runs_keep_their_own_leads_and_cut_lengths() {
        let mut g = Graph::new();
        let u = g.var(Var::T);
        let x = g.constant(100.);
        let x = g.add(x, u);
        let drive = Drive { var: Var::T, lo: 0., at: 0., hi: 1., tol: (0., 0.) };
        let ctx = Ctx::new(0., vec![]);
        let ports = [(0., 4.), (200., 4.), (2.54, 5.)].map(|(y, lead)| {
            let offset = g.constant(y);
            let side = g.add(offset, u);
            ends(&mut g, x).map(|e| {
                let mut n = e.nodes;
                n[0][1] = side;
                End::new(&g, n, lead)
            })
        });
        let big = Kind { radius: 0.8, bend: 5., weight: 6., ei: 420. };
        let runs: Vec<_> = ports.iter().enumerate().map(|(i, p)| Run { ends: p.each_ref(), kind: if i == 2 { big } else { FREE.kind }, length: 116. + i as f64 * 2. }).collect();
        assert_eq!(pin_groups(&runs, &drive, &ctx, 0.), [vec![0, 2], vec![1]]);
        let paths = follow_runs(&runs, &drive, vec![], &ctx, FREE.down, 0., &[], &|| false).unwrap();
        for (run, answer) in runs.iter().zip(&paths) {
            assert_eq!(answer.length, run.length);
            assert!(answer.bend >= run.kind.bend);
            let wire = run.drawn(&mut g, &drive, answer);
            let length = wire.bows.iter().fold(g.constant(2. * run.ends[0].lead), |sum, b| g.add(sum, b.arc.length));
            let ctx = Ctx::new(0.371, vec![]);
            let at = |n| eval_point(&Tape::new(&g, n), &ctx, [0.; 3]);
            assert!((at(length) - run.length).abs() <= answer.off);
            assert_eq!(at(wire.bows[0].ends[0][0][0]), run.ends[0].lead);
            assert_eq!(at(wire.bows[0].ends[0][0][1]), run.ends[0].port(&ctx).point[1]);
        }
        // The first and last leads are closer than their radii plus
        // this gap. The middle entry lies outside both swept boxes.
        let tight = router(vec![], &ctx, 1.2);
        let walk = Walk::new(&tight, &drive, &[runs[0], runs[2]], FREE.down, None, &|| false);
        let mut s = paths[0].stretches[0].clone();
        let other = &paths[2].stretches[0];
        assert_eq!((s.a, s.b), (other.a, other.b));
        s.wires.push(other.wires[0].clone());
        assert!(matches!(walk.proof.prove(&s), Err(Miss { what: Unproven::Wires, .. })));

        // A bad fit belongs to one wire even in a coupled walk.
        let mut short = s.clone();
        short.wires[1][0][0] += 1.;
        assert!(matches!(walk.proof.prove(&short), Err(Miss { what: Unproven::Fit(Some(1)), .. })));

        // A lead laid earlier sweeps across them between the fit nodes.
        let y = g.var(Var::Y);
        let z = g.var(Var::Z);
        let crossing = g.constant(0.37);
        let offset = g.sub(u, crossing);
        let speed = g.constant(1000.);
        let side = g.mul(offset, speed);
        let dy = g.sub(y, side);
        let yy = g.un(UnOp::Square, dy);
        let zz = g.un(UnOp::Square, z);
        let d = g.add(yy, zz);
        let distance = g.un(UnOp::Sqrt, d);
        let radius = g.constant(0.63);
        let field = g.sub(distance, radius);
        let far = g.constant(1e6);
        let laid = router(vec![Arc::new(Tape::new(&g, far)), Arc::new(Tape::new(&g, field))], &ctx, 0.);
        let walk = Walk::new(&laid, &drive, &[runs[0], runs[2]], FREE.down, None, &|| false);
        assert!(matches!(walk.proof.prove(&s), Err(Miss { at, what: Unproven::Part { wire: 0, part: 1 } }) if (0.36..0.38).contains(&at)));
    }

    #[test]
    fn two_makes_move_together_and_only_the_taut_wire_is_released() {
        let mut g = Graph::new();
        let x = g.var(Var::Param(0));
        let a = ends(&mut g, x);
        let y = g.var(Var::Param(1));
        let b = ends(&mut g, y).map(|e| {
            let mut n = e.nodes;
            n[0][1] = g.constant(3.);
            End::new(&g, n, 5.)
        });
        let other = Kind { radius: 0.8, bend: 5., weight: 6., ei: 420. };
        let runs = [Run { ends: a.each_ref(), kind: FREE.kind, length: FREE.length }, Run { ends: b.each_ref(), kind: other, length: 144. }];
        let mut live = live_runs(&runs, vec![], FREE.down, 0.);
        assert_eq!(live.radii().collect::<Vec<_>>(), [FREE.kind.radius, other.radius]);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        for (x, y) in [(129., 117.), (130., 118.), (129., 119.)] {
            let paths = pool.install(|| live.estimate(&Ctx::new(0., vec![x, y]), &|| pool.current_thread_index().is_none())).unwrap();
            for (i, path) in paths.iter().enumerate() {
                assert!((path_length(path) - runs[i].length).abs() < 1e-6);
                assert_eq!(path.last().unwrap().b[0], [x, y][i]);
            }
        }
    }

    #[test]
    fn an_interrupted_drag_still_draws_the_new_pose_at_its_cut_length() {
        let mut g = Graph::new();
        let x = g.var(Var::Param(0));
        let ends = ends(&mut g, x);
        let mut live = FREE.live(ends.clone(), vec![]);
        live.estimate(&Ctx::new(0., vec![100.]), &|| false).unwrap();
        for x in [120., 90., 130.] {
            let (paths, settled) = live.drag(&Ctx::new(0., vec![x]), &|| true).unwrap();
            assert!(!settled);
            assert_eq!(paths[0].last().unwrap().b, [x, 0., 0.]);
            assert!((path_length(&paths[0]) - FREE.length).abs() < 1e-6);
        }
        let ctx = Ctx::new(0., vec![102.]);
        let (paths, settled) = live.drag(&ctx, &|| false).unwrap();
        assert!(settled);
        assert!((path_length(&paths[0]) - FREE.length).abs() < 1e-6);
        assert!(matches!(live.drag(&Ctx::new(0., vec![180.]), &|| true), Err(Trouble::Short(..))));
        let released = live.estimate(&ctx, &|| false).unwrap();
        let fresh = FREE.live(ends, vec![]).estimate(&ctx, &|| false).unwrap();
        assert!(released[0].iter().map(|p| p.a).eq(fresh[0].iter().map(|p| p.a)));
    }

    /// A jump the last rest does not lead to: it lies there all the same, as it would had it been asked of that pose first,
    /// and so does what is asked after.
    #[test]
    fn a_wire_that_a_jump_loses_is_laid_afresh() {
        let mut g = Graph::new();
        let [zero, one] = [0., 1.].map(|v| g.constant(v));
        let p: [NodeId; 4] = std::array::from_fn(|k| g.var(Var::Param(k as u32)));
        let ends = [[[zero; 3], [one, zero, zero]], [[p[0], p[1], zero], [p[2], p[3], zero]]].map(|[at, exit]| End::new(&g, [at, exit, [zero, zero, one]], 4.));
        // Out at an angle, so far, and its lead at another.
        let pose = |(at, way, out): (f64, f64, f64)| {
            let [(y, x), (v, u)] = [at, way].map(|a: f64| libm::sincos(a.to_radians()));
            Ctx::new(0., vec![out * x, out * y, u, v])
        };
        for (bend, from, to) in [(6., (135., 255., 60.), (135., 240., 40.)), (6., (255., 180., 80.), (285., 180., 80.)), (10., (345., 345., 70.), (330., 0., 40.))] {
            let free = Free { kind: Kind { radius: 1.8, bend, ei: 2000., weight: 20. }, length: 120., ..FREE };
            let mut live = free.live(ends.clone(), vec![]);
            for at in [from, to, from] {
                let path = live.estimate(&pose(at), &|| false).unwrap_or_else(|e| panic!("{from:?} to {to:?}, at {at:?}: {e:?}")).remove(0);
                assert!((path_length(&path) - free.length).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn a_skipped_half_turn_carries_the_whole_loop_with_its_clamps() {
        let mut g = Graph::new();
        let x = g.constant(100.);
        let side = g.var(Var::Param(0));
        let ends = ends(&mut g, x).map(|e| {
            let mut nodes = e.nodes;
            nodes[2][1] = side;
            End::new(&g, nodes, 4.)
        });
        let mut live = FREE.live(ends, vec![]);
        let pose = Ctx::new(0., vec![1.]);
        live.estimate(&pose, &|| false).unwrap();
        let before = live.drag(&pose, &|| true).unwrap().0;
        let (after, settled) = live.drag(&Ctx::new(0., vec![-1.]), &|| true).unwrap();
        assert!(!settled);
        assert!(before[0].iter().any(|p| p.a[2] < -1.));
        for (p, q) in before[0].iter().zip(&after[0]) {
            assert!(norm(sub(q.a, [p.a[0], -p.a[1], -p.a[2]])) < 1e-6);
        }
    }

    #[test]
    fn two_sliders_can_pull_a_run_taut_then_let_it_hang_again() {
        let mut g = Graph::new();
        let x = g.var(Var::Param(0));
        let y = g.var(Var::Param(1));
        let [a, b] = ends(&mut g, x);
        let mut nodes = b.nodes;
        nodes[0][1] = y;
        let ends = [a, End::new(&g, nodes, 4.)];
        let ctx = Ctx::new(0., vec![]).with_band(0, (90., 120.)).with_band(1, (0., 40.));
        let travel = FREE.travel(ends.each_ref(), &ctx);
        assert!(matches!(travel.reach, Reach::Covers));
        let shorter = Free { length: 126., ..FREE }.travel(ends.each_ref(), &ctx);
        assert!(matches!(shorter.reach, Reach::Short { wire: 0, at, by } if at.params == [120., 40.] && by > 0.));
        let stale = Ctx::new(0., vec![100.]);
        assert!(matches!(FREE.travel(ends.each_ref(), &stale).reach, Reach::Unknown));
        let mut live = FREE.live(ends, vec![]);
        assert!(matches!(live.estimate(&stale, &|| false), Err(Trouble::Missing(1))));
        for (x, y) in [(100., 0.), (101., 1.), (180., 1.), (102., 2.), (130., 0.), (120., 0.)] {
            let paths = live.estimate(&Ctx::new(0., vec![x, y]), &|| false);
            if x == 180. {
                assert!(matches!(paths, Err(Trouble::Short(..))));
                continue;
            }
            let path = paths.unwrap().remove(0);
            assert_eq!(path.last().unwrap().b, [x, y, 0.]);
            assert!((path_length(&path) - FREE.length).abs() < 1e-6);
            if x < 130. {
                assert!(path.iter().any(|p| p.a[2] < -1.));
            }
        }
    }

    #[test]
    fn a_moving_bench_lifts_the_wire_even_when_its_plugs_stand_still() {
        let mut g = Graph::new();
        let x = g.var(Var::Param(0));
        let z = g.var(Var::Z);
        let height = g.var(Var::Param(1));
        let bench = g.add(z, height);
        let mut live = FREE.live(ends(&mut g, x), vec![Arc::new(Tape::new(&g, bench))]);
        for h in [25., 24.5, 24., 23.5] {
            let path = live.estimate(&Ctx::new(0., vec![99., h]), &|| false).unwrap().remove(0);
            let gap = path.iter().map(|p| p.a[2] + h).fold(f64::INFINITY, f64::min);
            assert!((0.5..1.).contains(&gap), "{gap}");
        }
    }

    #[test]
    fn covering_the_chord_can_still_leave_no_room_to_turn() {
        let mut g = Graph::new();
        let x = g.var(Var::Param(0));
        let mut v = |p: V3| p.map(|x| g.constant(x));
        let a = [v([0.; 3]), v([0., 0., 1.]), v([0., 1., 0.])];
        let mut b = a;
        b[0][0] = x;
        let ends = [a, b].map(|n| End::new(&g, n, 4.));
        let ctx = Ctx::new(0., vec![]).with_band(0, (90., 121.));
        let travel = FREE.travel(ends.each_ref(), &ctx);
        assert!(matches!(travel.reach, Reach::Covers));
        assert!(matches!(travel.tight_bend, Some((0, at)) if at.params == [121.]));
    }

    #[test]
    fn a_shortage_between_corners_and_a_shared_translation() {
        let mut g = Graph::new();
        let t = g.var(Var::T);
        let x = g.var(Var::Param(0));
        let s = g.un(UnOp::Sin, t);
        let d = g.constant(15.);
        let wave = g.mul(d, s);
        let offset = g.constant(120.);
        let run = g.add(offset, wave);
        let shifted = g.add(run, x);
        let [a, b] = ends(&mut g, shifted);
        let mut nodes = a.nodes;
        nodes[0][0] = x;
        let ends = [End::new(&g, nodes, 4.), b];
        let ctx = Ctx { t_span: Some((0., std::f64::consts::TAU)), ..Ctx::new(0., vec![]).with_band(0, (0., 20.)) };
        let travel = FREE.travel(ends.each_ref(), &ctx);
        assert!(matches!(travel.reach, Reach::Short { at, .. } if 120. + 15. * libm::sin(at.t) > 130.));
        let reaches = Free { length: 140., ..FREE }.travel(ends.each_ref(), &ctx);
        assert!(matches!(reaches.reach, Reach::Covers));
    }
}
