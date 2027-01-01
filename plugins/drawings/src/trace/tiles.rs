//! A part's picture cut into tiles, each tile's column of depth into slabs judged by interval
//! arithmetic: all air, all material, or the tape narrowed to what can matter there.

use super::root::rate_along;
use super::{Camera, Crossing};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval_grad, eval_interval_in};
use ink_core::interval::I;
use ink_core::tape::{BOTH, Op, Tape};
use rayon::prelude::*;
use std::cell::Cell;
use std::sync::{Arc, Mutex, OnceLock};

/// A tape this short is cheaper to run along a whole slab than to narrow further.
const SHORT: usize = 40;

/// A part's tape narrowed over a box of the model: its field exactly, there and only there.
/// A real part's whole tape may be hundreds of times longer (a plate's 21,900 instructions,
/// its tiles' 35 to 90), so whatever can be judged inside a box is judged by its own.
pub(super) struct Narrow {
    pub(super) tape: Arc<Tape>,
    pub(super) bx: [I; 3],
    /// Where the tape reads only the depth along an axis-aligned view, what every ray through
    /// the slab finds alike (`Tracer::cast_part`): the rays of a tile seeing a face square-on
    /// trace one function of depth, value for value.
    pub(super) alike: Option<Alike>,
}

/// What the first ray through a slab whose tape reads only the depth found, for those after it
/// that start it alike (`Found::key`); None where it found it by a step the picture's position
/// could change (`Tracer::cast_part`).
#[derive(Default)]
pub(super) struct Alike(pub(super) OnceLock<Option<Found>>);

pub(super) struct Found {
    /// The value the slab was entered with, the sign of the ray's origin along the view, and
    /// whether rays stop at what is seen.
    pub(super) key: (u64, u64, bool),
    /// The value where the slab ends, and the crossings found in it.
    pub(super) fb: f64,
    pub(super) crossings: Vec<Crossing>,
}

/// Whether a tape seen through `cam` reads only the depth: the camera looks along an axis, and
/// what the tape's value depends on reads no axis of the picture, nor a point's place any other
/// way (a read's form over x, y and z; a corner's reach). Then its value, gradient and intervals
/// along any ray through a slab are those along any other, for the same depths.
///
/// A profile's Lipschitz promise names its frame, whose coordinates may be the picture's axes
/// though the value promised does not read them: a frame is worth 0 and its gradient is 0, and
/// an interval reads only how wide its coordinates are and how far from their middle. Along a
/// ray a picture axis read straight (`Var`) is a point, exact and of unit slope, whichever ray
/// it is; a frame over anything computed from one (a moved profile's `x - 56`, rounded or not by
/// where the ray is) is not taken to read only the depth.
pub(super) fn depth_only(tape: &Tape, cam: &Camera) -> bool {
    let axis = match cam.d.iter().filter(|x| **x != 0.0).count() {
        1 => cam.d.iter().position(|x| *x != 0.0).unwrap(),
        _ => return false,
    };
    if !tape.jumps.is_empty() {
        return false;
    }
    let (mut reads, mut straight) = DEPTH_ONLY_SCRATCH.with(Cell::take);
    reads.clear();
    reads.resize(tape.nslots, false);
    straight.clear();
    straight.resize(tape.nslots, false);
    let mut ok = true;
    for ins in &tape.code {
        let (args, n) = ins.args();
        let arg = |k: usize| args[k] as usize;
        let any = (0..n).any(|k| reads[arg(k)]);
        let (r, s) = match ins.op {
            Op::Var(v) => {
                let picture = v.axis().is_some_and(|k| k != axis);
                (picture, picture)
            }
            Op::Read | Op::CornerReach(..) => {
                ok = false;
                break;
            }
            Op::Frame if (0..n).all(|k| !reads[arg(k)] || straight[arg(k)]) => (false, false),
            Op::Frame => {
                ok = false;
                break;
            }
            // Its value is its first argument's; its bound, its frame's and slope's.
            Op::Lipschitz if reads[arg(1)] => {
                ok = false;
                break;
            }
            Op::Lipschitz => (reads[arg(0)], false),
            _ => (any, false),
        };
        reads[ins.out as usize] = r;
        straight[ins.out as usize] = s;
    }
    let out = ok && !reads[tape.out_slot()];
    if reads.capacity() <= 65536 {
        DEPTH_ONLY_SCRATCH.with(|c| c.set((reads, straight)));
    }
    out
}

impl Narrow {
    pub(super) fn holds(&self, w: V3) -> bool {
        (0..3).all(|k| self.bx[k].lo <= w[k] && w[k] <= self.bx[k].hi)
    }
}

pub(super) enum Kind {
    Empty,
    Full,
    /// Undecided: the tape narrowed to the slab, and the bounds of the field's rate of change
    /// along the view over it (unbounded where the kernel proves none).
    Mixed(Narrow, I),
}

