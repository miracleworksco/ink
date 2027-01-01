//! A catalog screw: its own shape, and the part its thread is in.

use super::probe::{DIRS8, OPPOSITE, RelPart};
use crate::fastener::{Bore, FastenerKind, FastenerSpec, Groove, drawn_width_mm, read_groove, thread_axis, thread_off_mm, thread_pose, thread_width_mm};
use crate::scene::{AssemblyScene, DeclaredTap, LocalShape, PlacedPart, ThreadedReceiverKind};
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval_rounded_while};
use rustc_hash::FxHashMap;
use std::sync::OnceLock;

/// Split the conical bearing area into equal radial widths. Each ring's area is proportional to its radius.
pub(crate) const CONE_RINGS: usize = 8;

/// A catalog screw as it stands in the scene.
pub(crate) struct Screw<'a> {
    pub profile: &'a ScrewProfile,
    /// The part its thread is in: one it does not turn into, or else the one that engages most of it.
    pub thread: Option<&'a Thread>,
    /// The model says it cuts its own thread in some part.
    pub stated: bool,
}

impl Screw<'_> {
    /// Does its thread hold it in [`Thread::part`]? `None` where that is not known: its shape shows no thread, it is not where the
    /// model says it cuts its own, or [`Thread::holds`] cannot say.
    pub fn holds(&self) -> Option<bool> {
        match self.thread {
            _ if self.profile.thread_zs.is_empty() => None,
            Some(t) => t.holds(self.profile),
            None => (!self.stated).then_some(false),
        }
    }
}

/// What is round a screw's thread in the part it is in.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Bite {
    /// A tap of its own thread, turned from how the screw is drawn by this much of a turn, or a plain hole that stands for one.
    Full { turn: Option<f64> },
    /// The crests only: a hole between a pilot and a clearance hole.
    Grazed,
    /// A thread of another pitch, mm, hand or size, which it does not turn into.
    Other { pitch: f64, left: bool },
    /// Its own thread, but no one turn of the screw is right for this part and for that one too.
    Apart { from: usize },
    /// A wall that is no hole's: it narrows along the screw, or is only on two sides of it.
    Unread,
}

/// The hole a screw stands in where it is no tap: its diameter, mm, and how much of a full thread's height the screw cuts into its wall.
#[derive(Clone, Copy)]
pub(crate) struct Hole {
    pub dia: f64,
    pub cut: f64,
}

/// A thread the model says a screw cuts itself: the hole's diameter and the length of it there is to be, mm.
#[derive(Clone, Copy)]
pub(crate) struct Stated {
    pub hole: f64,
    pub length: f64,
}

/// A screw's thread in the part that engages most of it.
pub(crate) struct Thread {
    pub part: usize,
    /// A thread which can move relative to the screw, even if another engages more.
    pub moving: Option<usize>,
    /// How far its axis is from the screw's, mm.
    pub off: [f64; 2],
    /// Further than the screw may be off it ([`thread_off_mm`]).
    pub beside: bool,
    pub bite: Bite,
    /// How much of it is engaged (nothing, in another thread), and how much the part has.
    pub engaged_mm: f64,
    pub available_mm: f64,
    /// The lowest and highest of it that is, in the screw's frame.
    pub engaged_z: (f64, f64),
    /// Where a modelled thread stops, going in.
    pub end_z: Option<f64>,
    /// Measured where the bite is none, or a thread is stated.
    pub hole: Option<Hole>,
    pub stated: Option<Stated>,
}

impl Thread {
    /// Is the hole the model states there, though it be only the screw's point that is in it?
    pub fn as_stated(&self) -> bool {
        self.stated.is_some() && self.available_mm > 0.0 && !self.beside
    }

    /// The screw does not go into it, whatever it is turned.
    pub fn jams(&self) -> bool {
        matches!(self.bite, Bite::Other { .. } | Bite::Apart { .. })
    }

    /// A turn of thread at half its height holds, and so does one the screw cuts itself as the model states it, for the length it
    /// states. Lying in a tighter hole than a clearance one says nothing.
    fn holds(&self, prof: &ScrewProfile) -> Option<bool> {
        let reaches = |length: f64| self.engaged_mm + prof.read_to() >= length;
        match self.bite {
            Bite::Other { .. } | Bite::Apart { .. } => Some(false),
            _ if self.beside => None,
            _ if self.stated.is_some() => reaches(self.stated?.length).then_some(true),
            Bite::Full { .. } => Some(reaches(prof.p)),
            Bite::Grazed | Bite::Unread => None,
        }
    }
}

/// The largest hole a screw is taken to cut its own thread in, in diameters: EJOT's DELTA PT design guide starts at 0.80
/// and goes to 0.88 in the strongest plastics. Its thread is to be 2 diameters long there; a model may state less, down
/// to the one diameter that steel needs.
const SELF_TAPPED_HOLE_MAX: f64 = 0.88;
/// How far a hole's diameter may be from the one the model states, mm: half of the hundredth it is written to, and what it is read to.
pub(crate) const HOLE_MM: f64 = 0.005 + 0.002;
/// A printed hole comes out about this much under its drawn diameter (an unsourced estimate).
const PRINTED_HOLE_UNDER_MM: f64 = 0.2;

/// A full 60 degree thread's height, in pitches, as tap charts count percent of thread:
/// an M3x0.5 in its 2.5 mm tap drill has 77%.
pub(crate) const THREAD_HEIGHT: f64 = 0.6495;

/// Precomputed local geometry profile of a unique screw shape (computed once per `shape_id`).
pub(crate) struct ScrewProfile {
    pub d: f64,
    pub p: f64,
    pub r_maj: f64,
    pub r_min: f64,
    pub r_mid: f64,
    /// Actual shank/shoulder radius immediately below `z = 0` (`>= r_maj`, larger on shoulder screws).
    pub r_shank: f64,
    pub z_tip: f64,
    pub z_head_top: f64,
    pub is_headed: bool,
    pub is_countersunk: bool,
    pub dz: f64,
    /// Sample stations along `[z_tip, 0]` where the screw carries external threads.
    pub thread_zs: Vec<f64>,
    /// How wide its thread is drawn where a [`Groove`] is read, along its axis, mm; no wider than a standard one is made.
    pub thread_width: f64,
    /// Axial span (mm) of the screw's own threaded stem.
    pub thread_span_mm: f64,
    /// Local height and radius along a head wall (positive z) or countersunk bearing cone (negative z).
    pub head_stations: Vec<(f64, f64)>,
    /// It is drawn without its thread, which is taken to run along all of its shank.
    pub plain: bool,
    /// It is drawn in the design with a left-hand thread. Any other is taken to be right-hand.
    pub left: bool,
    /// How wide the way out along its axis must be: its widest, or a headless one's core, which turns
    /// out through its own thread.
    pub r_way: f64,
}

impl ScrewProfile {
    /// `q` as a right-hand screw has it: for a left-hand one all is read in a mirror.
    pub fn as_right(&self, q: V3) -> V3 {
        if self.left { [-q[0], q[1], q[2]] } else { q }
    }

    fn across(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        if self.left { [-x, y] } else { [x, y] }
    }

    /// How closely a length of thread is read, mm: each of its ends is bisected six times between stations.
    pub fn read_to(&self) -> f64 {
        self.dz / 32.0
    }

    /// The narrowest and the widest hole that stands for a tap of its thread, by radius, mm: the least minor diameter of an ISO 965-1
    /// 6H nut, d - 1.0825 p, less what a drawing rounds, and half a thread's height, which breaks the bolt before it strips
    /// (Machinery's Handbook, "Tap drill sizes").
    fn pilot(&self) -> (f64, f64) {
        (self.r_maj - 0.541_266 * self.p - 1e-3, self.r_maj - 0.5 * THREAD_HEIGHT * self.p)
    }

    /// The furthest out a wall is that the crests still cut a tenth of a thread into: a pilot drawn too big, not a clearance hole.
    fn graze(&self) -> f64 {
        self.r_maj - 0.1 * THREAD_HEIGHT * self.p
    }

    /// How much a hole that stands for its tap may narrow over a pitch, by radius, mm: what an ISO 965-1 6H nut's minor diameter may
    /// be made larger by, (230 p^0.7) um, and (433 p - 190 p^1.22) um under a pitch of 1 mm.
    fn taper(&self) -> f64 {
        5e-4 * if self.p < 1.0 { 433.0 * self.p - 190.0 * self.p.powf(1.22) } else { 230.0 * self.p.powf(0.7) }
    }
}

fn build_screw_profile(scene: &AssemblyScene, shape_id: usize, d: f64, p: f64, has_planar_seat: bool, bearing_r: f64, drawn: bool) -> ScrewProfile {
    let shape = &scene.shapes[shape_id];
    let ctx = &scene.ctx;
    let r_maj = 0.5 * d;
    let r_min = (0.5 * d - 0.613_435 * p).max(0.25 * d);
    let r_mid = 0.5 * (r_maj + r_min);
    let lo_z = shape.local_aabb.lo[2];
    let hi_z = shape.local_aabb.hi[2];
    let dz = (0.25 * p).clamp(0.05, 0.25);

    let solid = |r: f64, dir: [f64; 2], z: f64| shape.is_solid_local([r * dir[0], r * dir[1], z], ctx);
    let core_solid = |z: f64| solid(0.0, [1.0, 0.0], z) || DIRS8[..4].iter().all(|&dir| solid(0.4 * r_min, dir, z));

    // Find actual solid tip z_tip (closest to lo_z where core is solid), refined by bisection.
    let mut z_tip = lo_z;
    let scan_steps = (((0.0 - lo_z).max(0.0)) / 0.1).ceil().min(2000.0) as usize;
    for step in 0..=scan_steps {
        let z = (lo_z + step as f64 * 0.1).min(0.0);
        if core_solid(z) {
            let mut a = (z - 0.1).max(lo_z);
            let mut b = z;
            for _ in 0..8 {
                let mid = 0.5 * (a + b);
                if core_solid(mid) {
                    b = mid;
                } else {
                    a = mid;
                }
            }
            z_tip = b;
            break;
        }
    }

    // Locate stations along [z_tip, 0] carrying external thread (excludes unthreaded shoulders).
    let core_r = (r_min - 0.10).max(0.15 * d);
    let out_r = r_maj + 0.12;
    let n_st = (((0.0 - z_tip).max(0.0)) / dz).ceil().min(2000.0) as usize;
    let mut thread_zs = Vec::with_capacity(n_st);
    for i in 0..n_st {
        let z = z_tip + (i as f64 + 0.5) * dz;
        if z >= -0.02 {
            break;
        }
        let has_core = DIRS8[..4].iter().all(|&dir| solid(core_r, dir, z));
        let clear_outside = !DIRS8.iter().any(|&dir| solid(out_r, dir, z));
        // A crest and a root within half a pitch: a smooth shank has no root, and a neck no crest. Read every eighth of a pitch: a
        // thread that forms its own in plastic is under a quarter of one thick here, and wider steps can all fall between its turns.
        let crosses_flank = |dir: [f64; 2]| {
            let middle = solid(r_mid, dir, z);
            [0.5, -0.5, 0.25, -0.25, 0.125, -0.125, 0.375, -0.375].iter().any(|f| solid(r_mid, dir, z + f * p) != middle)
        };
        let threaded = DIRS8[..4].iter().filter(|&&dir| crosses_flank(dir)).count() >= 3;
        if has_core && clear_outside && threaded {
            thread_zs.push(z);
        }
    }

    // Its flanks were looked for half a pitch either way: a neck or a shank so close above the thread is none of it. Its point is, as
    // thread lengths are counted.
    let plain = |z: f64| {
        let round = DIRS8.map(|dir| solid(r_mid, dir, z));
        !round.contains(&true) || !round.contains(&false)
    };
    while thread_zs.last().is_some_and(|&z| plain(z)) {
        thread_zs.pop();
    }
    let plain = drawn && thread_zs.is_empty();
    if plain {
        // Its shank may be drawn a little under size.
        let shank = |z: f64| DIRS8.iter().all(|&dir| solid(0.95 * r_maj, dir, z) && !solid(out_r, dir, z));
        thread_zs.extend((0..n_st).map(|i| z_tip + (i as f64 + 0.5) * dz).filter(|&z| z < -0.02 && shank(z)));
    }
    let left = drawn && !plain && {
        // As most of it does: a notch may look like a turn the other way.
        let turns: Vec<bool> = thread_zs.iter().filter_map(|&z| helix_hand(|q| shape.is_solid_local(q, ctx), r_maj - 0.15 * p, p, z)).collect();
        2 * turns.iter().filter(|&&left| left).count() > turns.len()
    };
    let mid = if plain { None } else { thread_zs.get(thread_zs.len() / 2) };
    let thread_width = mid.map_or(thread_width_mm(p), |&z| drawn_width_mm(&|q| shape.is_solid_local(q, ctx), 2.0 * r_maj, p, z));

    let is_headed = has_planar_seat && hi_z > 0.25 && bearing_r > r_maj + 0.12;
    // A through-slot in a flat head can remove two opposite rays.
    let cone_solid = |r: f64, z: f64| DIRS8.iter().filter(|&&dir| solid(r, dir, z)).take(6).count() == 6;
    let is_countersunk = !has_planar_seat && {
        let r_chk = r_maj + 0.25;
        (0..8).any(|k| {
            let z = -(k as f64 + 0.5) * 0.25;
            z > z_tip && cone_solid(r_chk, z)
        })
    };

    // Measure exact solid head top `z_head_top` (removes any AABB padding above the head)
    // and exact head outer solid radius at 4 heights above z = 0 for counterbore checks.
    let mut z_head_top = if is_headed { hi_z } else { 0.0 };
    let mut head_stations = Vec::new();
    if is_headed {
        let head_solid_at = |z: f64| {
            let r_ring = 0.5 * (r_maj + bearing_r);
            solid(0.0, [1.0, 0.0], z) || DIRS8[..4].iter().any(|&dir| solid(r_ring, dir, z) || solid(0.5 * bearing_r, dir, z))
        };
        let top_steps = ((hi_z.max(0.0) / 0.1).ceil().min(1000.0)) as usize;
        for step in 0..=top_steps {
            let z = (hi_z - step as f64 * 0.1).max(0.0);
            if head_solid_at(z) {
                let mut lo = z;
                let mut hi = (z + 0.1).min(hi_z);
                for _ in 0..8 {
                    let mid = 0.5 * (lo + hi);
                    if head_solid_at(mid) { lo = mid } else { hi = mid }
                }
                z_head_top = lo;
                break;
            }
        }
        let max_head_r = (0.5 * (shape.local_aabb.hi[0] - shape.local_aabb.lo[0])).max(0.5 * (shape.local_aabb.hi[1] - shape.local_aabb.lo[1])).max(bearing_r);
        for frac in [0.22, 0.42, 0.62, 0.80] {
            let zh = frac * z_head_top;
            if zh < 0.15 {
                continue;
            }
            // Binary-search minimum solid radius across 4 cardinal dirs (inscribed radius of hex/socket head)
            // and maximum solid radius (circumscribed) — we probe per-direction inside check_one_screw,
            // so storing the max solid radius gives a tight search bound.
            let mut r_max = 0.0f64;
            for &dir in &DIRS8[..4] {
                if !solid(0.5 * r_maj, dir, zh) {
                    continue;
                }
                let (mut lo, mut hi) = (0.0, max_head_r + 0.1);
                // March inward from hi if outside
                if !solid(lo, dir, zh) {
                    lo = 0.5 * r_maj;
                }
                for _ in 0..10 {
                    let mid = 0.5 * (lo + hi);
                    if solid(mid, dir, zh) {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                r_max = r_max.max(lo);
            }
            if r_max > r_maj + 0.12 {
                head_stations.push((zh, r_max));
            }
        }
    } else if is_countersunk {
        let max_head_r = (0.5 * (shape.local_aabb.hi[0] - shape.local_aabb.lo[0])).max(0.5 * (shape.local_aabb.hi[1] - shape.local_aabb.lo[1])).max(bearing_r);
        let cone_r = |z: f64| -> Option<f64> {
            let span = (max_head_r - r_maj).max(0.1);
            let steps = 24usize;
            // Start outside the drive recess, which need not leave material at the shank radius.
            let r_in = (0..steps).map(|i| max_head_r - span * i as f64 / steps as f64).chain([r_maj + 0.001]).find(|&r| cone_solid(r, z))?;
            let (mut lo, mut hi) = (r_in, (r_in + span / steps as f64).min(max_head_r + 0.1));
            for _ in 0..10 {
                let mid = 0.5 * (lo + hi);
                if cone_solid(mid, z) { lo = mid } else { hi = mid }
            }
            Some(lo)
        };
        // Along a cone the radius decreases towards the shank. Find where the head
        // meets it, then measure each ring on the model, without assuming a 90° cut.
        let mut top = 0.0;
        let mut bottom = z_tip.max(-2.0 * d);
        for _ in 0..14 {
            let z = 0.5 * (top + bottom);
            if cone_solid(r_maj + 0.001, z) { top = z } else { bottom = z }
        }
        // A straight rim above the cone can hit a wall but carries no
        // axial load. If the outermost ring is on it, find its lower edge
        // and distribute all bearing rings over the remaining flank.
        let rim = cone_r(-0.001);
        let station = |i: usize, end: f64| top + (end - top) * (i as f64 + 0.5) / CONE_RINGS as f64;
        let mut edge = 0.0;
        if let Some(r) = rim.filter(|&r| cone_r(station(CONE_RINGS - 1, 0.0)).is_some_and(|r7| (r7 - r).abs() <= 0.001)) {
            let r_in = (r - 0.001).max(r_maj + 0.001);
            let mut lo = top;
            for _ in 0..14 {
                let z = 0.5 * (lo + edge);
                if cone_solid(r_in, z) { edge = z } else { lo = z }
            }
        }
        if edge > top + 0.01 {
            for i in 0..CONE_RINGS {
                let z = station(i, edge);
                if let Some(r) = cone_r(z) {
                    head_stations.push((z, r));
                }
            }
        }
        // Endpoints and wall probes limit travel without adding bearing area.
        if let Some(r) = rim {
            head_stations.push((-0.001, r));
            if top < -0.001 && edge > top + 0.01 && head_stations.len() == CONE_RINGS + 1 {
                head_stations.push((top, r_maj + 0.001));
                if edge < 0.0 {
                    head_stations.push((edge, cone_r(edge).unwrap_or(r)));
                    let n_wall = ((-edge / 0.10).ceil() as usize).clamp(1, 64);
                    for i in 1..=n_wall {
                        let z = edge + (-0.001 - edge) * i as f64 / (n_wall + 1) as f64;
                        head_stations.push((z, r));
                    }
                    // Retain the unshifted cone stations as clash-only probes so redistributing
                    // bearing rings below the rim never drops an existing collision station.
                    for z in (0..CONE_RINGS).map(|i| station(i, 0.0)).filter(|&z| z < edge) {
                        if let Some(rz) = cone_r(z) {
                            head_stations.push((z, rz));
                        }
                    }
                }
            }
        }
    }

    // Measure actual shank/shoulder radius right below z = 0 (distinguishes shoulder bolts whose
    // unthreaded precision shoulder is wider than the thread major diameter).
    let mut r_shank = r_maj;
    if is_headed && -z_tip > 0.6 {
        let z_sh = (-0.5_f64).max(0.5 * z_tip);
        let max_sh = (bearing_r - 0.15).max(r_maj);
        if max_sh > r_maj + 0.05 && DIRS8[..4].iter().all(|&dir| solid(r_maj + 0.05, dir, z_sh)) {
            let (mut lo, mut hi) = (r_maj, max_sh);
            for _ in 0..9 {
                let mid = 0.5 * (lo + hi);
                if DIRS8[..4].iter().all(|&dir| solid(mid, dir, z_sh)) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            r_shank = lo;
        }
    }

    let thread_span_mm = match (thread_zs.first(), thread_zs.last()) {
        (Some(&lo), Some(&hi)) => (hi - lo + dz).max(0.0),
        _ => 0.0,
    };
    // A single radial ray can run down a drive slot. The full rim still has to pass.
    let r_way = if is_headed || (is_countersunk && !head_stations.is_empty()) {
        head_stations.iter().map(|&(_, r)| r).fold(r_shank, f64::max)
    } else if is_countersunk {
        (0..=40).map(|k| r_maj + 0.05 * d * k as f64).take_while(|&r| solid(r, DIRS8[0], -0.1)).last().unwrap_or(r_maj)
    } else {
        r_min - 0.1
    };
    ScrewProfile {
        d,
        p,
        r_maj,
        r_min,
        r_mid,
        r_shank,
        z_tip,
        z_head_top,
        is_headed,
        is_countersunk,
        dz,
        thread_zs,
        thread_width,
        thread_span_mm,
        head_stations,
        plain,
        left,
        r_way,
    }
}

/// Is `rp` a hole's wall round the screw at height `z`, no nearer than `lo` and no further than `hi`? Some of it may be open on one side:
/// the roof of a hole printed lying down, an edge or another hole that grazes it. Open on two opposite sides it is two walls.
pub(crate) fn hole_at(rp: &RelPart<'_>, ctx: &Ctx, z: f64, (lo, hi): (f64, f64)) -> bool {
    let solid = |r: f64| DIRS8.map(|dir| rp.is_solid([r * dir[0], r * dir[1], z], ctx));
    let wall = solid(hi);
    wall.iter().filter(|&&x| x).count() >= 5
        && OPPOSITE.iter().all(|&(a, b)| wall[a] || wall[b])
        && !rp.is_solid([0.0, 0.0, z], ctx)
        && [0.45 * lo, lo].iter().all(|&r| !solid(r).contains(&true))
}

/// Is there some of `rp` in the way of the screw's crests, and not of its core, at height `z`?
fn walled_at(rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, z: f64) -> bool {
    !rp.is_solid([0.0, 0.0, z], ctx) && DIRS8.iter().any(|dir| rp.is_solid([prof.graze() * dir[0], prof.graze() * dir[1], z], ctx))
}

/// Is `rp` in the way of the screw's crests on two opposite sides at height `z`, and not all round or in the way of its core?
fn pinched_at(rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, z: f64) -> bool {
    let at = |r: f64| DIRS8.map(|dir| rp.is_solid([r * dir[0], r * dir[1], z], ctx));
    let crests = at(prof.graze());
    crests.contains(&false) && OPPOSITE.iter().any(|&(a, b)| crests[a] && crests[b]) && !at(0.45 * prof.r_min).contains(&true) && !rp.is_solid([0.0, 0.0, z], ctx)
}

/// Does part `rp` present a female thread around the screw at height `z`: a wall, and material at mid-flank within half a pitch?
fn is_female_thread_at(rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, z: f64) -> bool {
    let core_check_r = (0.45 * prof.r_min).max(0.15);
    // Core must be open (air on center axis and inner core).
    if rp.is_solid([0.0, 0.0, z], ctx) {
        return false;
    }
    if DIRS8[..4].iter().any(|&dir| rp.is_solid([core_check_r * dir[0], core_check_r * dir[1], z], ctx)) {
        return false;
    }
    // Surrounding wall outside major radius (check both close wall for thin nuts/ears and
    // wider wall for 45-deg FDM gable/teardrop printed holes whose peak reaches ~1.45*r_tap).
    let wall_r_close = prof.r_maj + 0.25;
    let wall_r_wide = prof.r_maj + (0.5 * prof.d).max(0.6);
    let mut wall_hits_close = 0usize;
    let mut wall_misses_close = 0usize;
    for &dir in &DIRS8 {
        if rp.is_solid([wall_r_close * dir[0], wall_r_close * dir[1], z], ctx) {
            wall_hits_close += 1;
        } else {
            wall_misses_close += 1;
            if wall_misses_close > 2 {
                break;
            }
        }
    }
    let has_wall = if wall_hits_close >= 6 {
        true
    } else {
        let mut wall_hits_wide = 0usize;
        let mut wall_misses_wide = 0usize;
        for &dir in &DIRS8 {
            if rp.is_solid([wall_r_wide * dir[0], wall_r_wide * dir[1], z], ctx) {
                wall_hits_wide += 1;
            } else {
                wall_misses_wide += 1;
                if wall_misses_wide > 2 {
                    break;
                }
            }
        }
        wall_hits_wide >= 6
    };
    if !has_wall {
        return false;
    }
    // Material at mid-flank within half a pitch: a thread's wall, not a clearance hole's.
    flanked_at(rp, ctx, prof.r_mid, z, 0.5 * prof.p)
}

/// Is there material of `rp` `r` out from the axis, within `half` of height `z`, most of the way round or on two opposite sides and one more?
fn flanked_at(rp: &RelPart<'_>, ctx: &Ctx, r: f64, z: f64, half: f64) -> bool {
    let within = |dir: [f64; 2]| [0.0, 0.5, -0.5, 1.0, -1.0].iter().any(|&f| rp.is_solid([r * dir[0], r * dir[1], z + f * half], ctx));
    let flank = DIRS8.map(within);
    let opposing = OPPOSITE.iter().any(|&(a, b)| flank[a] && flank[b]);
    let hits = flank.iter().filter(|&&x| x).count();
    hits >= 5 || (hits >= 3 && opposing)
}

/// How far out the screw's own thread comes at height `z`, mm, up to its nominal size: less along a point or a chamfer.
fn crest_at(screw: &LocalShape, ctx: &Ctx, prof: &ScrewProfile, z: f64) -> f64 {
    let comes = |r: f64| {
        (0..32).any(|k| {
            let (s, c) = (std::f64::consts::TAU * k as f64 / 32.0).sin_cos();
            screw.is_solid_local([r * c, r * s, z], ctx)
        })
    };
    // From outside: a cup point is hollow.
    let step = prof.p / 16.0;
    let Some(r) = (0..).map(|i| prof.r_maj - i as f64 * step).take_while(|&r| r > 0.0).find(|&r| comes(r)) else { return 0.0 };
    if r == prof.r_maj {
        return r;
    }
    let (mut metal, mut air) = (r, r + step);
    for _ in 0..6 {
        let mid = 0.5 * (metal + air);
        if comes(mid) { metal = mid } else { air = mid }
    }
    metal
}

/// Radius just inside the screw's major diameter where a modelled internal thread has its groove
/// (air at some phase) and a plain tap-drill bore, cut smaller than the major, is solid all round.
fn groove_r(prof: &ScrewProfile) -> f64 {
    prof.r_maj - 0.15 * prof.p
}

/// Does `rp` carry a modelled internal thread at height `z`: within a pitch in each cardinal
/// direction, [`groove_r`] passes both the groove the screw's crest runs in and the thread between?
/// A plain pilot is solid there all along, a chamfer or counterbore open all along.
fn has_thread_groove_at(rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, z: f64) -> bool {
    DIRS8[..4].iter().all(|&dir| grooved_at(rp, ctx, prof, z, dir))
}

/// Is that so one way at least?
fn some_groove_at(rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, z: f64) -> bool {
    DIRS8[..4].iter().any(|&dir| grooved_at(rp, ctx, prof, z, dir))
}

fn grooved_at(rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, z: f64, dir: [f64; 2]) -> bool {
    let r = groove_r(prof);
    let solid = |k: usize| rp.is_solid([r * dir[0], r * dir[1], z + ((k as f64 + 0.5) / 8.0 - 0.5) * prof.p], ctx);
    let first = solid(0);
    (1..8).any(|k| solid(k) != first)
}

/// Does `rp` carry a modelled helical thread at height `z`? Round the axis at [`groove_r`] it is
/// solid at some angles and open at others, and that pattern turns with height as a helix does: a
/// thirty-second of a pitch higher it is the same pattern a thirty-second of a turn round. A pilot,
/// a chamfer or a counterbore is the same all round; a slot or a cross hole does not turn.
fn helix_at(rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, z: f64) -> bool {
    helix_at_with(|q| rp.is_solid(q, ctx), groove_r(prof), prof.p, z)
}

pub(crate) fn helix_at_with(solid: impl Fn(V3) -> bool, r: f64, pitch: f64, z: f64) -> bool {
    helix_hand(solid, r, pitch, z).is_some()
}

/// Whether the helix there is left-hand, where there is one.
fn helix_hand(solid: impl Fn(V3) -> bool, r: f64, pitch: f64, z: f64) -> Option<bool> {
    const N: usize = 32;
    let ring = |z: f64| -> [bool; N] {
        std::array::from_fn(|k| {
            let (s, c) = (std::f64::consts::TAU * k as f64 / N as f64).sin_cos();
            solid([r * c, r * s, z])
        })
    };
    let a = ring(z);
    let n = a.iter().filter(|&&x| x).count();
    if n == 0 || n == N {
        return None;
    }
    let b = ring(z + pitch / N as f64);
    let differ = |s: usize| (0..N).filter(|&k| a[k] != b[(k + s) % N]).count();
    let (right, left) = (differ(1), differ(N - 1));
    (differ(0) >= 2 && right.min(left) <= 1).then_some(left < right)
}

/// The extent `(lo, hi)` of a modelled thread too short to show a pitch of grooves, looked for a
/// pitch either side of the stations where grooves were seen (`grooved`), or `None` where there is
/// no helix (a plain bore's mouth shows a groove or two too).
fn modelled_thread_extent(rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, grooved: &[f64]) -> Option<(f64, f64)> {
    let step = prof.p / 16.0;
    let (from, to) = (grooved.iter().copied().fold(f64::INFINITY, f64::min) - prof.p, grooved.iter().copied().fold(f64::NEG_INFINITY, f64::max) + prof.p);
    let n = ((to - from) / step).ceil() as usize;
    let found: Vec<f64> = (0..=n).map(|i| from + i as f64 * step).filter(|&z| helix_at(rp, ctx, prof, z)).collect();
    // The helix runs a thirty-second of a pitch above the last slice that shows it.
    Some((*found.first()?, found.last()? + prof.p / 32.0))
}

/// Is `rp` plain, unthreaded material around the screw at height `z`: solid at [`groove_r`] at every
/// phase within a pitch in at least 6 of 8 directions (a pilot bore, not a thread or its countersunk entry)?
pub(crate) fn plain_bore_at(rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, z: f64) -> bool {
    let r = groove_r(prof);
    DIRS8.iter().filter(|&&dir| (0..8).all(|k| rp.is_solid([r * dir[0], r * dir[1], z + ((k as f64 + 0.5) / 8.0 - 0.5) * prof.p], ctx))).count() >= 6
}

/// Does the screw's own thread overlap `rp`'s solid at height `z` (crest or flank in any of 8 directions)?
pub(crate) fn thread_jams_at(screw: &LocalShape, rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, z: f64) -> bool {
    [groove_r(prof), prof.r_mid].iter().any(|&r| {
        DIRS8.iter().any(|&dir| {
            let p = [r * dir[0], r * dir[1], z];
            screw.is_solid_local(p, ctx) && rp.is_solid(p, ctx)
        })
    })
}

/// Does part `rp` intrude solidly into the screw's core axis at height `z`?
pub(crate) fn core_intrusion_at(rp: &RelPart<'_>, ctx: &Ctx, prof: &ScrewProfile, z: f64, tol: f64) -> bool {
    if rp.eval_if_not_outside([0.0, 0.0, z], ctx).is_some_and(|f| f.is_finite() && f < -tol) {
        return true;
    }
    let cr = (0.35 * prof.r_min).max(0.10);
    DIRS8[..4].iter().any(|&dir| rp.eval_if_not_outside([cr * dir[0], cr * dir[1], z], ctx).is_some_and(|f| f.is_finite() && f < -tol))
}

/// The thread of screw `s`, of shape `prof`, in the part it does not turn into, or else the one that engages most of it.
pub(super) fn thread_of(scene: &AssemblyScene, s: usize, prof: &ScrewProfile) -> Option<Thread> {
    thread_in(scene, s, prof, 0..scene.parts.len())
}

/// Where a second part grips this screw. Only a full mating thread can
/// locate another nut or provide a stop for a jam nut.
pub(crate) fn grip(scene: &AssemblyScene, s: usize, joint: &Screw<'_>, part: usize) -> Option<(f64, f64)> {
    let t = thread_in(scene, s, joint.profile, [part].into_iter())?;
    (matches!(t.bite, Bite::Full { .. }) && t.holds(joint.profile) == Some(true)).then_some(t.engaged_z)
}

/// Does part `into` name a right-hand thread on the axis of `screw`, in whose frame that is, at any of the heights `zs`? Of two named
/// there, as at the ends of a turnbuckle, the one whose mouth is nearer is meant, where it is as deep as that.
fn named_right(screw: &PlacedPart, into: &PlacedPart, zs: [f64; 3]) -> bool {
    let to = screw.pose.inverse().compose(&into.pose);
    let at = |z: f64| {
        let depth = |t: &DeclaredTap| {
            let (mouth, out) = (to.apply_point(t.mouth), to.apply_vec(t.out));
            let depth = (mouth[2] - z) * out[2].signum();
            let there = out[2].abs() > 0.999 && mouth[0].hypot(mouth[1]) <= thread_off_mm(2.0 * t.radius_mm);
            (there && depth >= -t.pitch_mm && t.depth_mm.is_none_or(|most| depth <= most)).then_some(depth)
        };
        into.taps.iter().filter_map(|t| Some((depth(t)?, t))).min_by(|a, b| a.0.total_cmp(&b.0)).is_some_and(|(_, t)| t.is_left() == (to.det() < 0.0))
    };
    zs.into_iter().any(at)
}

/// M1×0.25 has the largest pitch relative to diameter in the ISO 261 series.
/// Beyond it, a plain cylinder alone is too little evidence for a matching tap.
/// Some self-tapping screws have a standard pitch, so read the record as well.
pub(crate) fn needs_stated_hole(screw: &PlacedPart) -> bool {
    screw.fastener.as_ref().is_some_and(|f| f.is_self_tapping || f.thread_diameter_mm.zip(f.thread_pitch_mm).is_some_and(|(d, p)| p > 0.25 * d))
}

fn thread_in(scene: &AssemblyScene, s: usize, prof: &ScrewProfile, parts: impl Iterator<Item = usize>) -> Option<Thread> {
    let (part, ctx) = (&scene.parts[s], &scene.ctx);
    let probe_r_bound = prof.r_maj + (0.5 * prof.d).max(0.6) + 0.5 * prof.p + 1e-3;
    let (stem_mid_z, stem_half_z) = (0.5 * prof.z_tip, 0.5 * (-prof.z_tip).max(0.0));
    let stem_sphere_r = (stem_half_z * stem_half_z + probe_r_bound * probe_r_bound).sqrt();
    let reach = part.world_aabb.expand(1.0);
    // Washers and other screws have no thread for it, and a bearing's bore is no hole for one.
    let threadable = |k: usize| scene.parts[k].bearing.is_none() && !scene.parts[k].fastener.as_ref().is_some_and(|f| matches!(f.kind, FastenerKind::Screw | FastenerKind::Washer));
    let near: Vec<RelPart<'_>> = parts
        .filter(|&k| k != s && threadable(k) && scene.parts[k].world_aabb.intersect(&reach).is_some())
        .map(|k| RelPart::new(scene, &part.pose, k))
        .filter(|rp| rp.aabb_hits_sphere([0.0, 0.0, stem_mid_z], stem_sphere_r))
        .collect();
    // Each is asked about the axis of the hole or thread it has round the screw.
    let (near, offs): (Vec<RelPart<'_>>, Vec<[f64; 2]>) = near
        .into_iter()
        .map(|rp| {
            // In the middle of its longest stretch of wall: the end of a thread is not the same all round.
            let walled = |z: f64| rp.aabb_hits_sphere([0.0, 0.0, z], probe_r_bound) && walled_at(&rp, ctx, prof, z);
            let (_, longest) = prof.thread_zs.iter().enumerate().fold((0, 0..0), |(from, longest), (i, &z)| match walled(z) {
                true if i + 1 - from > longest.len() => (from, from..i + 1),
                true => (from, longest),
                false => (i + 1, longest),
            });
            let middle = prof.thread_zs[longest.clone()].get(longest.len() / 2);
            let off = middle.and_then(|&z| thread_axis(&|q| rp.is_solid(q, ctx), prof.d, prof.p, z)).filter(|o| o[0].hypot(o[1]) > 1e-4);
            (rp.beside(off.unwrap_or_default()), off.unwrap_or_default())
        })
        .unzip();
    // Where along the thread each part is that, if anywhere: its share of the stations, the lowest and the highest.
    let met = |is: &dyn Fn(&RelPart<'_>, f64) -> bool| -> Vec<(usize, usize, f64, f64)> {
        let along = |(n, rp): (usize, &RelPart<'_>)| {
            let zs = || prof.thread_zs.iter().copied().filter(|&z| rp.aabb_hits_sphere([0.0, 0.0, z], probe_r_bound) && is(rp, z));
            let (count, lo, hi) = zs().fold((0, f64::INFINITY, f64::NEG_INFINITY), |(n, lo, hi), z| (n + 1, z.min(lo), z.max(hi)));
            (count > 0).then_some((count, n, lo, hi))
        };
        near.iter().enumerate().filter_map(along).collect()
    };
    let most = |found: Vec<(usize, usize, f64, f64)>| found.into_iter().reduce(|a, b| if b.0 > a.0 { b } else { a });
    let stated = |k: usize| scene.stated_threads.get(&(s, k)).map(|t| Stated { hole: t.0, length: t.1.max(prof.d) });
    // The hole that stands for a thread in a part: the one stated for it, if a screw cuts its own thread in any so big, or a tap's.
    // A nut drawn here is held to the same: one as wide as its screw is a thread only where the nut says it has the screw's.
    let drawn_nut = |k: usize| scene.parts[k].fastener.as_ref().filter(|_| scene.parts[k].is_drawn_nut());
    let nut_size = |k: usize| drawn_nut(k).and_then(|f| f.thread_diameter_mm);
    let nut = |k: usize| nut_size(k).is_some_and(|d| (d / prof.d - 1.0).abs() < 0.03);
    // It says so even where its flats leave its size open.
    let says_thread = |k: usize| {
        let mirrored = (part.pose.det() * scene.parts[k].pose.det() < 0.0) != prof.left;
        let says = |f: &FastenerSpec| scene.parts[k].taps.iter().any(|t| t.threads_nut(f, (prof.d, prof.p), mirrored));
        drawn_nut(k).is_some_and(|f| (nut(k) || f.thread_diameter_mm.is_none()) && says(f))
    };
    let stands = |k: usize| match stated(k) {
        None if says_thread(k) => (prof.pilot().0, 1.01 * prof.r_maj),
        Some(t) if t.hole <= SELF_TAPPED_HOLE_MAX * prof.d + PRINTED_HOLE_UNDER_MM => (0.5 * (t.hole - HOLE_MM), 0.5 * (t.hole + HOLE_MM)),
        Some(_) => (f64::INFINITY, 0.0),
        None => prof.pilot(),
    };
    // Grooves may be a slot's or a chamfer's: what they are is read, and only a thread or a hole that stands for one is kept.
    let hole = |rp: &RelPart<'_>, z: f64| hole_at(rp, ctx, z, stands(rp.idx));
    let threads: Vec<_> = met(&|rp, z| hole(rp, z) || (is_female_thread_at(rp, ctx, prof, z) && some_groove_at(rp, ctx, prof, z)));
    let read: FxHashMap<usize, (Bore, Groove)> = threads
        .iter()
        .map(|t| {
            let (bore, groove) = read_groove(&|q| near[t.1].is_solid(prof.as_right(q), ctx), prof.d, prof.p, (t.2 - prof.p, t.3 + prof.p), prof.thread_width);
            (t.1, (bore, groove.about(prof.across(offs[t.1]))))
        })
        .collect();
    let threads: Vec<_> = threads.into_iter().filter(|t| read[&t.1].0 != Bore::Plain || prof.thread_zs.iter().any(|&z| hole(&near[t.1], z))).collect();
    // A plain hole whose thread the part names as right-hand takes no left-hand bolt, be it as wide as that, and whatever else holds it.
    let crossed = |&(_, n, lo, hi): &(usize, usize, f64, f64)| prof.left && named_right(part, &scene.parts[near[n].idx], [lo, 0.5 * (lo + hi), hi]);
    let plain = |t: &&(usize, usize, f64, f64)| read.get(&t.1).is_none_or(|r| r.0 == Bore::Plain);
    let bores = if prof.left { met(&|rp, z| hole_at(rp, ctx, z, (prof.pilot().0, 1.01 * prof.r_maj))) } else { Vec::new() };
    let named = bores.iter().filter(plain).filter(|t| crossed(t));
    let other = threads.iter().filter(|t| read[&t.1].0.takes() == Some(false)).chain(named).copied().collect();
    // One pose of the screw has to suit every thread that is fixed at once, whichever engages most of it. A nut comes to the screw.
    let fixed = |n: usize| scene.parts[near[n].idx].fastener.is_none();
    let mut taps: Vec<_> = threads.iter().filter(|t| fixed(t.1) && matches!(read[&t.1].0, Bore::Thread { .. })).copied().collect();
    taps.sort_by_key(|t| std::cmp::Reverse(t.0));
    let pose = |taps: &[(usize, usize, f64, f64)]| thread_pose(&taps.iter().map(|t| &read[&t.1].1).collect::<Vec<_>>(), prof.thread_width);
    let suits = pose(&taps);
    // How the screw is drawn: its crests are half a turn from the groove of a tap drawn with it.
    let drawn = |(from, to): (f64, f64)| (0.5 * (from + to)).rem_euclid(1.0) - 0.5;

    // A nut of its size with a wider bore was meant for it, and is not drawn to hold it.
    let as_wide = |rp: &RelPart<'_>, z: f64| match nut_size(rp.idx) {
        Some(_) if nut(rp.idx) => hole_at(rp, ctx, z, (prof.graze(), 1.07 * prof.r_maj)),
        Some(_) => false,
        // Which size it is cannot be told.
        None if drawn_nut(rp.idx).is_some() => hole_at(rp, ctx, z, (prof.graze(), 1.07 * prof.r_maj)),
        None => prof.plain && hole_at(rp, ctx, z, (prof.graze(), 1.01 * prof.r_maj)),
    };
    let size_for_size = most(met(&as_wide)).filter(|f| f.0 as f64 * prof.dz >= prof.p);
    let (jammed, full) = (most(other), most(threads.clone()));
    let (found, bite) = match (jammed, full) {
        (Some(found), _) => {
            let (pitch, left) = match read.get(&found.1).map(|r| r.0) {
                Some(Bore::Thread { pitch, left, .. }) => (pitch, left),
                // Named, and right-hand: in the mirror a left-hand bolt is read in, left-hand.
                _ => (prof.p, true),
            };
            (found, Bite::Other { pitch, left: left != prof.left })
        }
        (None, Some(_)) if suits.is_none() && taps.len() > 1 => {
            let apart = (2..taps.len()).find(|&n| pose(&taps[..n]).is_none()).unwrap_or(taps.len());
            (taps[0], Bite::Apart { from: near[taps[apart - 1].1].idx })
        }
        (None, Some(found)) => {
            let turn = match read[&found.1].0 {
                Bore::Thread { .. } if fixed(found.1) => suits.map(|pose| pose.turn),
                Bore::Thread { turn, .. } => turn,
                _ => None,
            };
            (found, Bite::Full { turn: turn.map(drawn) })
        }
        // Where nothing gives half a thread, the part whose hole the crests still cut into, or that is on both sides of them.
        (None, None) => match most(met(&|rp, z| hole_at(rp, ctx, z, (prof.pilot().0, prof.graze())))) {
            Some(found) => (found, Bite::Grazed),
            // A screw drawn as a plain rod, in a hole drawn as wide: one of the two says nothing of its thread.
            None if size_for_size.is_some() => (size_for_size?, Bite::Unread),
            None => (most(met(&|rp, z| pinched_at(rp, ctx, prof, z))).filter(|f| f.0 as f64 * prof.dz >= prof.p)?, Bite::Unread),
        },
    };
    let (_, ni, lo, hi) = found;
    let rp = &near[ni];
    let into = &scene.parts[rp.idx];
    let stated = stated(rp.idx);
    let reach = prof.r_maj + 0.5 * prof.d;
    // How far out its wall is each way at `z`.
    let wall = |z: f64| {
        DIRS8.map(|dir| {
            let (mut air, mut mat) = (0.0, reach);
            for _ in 0..12 {
                let mid = 0.5 * (air + mat);
                if rp.is_solid([mid * dir[0], mid * dir[1], z], ctx) { mat = mid } else { air = mid }
            }
            mat
        })
    };
    let hole = (bite == Bite::Grazed || stated.is_some()).then(|| {
        // The hole's radius, by its walls all round or by most of them.
        let walls = wall(0.5 * (lo + hi));
        let closed = walls.iter().all(|&r| r < 0.99 * reach);
        let mut sorted = walls;
        sorted.sort_by(f64::total_cmp);
        let bore = if closed { walls.iter().sum::<f64>() / 8.0 } else { sorted[3] };
        Hole { dia: 2.0 * bore, cut: ((prof.r_maj - bore) / (THREAD_HEIGHT * prof.p)).max(0.0) }
    });
    let bought_tap = into.is_catalog && !matches!(into.receiver_kind, Some(ThreadedReceiverKind::Nut | ThreadedReceiverKind::TNut | ThreadedReceiverKind::ClinchNut));
    // The hole that counts: one it grazes, where nothing is stated, or one that stands for a thread.
    let counts = match (stated, bite) {
        (None, Bite::Unread) => (f64::INFINITY, 0.0),
        (None, Bite::Grazed) => (prof.pilot().0, prof.graze()),
        _ => stands(rp.idx),
    };
    let depth = depth(rp, &scene.shapes[part.shape_id], ctx, prof, (lo, hi), counts, bought_tap);
    // A hole that stands for a thread is straight. The rounded floor of a slot is not one, though it is round a tip.
    let straight = || {
        let (bottom, top) = depth.engaged_z;
        let [low, high] = [0.25, 0.75].map(|f| wall(bottom + f * (top - bottom)));
        low.iter().zip(high).all(|(a, b)| (a - b).abs() * prof.p <= prof.taper() * 0.5 * (top - bottom))
    };
    let bite = match bite {
        // A plain hole alone gives no evidence that the material can take a thread-forming screw.
        Bite::Full { turn: None } if needs_stated_hole(part) && stated.is_none() && depth.end_z.is_none() && depth.engaged > 0.0 => Bite::Unread,
        Bite::Full { turn: None } if depth.end_z.is_none() && depth.engaged > 0.0 && !straight() => Bite::Unread,
        Bite::Unread if crossed(&found) => Bite::Other { pitch: prof.p, left: false },
        bite => bite,
    };
    // Beside where the screw is drawn, or, a hole with no thread of its own to go by, beside where the threads put it.
    let put = suits.filter(|_| read.get(&ni).is_some_and(|r| r.0 == Bore::Plain)).map_or([0.0; 2], |pose| prof.across(pose.shift));
    let beside = [[0.0; 2], put].iter().any(|at| f64::hypot(offs[ni][0] - at[0], offs[ni][1] - at[1]) > thread_off_mm(prof.d));
    let engaged_mm = if matches!(bite, Bite::Other { .. } | Bite::Apart { .. }) { 0.0 } else { depth.engaged };
    let moving = scene
        .spring_motion
        .as_ref()
        .and_then(|spring| std::iter::once(rp.idx).chain(threads.iter().map(|t| near[t.1].idx)).find(|&k| spring.between(&part.name, &scene.parts[k].name)));
    Some(Thread { part: rp.idx, moving, off: offs[ni], beside, bite, engaged_mm, available_mm: depth.available, engaged_z: depth.engaged_z, end_z: depth.end_z, hole, stated })
}

/// How closely the ends of a layer are found, and how far under a face the part it bears on is sampled, mm.
pub(crate) const SEAT_PROBE_MM: f64 = 1e-6;
/// How far outside the thread's crest the parts round a screw are sampled, mm: past a clearance hole's wall.
pub(crate) const SEAT_INSET_MM: f64 = 0.3;

/// How far inside a head's edge what is under it is sampled, mm.
const RIM_INSET_MM: f64 = 0.1;

/// A stretch of a screw, in its frame, where `part` is round it at half or more of the ring under its head.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layer {
    pub part: usize,
    pub top: f64,
    pub bottom: f64,
}

/// Where the parts round a screw are sampled, in its frame: three circles, from just outside the clearance hole to just inside the
/// head's edge (half a millimetre outside the crest where there is no head). What stands flush against a head's rim is beside it,
/// not under it.
struct Ring<'a> {
    at: Vec<[f64; 2]>,
    out: f64,
    near: Vec<RelPart<'a>>,
    screw: RelPart<'a>,
    ctx: &'a Ctx,
}

impl<'a> Ring<'a> {
    fn new(scene: &'a AssemblyScene, s: usize, prof: &ScrewProfile) -> Self {
        let part = &scene.parts[s];
        let (r_in, out) = (prof.r_maj + SEAT_INSET_MM, (part.fastener.as_ref().map_or(0.0, |f| f.bearing_radius_mm) - RIM_INSET_MM).max(prof.r_maj + 0.5));
        let at: Vec<_> = [r_in, 0.5 * (r_in + out), out].iter().flat_map(|r| DIRS8.map(|d| [r * d[0], r * d[1]])).collect();
        // A long lead's bounds can span many screws. Before probing every station and
        // bisecting each change, rule out parts with no material anywhere along the probes.
        let in_scope = scene.ctx.t.is_finite() && scene.ctx.in_scope();
        let mut values = Vec::new();
        let possible = |rp: &RelPart<'_>| {
            // Keep the octree's own classifications. Otherwise bound the same rounded
            // arithmetic as is_solid, including a moving part at the current pose.
            if rp.oct.is_some() || !in_scope {
                return true;
            }
            // At fixed x,y each coordinate of apply_point is monotone in z even with
            // rounding. Include the offset in met at both ends, down past the tip.
            let mut local = Aabb::empty();
            for &[x, y] in &at {
                for z in [0.0, prof.z_tip] {
                    let q = rp.rel_pose.apply_point([x, y, z - SEAT_PROBE_MM]);
                    if !q.iter().all(|v| v.is_finite()) {
                        return true;
                    }
                    local = local.union(&Aabb::new(q, q));
                }
            }
            if rp.can_cull && local.intersect(&rp.local_aabb).is_none() {
                return false;
            }
            let tape = &rp.shape.tape;
            if tape.params_read().into_iter().any(|k| scene.ctx.params.get(k as usize).is_none_or(|p| !p.is_finite())) {
                return true;
            }
            let range = eval_interval_rounded_while(tape, &scene.ctx, local.to_intervals(), &[], &mut values, || Ok::<_, ()>(()));
            !matches!(range, Ok(Some(v)) if v.is_finite() && v.none_inside())
        };
        let near = (0..scene.parts.len())
            .filter(|&k| k != s && scene.parts[k].world_aabb.intersect(&part.world_aabb).is_some())
            .map(|k| RelPart::new(scene, &part.pose, k))
            .filter(possible)
            .collect();
        Self { at, out, near, screw: RelPart::new(scene, &part.pose, s), ctx: &scene.ctx }
    }

    /// How much of it each part is at, just under `z`. What is in the screw itself, a cover drawn into the rim of a flat head, is not
    /// round it.
    fn met(&self, z: f64) -> impl Iterator<Item = (usize, usize)> {
        let z = z - SEAT_PROBE_MM;
        let near = self.near.iter().filter(move |rp| rp.aabb_hits_sphere([0.0, 0.0, z], self.out));
        near.map(move |rp| (self.at.iter().map(|p| [p[0], p[1], z]).filter(|&p| rp.is_solid(p, self.ctx) && !self.screw.is_solid(p, self.ctx)).count(), rp.idx)).filter(|m| m.0 > 0)
    }

    /// The part at most of it, where that is half or more.
    fn most(&self, z: f64) -> Option<usize> {
        self.met(z).max().filter(|m| 2 * m.0 >= self.at.len()).map(|m| m.1)
    }
}