pub(super) struct Slab {
    pub(super) t0: f64,
    pub(super) t1: f64,
    pub(super) kind: Kind,
}

/// A tile's column of depth: the tape narrowed to it, and its slabs.
pub(super) struct Column {
    pub(super) whole: Narrow,
    pub(super) slabs: Vec<Slab>,
}

/// A slab in a lazy `first_only` column: subdivided only when a ray actually reaches `t0 <= limit`.
struct LazySlab {
    t0: f64,
    t1: f64,
    // Only the OnceLock initializer touches this. Keep the parent tape until the
    // first visit, then let just the children or mixed leaf own what they need.
    input: Mutex<Option<Arc<Tape>>>,
    state: OnceLock<SlabState>,
}

enum SlabState {
    Leaf(Kind),
    Split(Box<[LazySlab; 2]>),
}

impl LazySlab {
    fn pending(tape: Arc<Tape>, t0: f64, t1: f64) -> Self {
        Self { t0, t1, input: Mutex::new(Some(tape)), state: OnceLock::new() }
    }

    fn from_judged(j: Judged, ctx: &Ctx, cam: &Camera, a: (f64, f64), b: (f64, f64), least: f64) -> Self {
        let t = j.t;
        let state = OnceLock::new();
        let _ = state.set(resolve_judged(j, ctx, cam, a, b, least));
        Self { t0: t.0, t1: t.1, input: Mutex::new(None), state }
    }

    fn visit(&self, ctx: &Ctx, cam: &Camera, a: (f64, f64), b: (f64, f64), least: f64, limit: f64, f: &mut impl FnMut(f64, f64, &Kind) -> bool) -> bool {
        if self.t0 > limit {
            return false;
        }
        let state = self.state.get_or_init(|| {
            // Another ray can retry if judging unwinds. Leave the input intact until resolution succeeds.
            let mut input = self.input.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let tape = input.as_ref().expect("pending lazy slab has tape");
            let j = Judged::new(tape, ctx, cam, a, b, (self.t0, self.t1), least);
            let state = resolve_judged(j, ctx, cam, a, b, least);
            *input = None;
            state
        });
        match state {
            SlabState::Leaf(kind) => f(self.t0, self.t1, kind),
            SlabState::Split(kids) => kids[0].visit(ctx, cam, a, b, least, limit, f) && kids[1].visit(ctx, cam, a, b, least, limit, f),
        }
    }

    /// Look up the already-initialized leaf slab holding depth `t`, without forcing unvisited work.
    fn mixed_at_cached(&self, t: f64, w: V3) -> Option<&Narrow> {
        if t < self.t0 || t > self.t1 {
            return None;
        }
        match self.state.get()? {
            SlabState::Leaf(Kind::Mixed(near, _)) if near.holds(w) => Some(near),
            SlabState::Leaf(_) => None,
            SlabState::Split(kids) => {
                if t <= kids[0].t1 {
                    kids[0].mixed_at_cached(t, w).or_else(|| kids[1].mixed_at_cached(t, w))
                } else {
                    kids[1].mixed_at_cached(t, w)
                }
            }
        }
    }
}

struct LazyColumn {
    whole: Narrow,
    a: (f64, f64),
    b: (f64, f64),
    root: LazySlab,
}

struct LazyBranch {
    narrow: OnceLock<Option<Arc<Tape>>>,
    kids: OnceLock<Box<[LazyBranch; 4]>>,
}

impl LazyBranch {
    fn new() -> Self {
        Self { narrow: OnceLock::new(), kids: OnceLock::new() }
    }
}

struct LazyRoot {
    tape: Arc<Tape>,
    depth: (f64, f64),
    bound: (V3, V3),
    levels: u32,
    root: Option<LazyBranch>,
    /// O(1) direct leaf cache indexed by `iy * nx + ix` (16 bytes per unvisited tile).
    leaves: Vec<OnceLock<Option<Box<LazyColumn>>>>,
}

enum Mode {
    Eager(Vec<Option<Column>>),
    Lazy(LazyRoot),
}

/// One part's tiles: the picture's grid over its box, each tile its column (none where the
/// column is proven empty).
pub(super) struct Tiles {
    pub(super) origin: [f64; 2],
    pub(super) size: f64,
    pub(super) nx: usize,
    pub(super) ny: usize,
    mode: Mode,
}

impl Tiles {
    pub(super) fn empty(origin: [f64; 2], size: f64) -> Tiles {
        Tiles { origin, size, nx: 0, ny: 0, mode: Mode::Eager(Vec::new()) }
    }

    /// `bound` is the part's box, padded: a ray is in air beyond it.
    pub(super) fn new(tape: &Arc<Tape>, ctx: &Ctx, cam: &Camera, lo: [f64; 2], hi: [f64; 2], depth: (f64, f64), bound: (V3, V3), size: f64) -> Tiles {
        let nx = (((hi[0] - lo[0]) / size).ceil() as usize).max(1);
        let ny = (((hi[1] - lo[1]) / size).ceil() as usize).max(1);
        let levels = (nx.max(ny) as f64).log2().ceil() as u32;
        let mut tiles = Tiles { origin: lo, size, nx, ny, mode: Mode::Eager(Vec::new()) };
        let found = tiles.descend(tape, ctx, cam, depth, bound, [0, 0], levels);
        let mut grid: Vec<Option<Column>> = (0..nx * ny).map(|_| None).collect();
        for (i, column) in found {
            grid[i] = Some(column);
        }
        tiles.mode = Mode::Eager(grid);
        tiles
    }

    /// Lazy tile quadtree + lazy binary slab tree for `first_only` tracers: does zero eager SDF
    /// narrowing or slab work; occluded tiles and back slabs are never evaluated at all.
    pub(super) fn new_lazy(tape: &Arc<Tape>, lo: [f64; 2], hi: [f64; 2], depth: (f64, f64), bound: (V3, V3), size: f64) -> Tiles {
        let nx = (((hi[0] - lo[0]) / size).ceil() as usize).max(1);
        let ny = (((hi[1] - lo[1]) / size).ceil() as usize).max(1);
        let levels = (nx.max(ny) as f64).log2().ceil() as u32;
        let leaves = (0..nx * ny).map(|_| OnceLock::new()).collect();
        Tiles { origin: lo, size, nx, ny, mode: Mode::Lazy(LazyRoot { tape: tape.clone(), depth, bound, levels, root: (levels > 0).then(LazyBranch::new), leaves }) }
    }

    /// The tile under picture point `p` along axis `k`, where the grid has one.
    #[inline]
    fn index(&self, x: f64, k: usize) -> Option<usize> {
        let i = ((x - self.origin[k]) / self.size).floor();
        (i >= 0.0 && i < [self.nx, self.ny][k] as f64).then_some(i as usize)
    }

    /// Fast O(1) lower bound on depth at `p` for fallback `nearest` when no spatial grid is used.
    pub(super) fn min_depth_at(&self, cam: &Camera, p: [f64; 2]) -> Option<f64> {
        let (ix, iy) = (self.index(p[0], 0)?, self.index(p[1], 1)?);
        match &self.mode {
            Mode::Eager(grid) => {
                let col = grid[iy * self.nx + ix].as_ref()?;
                Some(col.slabs.iter().find(|s| !matches!(s.kind, Kind::Empty)).map_or(f64::INFINITY, |s| s.t0))
            }
            Mode::Lazy(lazy) => {
                if let Some(cached) = lazy.leaves[iy * self.nx + ix].get() {
                    return cached.as_ref().map(|c| c.root.t0);
                }
                let a = (self.origin[0] + ix as f64 * self.size, self.origin[0] + (ix + 1) as f64 * self.size);
                let b = (self.origin[1] + iy as f64 * self.size, self.origin[1] + (iy + 1) as f64 * self.size);
                cam.clip(a, b, lazy.depth, lazy.bound).map(|d| d.0)
            }
        }
    }

    /// Look up the narrowed tape holding world point `w` at picture point `p` and depth `t`,
    /// without forcing unvisited lazy slabs.
    pub(super) fn narrow_at(&self, p: [f64; 2], t: f64, w: V3) -> Option<&Narrow> {
        let (ix, iy) = (self.index(p[0], 0)?, self.index(p[1], 1)?);
        match &self.mode {
            Mode::Eager(grid) => {
                let c = grid[iy * self.nx + ix].as_ref()?;
                let slab = c.slabs.iter().find(|s| s.t0 <= t && t <= s.t1);
                let near = match slab.map(|s| &s.kind) {
                    Some(Kind::Mixed(near, _)) if near.holds(w) => near,
                    _ => &c.whole,
                };
                near.holds(w).then_some(near)
            }
            Mode::Lazy(lazy) => {
                let c = lazy.leaves[iy * self.nx + ix].get()?.as_deref()?;
                if let Some(near) = c.root.mixed_at_cached(t, w) {
                    return Some(near);
                }
                c.whole.holds(w).then_some(&c.whole)
            }
        }
    }