/// From the bearing plane down to the tip, a quarter pitch apart.
fn down(prof: &ScrewProfile) -> impl Iterator<Item = f64> {
    let step = 0.25 * prof.p;
    (0..=(-prof.z_tip / step).ceil() as usize).map(move |i| (-(i as f64) * step).max(prof.z_tip))
}

/// Every part round a screw, and how far up it is first met.
pub(super) fn round_of(scene: &AssemblyScene, s: usize, prof: &ScrewProfile) -> Vec<(usize, f64)> {
    let ring = Ring::new(scene, s, prof);
    let mut round: Vec<(usize, f64)> = Vec::new();
    for z in down(prof) {
        for (_, k) in ring.met(z).filter(|m| m.0 >= 2) {
            if !round.iter().any(|r| r.0 == k) {
                round.push((k, z));
            }
        }
    }
    round
}

/// What is round a screw, down from its head: where one layer ends and the next begins lower, there is a gap. Their ends are found
/// to [`SEAT_PROBE_MM`], which takes most of the work.
pub(super) fn layers_of(scene: &AssemblyScene, s: usize, prof: &ScrewProfile) -> Vec<Layer> {
    let ring = Ring::new(scene, s, prof);
    let mut was = ring.most(0.0);
    let mut layers: Vec<Layer> = was.map(|part| Layer { part, top: 0.0, bottom: 0.0 }).into_iter().collect();
    let mut above = 0.0;
    for z in down(prof).skip(1) {
        let is = ring.most(z);
        // Every change between two stations, so a gap or a shim thinner than a step is not missed where it changes what is there.
        let mut high = above;
        while was != is && high > z {
            let (mut hi, mut lo) = (high, z);
            while hi - lo > SEAT_PROBE_MM {
                let mid = 0.5 * (hi + lo);
                if ring.most(mid) == was { hi = mid } else { lo = mid }
            }
            if let Some(last) = layers.last_mut().filter(|_| was.is_some()) {
                last.bottom = hi;
            }
            was = ring.most(lo);
            layers.extend(was.map(|part| Layer { part, top: lo, bottom: lo }));
            high = lo;
        }
        if let Some(last) = layers.last_mut().filter(|_| was.is_some()) {
            last.bottom = z;
        }
        above = z;
    }
    layers
}