    /// Look up the tightest already-initialized narrowed tape holding `w` (leaf slab, leaf column,
    /// or deepest initialized lazy quadtree ancestor), without triggering any new narrowing work.
    pub(super) fn tape_at(&self, cam: &Camera, p: [f64; 2], t: f64, w: V3) -> Option<&Arc<Tape>> {
        if let Some(near) = self.narrow_at(p, t, w) {
            return Some(&near.tape);
        }
        let Mode::Lazy(lazy) = &self.mode else { return None };
        let (ix, iy) = (self.index(p[0], 0)?, self.index(p[1], 1)?);
        let mut node = lazy.root.as_ref()?;
        let mut best: Option<&Arc<Tape>> = None;
        let mut at = [0usize, 0usize];
        let mut level = lazy.levels;
        let mut cur_depth = lazy.depth;
        while level > 0 {
            let n = 1usize << level;
            let a = (self.origin[0] + at[0] as f64 * self.size, self.origin[0] + (at[0] + n) as f64 * self.size);
            let b = (self.origin[1] + at[1] as f64 * self.size, self.origin[1] + (at[1] + n) as f64 * self.size);
            let Some(depth) = cam.clip(a, b, cur_depth, lazy.bound) else { break };
            let bx = cam.enclosing(a, b, depth);
            if !(0..3).all(|k| bx[k].lo <= w[k] && w[k] <= bx[k].hi) {
                break;
            }
            let Some(Some(sub)) = node.narrow.get() else { break };
            best = Some(sub);
            cur_depth = depth;
            level -= 1;
            if level > 0 {
                let Some(children) = node.kids.get() else { break };
                let h = n / 2;
                let cx = usize::from(ix >= at[0] + h);
                let cy = usize::from(iy >= at[1] + h);
                node = &children[cy * 2 + cx];
                at = [at[0] + cx * h, at[1] + cy * h];
            }
        }
        best
    }

    /// Visit the slabs along the column under `p` in front-to-back order, stopping immediately when
    /// `f(t0, t1, kind)` returns `false` or a lazy slab begins past `limit`. Returns the final
    /// slab end `t1` if any slabs exist in eager mode (unused in `first_only`).
    pub(super) fn visit_slabs(&self, ctx: &Ctx, cam: &Camera, p: [f64; 2], limit: f64, mut f: impl FnMut(f64, f64, &Kind) -> bool) -> Option<f64> {
        let (ix, iy) = (self.index(p[0], 0)?, self.index(p[1], 1)?);
        match &self.mode {
            Mode::Eager(grid) => {
                let col = grid[iy * self.nx + ix].as_ref()?;
                for slab in &col.slabs {
                    if !f(slab.t0, slab.t1, &slab.kind) {
                        break;
                    }
                }
                col.slabs.last().map(|s| s.t1)
            }
            Mode::Lazy(lazy) => {
                let col = self.lazy_column(lazy, ctx, cam, ix, iy, limit)?;
                col.root.visit(ctx, cam, col.a, col.b, self.size, limit, &mut f);
                Some(col.root.t1)
            }
        }
    }

    #[inline]
    fn lazy_column<'a>(&'a self, lazy: &'a LazyRoot, ctx: &Ctx, cam: &Camera, ix: usize, iy: usize, limit: f64) -> Option<&'a LazyColumn> {
        let slot = &lazy.leaves[iy * self.nx + ix];
        if let Some(cached) = slot.get() {
            return cached.as_deref().filter(|c| c.root.t0 <= limit);
        }
        // Fast leaf depth rejection before walking the quadtree at all.
        let a = (self.origin[0] + ix as f64 * self.size, self.origin[0] + (ix + 1) as f64 * self.size);
        let b = (self.origin[1] + iy as f64 * self.size, self.origin[1] + (iy + 1) as f64 * self.size);
        let leaf_depth = cam.clip(a, b, lazy.depth, lazy.bound)?;
        if leaf_depth.0 > limit {
            return None;
        }
        self.init_lazy_leaf(lazy, slot, ctx, cam, ix, iy, a, b, limit)
    }

    #[cold]
    fn init_lazy_leaf<'a>(
        &'a self,
        lazy: &'a LazyRoot,
        slot: &'a OnceLock<Option<Box<LazyColumn>>>,
        ctx: &Ctx,
        cam: &Camera,
        ix: usize,
        iy: usize,
        leaf_a: (f64, f64),
        leaf_b: (f64, f64),
        limit: f64,
    ) -> Option<&'a LazyColumn> {
        let mut cur_tape = &lazy.tape;
        let mut cur_depth = lazy.depth;
        if let Some(mut node) = lazy.root.as_ref() {
            let mut at = [0usize, 0usize];
            let mut level = lazy.levels;
            while level > 0 {
                let n = 1usize << level;
                let a = (self.origin[0] + at[0] as f64 * self.size, self.origin[0] + (at[0] + n) as f64 * self.size);
                let b = (self.origin[1] + at[1] as f64 * self.size, self.origin[1] + (at[1] + n) as f64 * self.size);
                let depth = cam.clip(a, b, cur_depth, lazy.bound)?;
                if depth.0 > limit {
                    return None;
                }
                let sub = node.narrow.get_or_init(|| narrowed(cur_tape, ctx, cam.enclosing(a, b, depth), false)).as_ref()?;
                cur_tape = sub;
                cur_depth = depth;
                level -= 1;
                if level > 0 {
                    let h = n / 2;
                    let cx = usize::from(ix >= at[0] + h);
                    let cy = usize::from(iy >= at[1] + h);
                    let children = node.kids.get_or_init(|| Box::new(std::array::from_fn(|_| LazyBranch::new())));
                    node = &children[cy * 2 + cx];
                    at = [at[0] + cx * h, at[1] + cy * h];
                }
            }
        }
        let depth = cam.clip(leaf_a, leaf_b, cur_depth, lazy.bound)?;
        if depth.0 > limit {
            return None;
        }
        slot.get_or_init(|| {
            let bx = cam.enclosing(leaf_a, leaf_b, depth);
            let (r, sub) = narrowing(cur_tape, ctx, bx, true);
            let sub = sub?;
            let root = if r.all_inside() {
                let state = OnceLock::new();
                let _ = state.set(SlabState::Leaf(Kind::Full));
                LazySlab { t0: depth.0, t1: depth.1, input: Mutex::new(None), state }
            } else {
                let open = !r.none_inside() && !r.all_inside();
                let rate = (open && (depth.1 - depth.0 <= self.size || sub.len() <= SHORT)).then(|| rate_along(&eval_interval_grad(&sub, ctx, bx), cam.d));
                let j = Judged { t: depth, r, sub: Some(sub.clone()), bx, rate };
                LazySlab::from_judged(j, ctx, cam, leaf_a, leaf_b, self.size)
            };
            Some(Box::new(LazyColumn { whole: Narrow { tape: sub, bx, alike: None }, a: leaf_a, b: leaf_b, root }))
        })
        .as_deref()
    }

    pub(super) fn may_cover(&self, cam: &Camera, x: (f64, f64), y: (f64, f64), limit: f64) -> bool {
        match &self.mode {
            Mode::Lazy(lazy) => cam.clip(x, y, lazy.depth, lazy.bound).is_some_and(|(t, _)| t <= limit),
            Mode::Eager(_) => self.nx != 0,
        }
    }

    /// Fast single-pass proof that this part is all air over the picture box `x` by `y` up to
    /// depth `limit` (no subdivision — returns `false` as soon as any mixed slab's interval is
    /// not strictly air). Sound for pruning foreground occluders across an edge-location bracket.
    pub(super) fn clear_in_front(&self, ctx: &Ctx, cam: &Camera, x: (f64, f64), y: (f64, f64), limit: f64) -> bool {
        if !self.may_cover(cam, x, y, limit) {
            return true;
        }
        let same_tile = |(a, b), axis| self.index(a, axis).is_some_and(|i| self.index(b, axis) == Some(i));
        if !same_tile(x, 0) || !same_tile(y, 1) {
            return false;
        }
        let mut slots = UNIFORM_SLOTS.with(Cell::take);
        let mut air = true;
        self.visit_slabs(ctx, cam, [x.0, y.0], limit, |start, end, kind| {
            if start >= limit {
                return false;
            }
            match kind {
                Kind::Empty => true,
                Kind::Full => {
                    air = false;
                    false
                }
                Kind::Mixed(near, _) => {
                    let bx = cam.enclosing(x, y, (start, end.min(limit)));
                    if eval_interval_in(&near.tape, ctx, bx, None, &mut slots).none_inside() {
                        true
                    } else {
                        air = false;
                        false
                    }
                }
            }
        });
        if slots.capacity() <= 65536 {
            UNIFORM_SLOTS.with(|c| c.set(slots));
        }
        air
    }

    /// Prove an unobstructed view of a switch in a single tile. Only mixed
    /// slabs in front of it need testing, with a bounded number of splits.
    pub(super) fn air_before(&self, ctx: &Ctx, cam: &Camera, x: (f64, f64), y: (f64, f64), limit: f64) -> bool {
        let same_tile = |(a, b), axis| self.index(a, axis).is_some_and(|i| self.index(b, axis) == Some(i));
        if !same_tile(x, 0) || !same_tile(y, 1) {
            return false;
        }
        let mut air = true;
        let mut slots = Vec::new();
        self.visit_slabs(ctx, cam, [x.0, y.0], limit, |start, end, kind| {
            if start >= limit {
                return false;
            }
            match kind {
                Kind::Empty => return true,
                Kind::Full => air = false,
                Kind::Mixed(near, _) => {
                    let mut work = vec![(start, end.min(limit))];
                    for _ in 0..128 {
                        let Some((a, b)) = work.pop() else { return true };
                        let bx = cam.enclosing(x, y, (a, b));
                        if !eval_interval_in(&near.tape, ctx, bx, None, &mut slots).none_inside() {
                            let m = 0.5 * (a + b);
                            if m <= a || m >= b {
                                break;
                            }
                            work.extend([(a, m), (m, b)]);
                        }
                    }
                    air = false;
                }
            }
            false
        });
        air
    }

    /// Whether the rays through the picture's box `x` by `y` are all in material over depths
    /// `t` (`Some(true)`), all in air (`Some(false)`), or may cross the surface there (None).
    pub(super) fn uniform(&self, ctx: &Ctx, cam: &Camera, x: (f64, f64), y: (f64, f64), t: (f64, f64)) -> Option<bool> {
        let Mode::Eager(grid) = &self.mode else { return None };
        if self.nx == 0 || self.ny == 0 {
            return Some(false);
        }
        // The tiles under a range along axis `k`, and whether it runs off the grid (where there
        // is no tile, so no surface the rays trace).
        let range = |r: (f64, f64), k: usize| {
            let n = [self.nx, self.ny][k] as f64;
            let (a, b) = (((r.0 - self.origin[k]) / self.size).floor(), ((r.1 - self.origin[k]) / self.size).floor());
            (a < 0.0 || b >= n, (a.max(0.0) <= b.min(n - 1.0)).then(|| (a.max(0.0) as usize, b.min(n - 1.0) as usize)))
        };
        let ((off_x, xs), (off_y, ys)) = (range(x, 0), range(y, 1));
        let (Some((i0, i1)), Some((j0, j1))) = (xs, ys) else { return Some(false) };
        let mut slots = UNIFORM_SLOTS.with(Cell::take);
        let res = (|| -> Option<bool> {
            let mut state: Option<bool> = None;
            let mut agree = |now: bool| state.is_none_or(|s| s == now).then(|| state = Some(now));
            if off_x || off_y {
                agree(false)?;
            }
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let Some(column) = &grid[j * self.nx + i] else {
                        agree(false)?;
                        continue;
                    };
                    let slabs = &column.slabs;
                    // Beyond its slabs' depths a ray is in air.
                    if slabs.first().is_none_or(|s| t.0 < s.t0) || slabs.last().is_none_or(|s| t.1 > s.t1) {
                        agree(false)?;
                    }
                    let span = |r: (f64, f64), at: usize, k: usize| {
                        let lo = self.origin[k] + at as f64 * self.size;
                        (r.0.max(lo), r.1.min(lo + self.size))
                    };
                    let (sx, sy) = (span(x, i, 0), span(y, j, 1));
                    for s in slabs.iter().filter(|s| s.t1 >= t.0 && s.t0 <= t.1) {
                        match &s.kind {
                            Kind::Empty => agree(false)?,
                            Kind::Full => agree(true)?,
                            Kind::Mixed(near, _) => {
                                let r = eval_interval_in(&near.tape, ctx, cam.enclosing(sx, sy, (t.0.max(s.t0), t.1.min(s.t1))), None, &mut slots);
                                if r.none_inside() {
                                    agree(false)?;
                                } else if r.all_inside() {
                                    agree(true)?;
                                } else {
                                    return None;
                                }
                            }
                        }
                    }
                }
            }
            state.or(Some(false))
        })();
        if slots.capacity() <= 65536 {
            UNIFORM_SLOTS.with(|c| c.set(slots));
        }
        res
    }

    /// The slabs of every tile under a square of `1 << level` tiles at tile `at`, the tape
    /// narrowed to each square's column on the way down, the column cut to the part's box.
    fn descend(&self, tape: &Arc<Tape>, ctx: &Ctx, cam: &Camera, depth: (f64, f64), bound: (V3, V3), at: [usize; 2], level: u32) -> Vec<(usize, Column)> {
        if at[0] >= self.nx || at[1] >= self.ny {
            return Vec::new();
        }
        let n = 1usize << level;
        let span = |k: usize| (self.origin[k] + at[k] as f64 * self.size, self.origin[k] + (at[k] + n) as f64 * self.size);
        let (a, b) = (span(0), span(1));
        let Some(depth) = cam.clip(a, b, depth, bound) else { return Vec::new() };
        let bx = cam.enclosing(a, b, depth);
        if level == 0 {
            let (r, sub) = narrowing(tape, ctx, bx, true);
            let Some(sub) = sub else { return Vec::new() };
            let mut slabs = Vec::new();
            if r.all_inside() {
                slabs.push(Slab { t0: depth.0, t1: depth.1, kind: Kind::Full });
            } else {
                let rate = (depth.1 - depth.0 <= self.size || sub.len() <= SHORT).then(|| rate_along(&eval_interval_grad(&sub, ctx, bx), cam.d));
                let j = Judged { t: depth, r, sub: Some(sub.clone()), bx, rate };
                place(j, ctx, cam, a, b, self.size, &mut slabs);
                if slabs.iter().all(|s| matches!(s.kind, Kind::Empty)) {
                    return Vec::new();
                }
            }
            return vec![(at[1] * self.nx + at[0], Column { whole: Narrow { tape: sub, bx, alike: None }, slabs })];
        }
        let Some(sub) = narrowed(tape, ctx, bx, false) else { return Vec::new() };
        let h = n / 2;
        let kids = [[at[0], at[1]], [at[0] + h, at[1]], [at[0], at[1] + h], [at[0] + h, at[1] + h]];
        if level <= 1 {
            let mut out = Vec::with_capacity(4);
            for k in kids {
                out.extend(self.descend(&sub, ctx, cam, depth, bound, k, level - 1));
            }
            out
        } else {
            kids.par_iter().flat_map_iter(|k| self.descend(&sub, ctx, cam, depth, bound, *k, level - 1)).collect()
        }
    }
}