struct Depth {
    engaged: f64,
    available: f64,
    engaged_z: (f64, f64),
    end_z: Option<f64>,
}

/// How much of `prof`'s thread is engaged in `rp`, met over `met`, to [`ScrewProfile::read_to`], and
/// how much thread `rp` has. One that models its thread engages only where that thread is: below it a plain pilot is not thread,
/// however close it fits.
fn depth(rp: &RelPart<'_>, screw: &LocalShape, ctx: &Ctx, prof: &ScrewProfile, met: (f64, f64), counts: (f64, f64), bought_tap: bool) -> Depth {
    let female = |z: f64| is_female_thread_at(rp, ctx, prof, z);
    // A modelled thread is a helix ([`helix_at`]); a groove alone can be a plain bore's mouth,
    // and a through pilot has two. At least a pitch of helix (stations are a quarter pitch
    // apart at most) makes the bore threaded only where the helix is.
    let modelled = |z: f64| has_thread_groove_at(rp, ctx, prof, z) && helix_at(rp, ctx, prof, z);
    let helical = prof.thread_zs.iter().filter(|&&z| female(z) && modelled(z)).count() as f64 * prof.dz >= prof.p;
    // Short of a pitch, grooves are either a plain bore's mouth (a tap drawn as its pilot,
    // credited whole) or a modelled thread too short to show a pitch of helix, which engages
    // only where it is: never the plain pilot past it.
    let grooved: Vec<f64> = if helical { Vec::new() } else { prof.thread_zs.iter().copied().filter(|&z| female(z) && some_groove_at(rp, ctx, prof, z)).collect() };
    let short = if grooved.is_empty() { None } else { modelled_thread_extent(rp, ctx, prof, &grooved) };
    let is_thread = |z: f64| if helical { female(z) && modelled(z) } else { hole_at(rp, ctx, z, counts) };
    let z_min_bound = prof.z_tip;
    let z_max_bound = prof.thread_zs.last().copied().unwrap_or(0.0).min(0.0);
    // A screw's point goes in without its thread touching the wall: a stretch of thread counts from where the crest comes out to that.
    // A plain shank stands for a thread of full size though it is drawn a little under it, and a hole as wide as the screw for a tap of its own.
    let under = if prof.plain { prof.r_maj - prof.thread_zs.get(prof.thread_zs.len() / 2).map_or(prof.r_maj, |&z| crest_at(screw, ctx, prof, z)) } else { 0.0 };
    let half = if helical || short.is_some() { 0.5 * prof.p } else { 0.0 };
    let bites_from = |(lo, hi): (f64, f64)| -> f64 {
        let walls = [0.25, 0.75].map(|f| lo + f * (hi - lo));
        let bites = |z: f64| {
            let crest = crest_at(screw, ctx, prof, z) + under;
            if half == 0.0 && counts.1 > prof.r_maj { crest > prof.pilot().0 + prof.taper() } else { walls.iter().all(|&w| flanked_at(rp, ctx, crest, w, half)) }
        };
        if bites(lo) {
            return lo;
        }
        let n = ((hi - lo).max(0.0) / prof.dz).ceil() as usize;
        let Some(z) = (1..=n).map(|i| (lo + i as f64 * prof.dz).min(hi)).find(|&z| bites(z)) else { return hi };
        let (mut out, mut inside) = ((z - prof.dz).max(lo), z);
        for _ in 0..6 {
            let mid = 0.5 * (out + inside);
            if bites(mid) { inside = mid } else { out = mid }
        }
        inside
    };
    if let Some((lo, hi)) = short {
        let top = hi.min(z_max_bound);
        let bottom = bites_from((lo.max(z_min_bound), top));
        return Depth { engaged: (top - bottom).max(0.0), available: hi - lo, engaged_z: (bottom, top), end_z: Some(lo) };
    }
    // Engagement is the thread there is: each contiguous run of threaded stations, its ends
    // refined by bisection to ~0.01 mm, summed. A relief or a gap between two threaded
    // bands engages nothing.
    let zs = &prof.thread_zs;
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for i in (0..zs.len()).filter(|&i| is_thread(zs[i])) {
        match runs.last_mut() {
            Some(run) if run.1 + 1 == i && zs[i] - zs[run.1] <= 1.5 * prof.dz => run.1 = i,
            _ => runs.push((i, i)),
        }
    }
    if runs.is_empty() {
        return Depth { engaged: 0.0, available: 0.0, engaged_z: met, end_z: None };
    }
    let refine = |(first, last): (usize, usize)| {
        let (raw_lo, raw_hi) = (zs[first], zs[last]);
        // Bisect the lower end down toward the tip and the upper end up toward the head.
        let (mut a_lo, mut b_lo) = ((raw_lo - prof.dz).max(z_min_bound), raw_lo);
        for _ in 0..6 {
            let mid = 0.5 * (a_lo + b_lo);
            if is_thread(mid) { b_lo = mid } else { a_lo = mid }
        }
        let (mut a_hi, mut b_hi) = (raw_hi, (raw_hi + prof.dz).min(z_max_bound));
        for _ in 0..6 {
            let mid = 0.5 * (a_hi + b_hi);
            if is_thread(mid) { a_hi = mid } else { b_hi = mid }
        }
        (b_lo, a_hi)
    };
    let mut spans: Vec<(f64, f64)> = runs.iter().map(|&r| refine(r)).collect();
    let (b_lo, a_hi) = (spans[0].0, spans[spans.len() - 1].1);
    let eng: f64 = spans.iter().map(|&(lo, hi)| (hi - lo).max(0.0)).sum();

    // The screw stations clip the engagement, not the receiver. Extend its two
    // outermost runs up to the actual ends and keep any gaps between runs out.
    // At a cut-off thread the helix still turns, but there is no longer a full
    // pitch of grooves on both sides for the engagement probe.
    // A nut is judged on its load-bearing stations, not on the partial
    // grooves at its open ends. Keep that measurement for nuts and
    // custom parts. Only a bought tap needs the independent depth.
    let extend = |mut inside: f64, step: f64| {
        let present = |z| {
            if !bought_tap {
                is_thread(z)
            } else if helical {
                helix_at(rp, ctx, prof, z)
            } else {
                hole_at(rp, ctx, z, counts)
            }
        };
        for _ in 0..64 {
            let mut outside = inside + step;
            if !bought_tap && step > 0.0 && outside > prof.z_head_top + 2.0 {
                break;
            }
            if present(outside) {
                inside = outside;
                continue;
            }
            if !bought_tap {
                break;
            }
            for _ in 0..18 {
                let mid = 0.5 * (inside + outside);
                if present(mid) { inside = mid } else { outside = mid }
            }
            break;
        }
        inside
    };
    let (avail_lo, avail_hi) = (extend(b_lo, -prof.dz), extend(a_hi, prof.dz));
    let end_z = helical.then_some(avail_lo);
    let available = if bought_tap {
        // [`helix_at`] compares two rings a thirty-second of a pitch apart. The screw is in all of it that it reaches.
        let top = avail_hi + if helical { prof.p / 32.0 } else { 0.0 };
        spans[0].0 = avail_lo.max(z_min_bound);
        spans.last_mut().expect("a run").1 = top.min(z_max_bound);
        top - avail_lo + eng - (a_hi - b_lo)
    } else {
        eng + (b_lo - avail_lo).max(0.0) + (avail_hi - a_hi).max(0.0)
    };
    for span in &mut spans {
        span.0 = bites_from(*span);
    }
    let engaged = spans.iter().map(|&(lo, hi)| (hi - lo).max(0.0)).sum();
    let low = spans.iter().find(|s| s.1 > s.0).unwrap_or(&spans[spans.len() - 1]).0;
    Depth { engaged, available, engaged_z: (low, spans[spans.len() - 1].1), end_z }
}