thread_local! {
    /// The choices an interval makes over a box, the instructions they leave live, and interval scratch.
    static NARROWING: Cell<(Vec<u8>, Vec<bool>, Vec<I>)> = Cell::new(Default::default());
    static UNIFORM_SLOTS: Cell<Vec<I>> = const { Cell::new(Vec::new()) };
    static DEPTH_ONLY_SCRATCH: Cell<(Vec<bool>, Vec<bool>)> = const { Cell::new((Vec::new(), Vec::new())) };
}

/// A tape's interval over a box, and the tape narrowed to it: None where the box is all air.
/// What is all material is left whole: its rays need no tape. Narrowed only where that takes
/// away enough to repay building it, unless `must` (where rays run the tape themselves).
fn narrowed(tape: &Arc<Tape>, ctx: &Ctx, bx: [I; 3], must: bool) -> Option<Arc<Tape>> {
    narrowing(tape, ctx, bx, must).1
}

/// `narrowed`, with the interval: all material, or None (all air) and the tape to look further with.
fn narrowing(tape: &Arc<Tape>, ctx: &Ctx, bx: [I; 3], must: bool) -> (I, Option<Arc<Tape>>) {
    let (mut ch, mut live, mut slots) = NARROWING.with(Cell::take);
    ch.clear();
    ch.resize(tape.len(), BOTH);
    let r = eval_interval_in(tape, ctx, bx, Some(&mut ch), &mut slots);
    let sub = if r.none_inside() {
        None
    } else if r.all_inside() || ch.iter().all(|&c| c == BOTH) {
        Some(tape.clone())
    } else {
        let n = tape.len();
        // Neighbouring slabs often make the same choices. Share the resulting
        // tape through the kernel's bounded cache instead of copying it per slab.
        Some(tape.narrowed_if_shrunk(&mut ch, &mut live, |kept| must || kept + 64 <= n || 4 * kept <= 3 * n).0)
    };
    NARROWING.with(|c| c.set((ch, live, slots)));
    (r, sub)
}

/// A slab of a column judged: its interval, the tape narrowed to it (None where it is all air),
/// the box that was over, and where it is undecided and thin or its tape short, the bounds of
/// the field's rate along the view.
struct Judged {
    t: (f64, f64),
    r: I,
    sub: Option<Arc<Tape>>,
    bx: [I; 3],
    rate: Option<I>,
}

impl Judged {
    fn new(tape: &Arc<Tape>, ctx: &Ctx, cam: &Camera, a: (f64, f64), b: (f64, f64), t: (f64, f64), least: f64) -> Judged {
        let bx = cam.enclosing(a, b, t);
        let must = t.1 - t.0 <= least || tape.len() <= SHORT;
        let (r, sub) = narrowing(tape, ctx, bx, must);
        let open = !r.none_inside() && !r.all_inside();
        let rate = sub.as_ref().filter(|sub| open && (t.1 - t.0 <= least || sub.len() <= SHORT)).map(|sub| rate_along(&eval_interval_grad(sub, ctx, bx), cam.d));
        Judged { t, r, sub, bx, rate }
    }

    /// Whether it is decided, or its field never rises or never falls along the view.
    fn settled(&self) -> bool {
        self.r.none_inside() || self.r.all_inside() || self.rate.is_some_and(|r| !turns(r))
    }
}

/// Whether a field changing at `rate` along a stretch may both rise and fall there.
fn turns(r: I) -> bool {
    !(r.lo.is_finite() && r.hi.is_finite() && (r.lo >= 0.0 || r.hi <= 0.0))
}