/// One part's place in the record.
#[derive(Default)]
pub(super) struct ScrewSlot {
    /// The first screw of its shape, size and seat, whose profile they share; none if it is no screw with a thread in its record.
    pub like: Option<usize>,
    pub profile: OnceLock<ScrewProfile>,
    pub thread: OnceLock<Option<Thread>>,
    pub round: OnceLock<Vec<(usize, f64)>>,
    pub layers: OnceLock<Vec<Layer>>,
    /// The model says it cuts its own thread in some part.
    pub stated: bool,
}

pub(super) fn slots(scene: &AssemblyScene) -> Vec<ScrewSlot> {
    let mut first = FxHashMap::default();
    // The seat and bearing radius decide headed or countersunk.
    let key = |s: usize| {
        let (d, p) = size(scene, s)?;
        let f = scene.parts[s].fastener.as_ref()?;
        Some((scene.parts[s].shape_id, d.to_bits(), p.to_bits(), f.has_planar_seat, f.bearing_radius_mm.to_bits()))
    };
    let mut slots: Vec<ScrewSlot> = (0..scene.parts.len()).map(|s| ScrewSlot { like: key(s).map(|k| *first.entry(k).or_insert(s)), ..Default::default() }).collect();
    for (s, _) in scene.stated_threads.keys() {
        slots[*s].stated = true;
    }
    slots
}

/// The thread of catalog screw `s`, diameter and pitch, mm, if that is what the part is and its record says.
pub(crate) fn size(scene: &AssemblyScene, s: usize) -> Option<(f64, f64)> {
    let positive = |x: Option<f64>| x.filter(|x| x.is_finite() && *x > 0.0);
    let f = scene.parts[s].fastener.as_ref().filter(|f| f.kind == FastenerKind::Screw)?;
    Some((positive(f.thread_diameter_mm)?, positive(f.thread_pitch_mm)?))
}

pub(super) fn profile_of(scene: &AssemblyScene, s: usize) -> ScrewProfile {
    let ((d, p), f) = (size(scene, s).expect("a screw"), scene.parts[s].fastener.as_ref().expect("a screw"));
    build_screw_profile(scene, scene.parts[s].shape_id, d, p, f.has_planar_seat, f.bearing_radius_mm, scene.parts[s].drawn_from.is_some())
}