/// Resolve a judged slab into a lazy `SlabState`, deferring non-thin recursive halves until reached.
fn resolve_judged(j: Judged, ctx: &Ctx, cam: &Camera, a: (f64, f64), b: (f64, f64), least: f64) -> SlabState {
    let t = j.t;
    if j.r.none_inside() {
        return SlabState::Leaf(Kind::Empty);
    }
    if j.r.all_inside() {
        return SlabState::Leaf(Kind::Full);
    }
    let sub = j.sub.expect("an undecided slab has a tape");
    let thin = t.1 - t.0 <= least;
    let m = 0.5 * (t.0 + t.1);
    let leaf = |rate: I, sub: Arc<Tape>| SlabState::Leaf(Kind::Mixed(Narrow { alike: depth_only(&sub, cam).then(Alike::default), tape: sub, bx: j.bx }, rate));
    match j.rate {
        Some(rate) if !turns(rate) => leaf(rate, sub),
        Some(rate) if thin => {
            if t.1 - t.0 > least / 16.0 {
                let h0 = Judged::new(&sub, ctx, cam, a, b, (t.0, m), least);
                if h0.settled() {
                    // Front half settled: leave the back half pending so `first_only` rays that
                    // hit the front half never pay to narrow or gradient-check the back half.
                    return SlabState::Split(Box::new([LazySlab::from_judged(h0, ctx, cam, a, b, least), LazySlab::pending(sub, m, t.1)]));
                }
                let h1 = Judged::new(&sub, ctx, cam, a, b, (m, t.1), least);
                if h1.settled() {
                    return SlabState::Split(Box::new([LazySlab::from_judged(h0, ctx, cam, a, b, least), LazySlab::from_judged(h1, ctx, cam, a, b, least)]));
                }
            }
            leaf(rate, sub)
        }
        _ => SlabState::Split(Box::new([LazySlab::pending(sub.clone(), t.0, m), LazySlab::pending(sub, m, t.1)])),
    }
}

fn place(j: Judged, ctx: &Ctx, cam: &Camera, a: (f64, f64), b: (f64, f64), least: f64, out: &mut Vec<Slab>) {
    let t = j.t;
    let kind = if j.r.none_inside() {
        Kind::Empty
    } else if j.r.all_inside() {
        Kind::Full
    } else {
        // A slab as thin as the tile is wide is left to its rays, and so is one whose tape is
        // already short and whose field never rises or never falls along the view (each ray
        // crosses it once at most): halving it again would only make each ray visit more
        // slabs. A short tape's slab that may turn is halved on, so its rays need not find
        // that out each for itself. So is a thin one, to a sixteenth of a tile, where a half
        // settles: a plate no thicker than a tile turns at its middle plane, and halved there
        // each half only rises or falls, so its rays need only their ends' values.
        let sub = j.sub.expect("an undecided slab has a tape");
        let thin = t.1 - t.0 <= least;
        let m = 0.5 * (t.0 + t.1);
        let halves = || [(t.0, m), (m, t.1)].map(|h| Judged::new(&sub, ctx, cam, a, b, h, least));
        let leaf = |rate: I, sub: Arc<Tape>| Kind::Mixed(Narrow { alike: depth_only(&sub, cam).then(Alike::default), tape: sub, bx: j.bx }, rate);
        match j.rate {
            Some(rate) if !turns(rate) => leaf(rate, sub),
            Some(rate) if thin => {
                let split = (t.1 - t.0 > least / 16.0).then(halves).filter(|h| h.iter().any(Judged::settled));
                let Some(split) = split else {
                    out.push(Slab { t0: t.0, t1: t.1, kind: leaf(rate, sub) });
                    return;
                };
                for h in split {
                    place(h, ctx, cam, a, b, least, out);
                }
                return;
            }
            _ => {
                for h in halves() {
                    place(h, ctx, cam, a, b, least, out);
                }
                return;
            }
        }
    };
    match (out.last_mut(), &kind) {
        (Some(Slab { t1, kind: Kind::Empty, .. }), Kind::Empty) | (Some(Slab { t1, kind: Kind::Full, .. }), Kind::Full) => *t1 = t.1,
        _ => out.push(Slab { t0: t.0, t1: t.1, kind }),
    }
}

#[test]
fn neighbouring_slabs_share_the_same_branch_but_not_the_opposite_one() {
    use ink_core::graph::{Graph, Var};

    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let corner = g.max(x, y);
    let tape = Arc::new(Tape::new(&g, corner));
    let ctx = Ctx::new(0.0, vec![]);
    let across = I::new(-1.0, 1.0);
    let slab = |x, y| narrowed(&tape, &ctx, [x, y, across], true).unwrap();
    let a = slab(across, I::new(-4.0, -3.0));
    let b = slab(across, I::new(-3.0, -2.0));
    let c = slab(I::new(-3.0, -2.0), across);
    assert!(Arc::ptr_eq(&a, &b));
    assert!(!Arc::ptr_eq(&a, &c));
}

#[test]
fn empty_slab_releases_its_input_on_first_visit() {
    use ink_core::graph::{Graph, Var};

    let mut g = Graph::new();
    let x = g.var(Var::X);
    let tape = Arc::new(Tape::new(&g, x));
    let input = Arc::downgrade(&tape);
    let slab = LazySlab::pending(tape, 0.0, 1.0);
    let ctx = Ctx::new(0.0, vec![]);
    for _ in 0..2 {
        assert!(slab.visit(&ctx, &Camera::FRONT, (1.0, 2.0), (0.0, 1.0), 1.0, 1.0, &mut |_, _, kind| matches!(kind, Kind::Empty)));
        assert!(input.upgrade().is_none());
    }
}
