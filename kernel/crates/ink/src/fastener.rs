//! Catalog fastener recognition and automatic, strictly bounded contact zones: the one source of truth
//! for `ink interfere` and the verify plugin.
//!
//! A pair that overlaps with a catalog screw, nut or flat washer in it gets a zone in the fastener's own
//! frame (bearing plane `z = 0`), and holds if its overlap is proven to lie inside it:
//! - a **planar bearing seat** (`|z| <= seat band`) and, for a headed screw, the **collar of its underhead
//!   fillet**, both hollow about the screw's thread core;
//! - for a screw in a nut of its size and pitch, coaxial within 1°, along its threaded stem: the **annulus
//!   of thread engagement** (deeper for a nylon insert);
//! - for a screw in another part: that annulus, only where the part surrounds it with a 360° coaxial
//!   tap-drill bore (air on the axis, wall all round just outside the major diameter, material inside it
//!   to thread depth). A plain tap-drill bore stands for a thread all the way down. Where the part models
//!   the thread's helix, the annulus stops half a pitch below the helix's last groove: the plain pilot
//!   under a blind thread is not thread.
//!
//! The zone is hollow, so a screw in undrilled metal, bottoming in a blind hole, in an undersized hole,
//! driven past the end of a blind thread, tilted, or with its head in a wall still overlaps outside it.
//! Two screws or two nuts never get a zone.

use ink_core::V3;
use ink_core::graph::{BinOp, Graph, Node, NodeId, UnOp, Var};
use ink_core::interval::{self, I};
use ink_kernel::rigid::Rigid;
use ink_lang::Data;

/// Radial margin outside nominal thread major / bearing radii, mm.
const RADIAL_MARGIN: f64 = 0.06;
/// cos 1°: the most two fasteners' axes may differ to be coaxial.
const COAXIAL_MIN_COS: f64 = 0.999_847_695_156_391_3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FastenerKind {
    /// Bearing plane `z = 0`, head `+z` (when headed), shank `-z`.
    Screw,
    /// Bottom bearing plane `z = 0`, body `+z`.
    Nut,
    /// Bearing planes `z = 0` and `z = length_mm`.
    Washer,
}

/// A catalog fastener's dimensions, from its record and its own box.
#[derive(Clone, Debug, PartialEq)]
pub struct FastenerSpec {
    pub kind: FastenerKind,
    /// Nominal thread major diameter, mm (`None` for washers).
    pub thread_diameter_mm: Option<f64>,
    /// Thread pitch, mm (`None` for washers).
    pub thread_pitch_mm: Option<f64>,
    /// Shank length below `z = 0` for screws; body height above it for nuts and washers.
    pub length_mm: f64,
    /// Threaded stem length up from the tip (`z = -length_mm`), for screws.
    pub thread_length_mm: f64,
    /// Outer bearing-face radius at `z = 0`.
    pub bearing_radius_mm: f64,
    /// Underhead fillet radius of a headed screw (`0` otherwise).
    pub underhead_fillet_mm: f64,
    /// Whether it bears on a plane at local `z = 0`.
    pub has_planar_seat: bool,
    /// Whether a nut has a nylon insert (`nylon-insert` tag or lock-nut family).
    pub has_nylon_insert: bool,
}

/// A z-aligned disk (`r_in == 0`) or hollow annulus, in a fastener's frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnnularCylZ {
    pub r_in: f64,
    pub r_out: f64,
    pub z_lo: f64,
    pub z_hi: f64,
}

impl AnnularCylZ {
    /// Its exact field in `(x, y, z)` on `g`.
    pub fn build_sdf(&self, g: &mut Graph) -> NodeId {
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let (xx, yy) = (g.bin(BinOp::Mul, x, x), g.bin(BinOp::Mul, y, y));
        let r2 = g.bin(BinOp::Add, xx, yy);
        let r = g.un(UnOp::Sqrt, r2);
        let out = g.constant(self.r_out);
        let mut dr = g.bin(BinOp::Sub, r, out);
        if self.r_in > 0.0 {
            let inn = g.constant(self.r_in);
            let d_in = g.bin(BinOp::Sub, inn, r);
            dr = g.max(d_in, dr);
        }
        let (lo, hi) = (g.constant(self.z_lo), g.constant(self.z_hi));
        let (below, above) = (g.bin(BinOp::Sub, lo, z), g.bin(BinOp::Sub, z, hi));
        let dz = g.max(below, above);
        g.max(dr, dz)
    }

    /// Outward-rounded enclosure of [`Self::build_sdf`] over the box `local`; a box not finite encloses everything.
    pub fn eval_interval(&self, local: &[I; 3]) -> I {
        if !local.iter().all(|v| v.lo.is_finite() && v.hi.is_finite() && v.lo <= v.hi) {
            return I::new(f64::NEG_INFINITY, f64::INFINITY);
        }
        let max = |a: I, b: I| I::new(a.lo.max(b.lo), a.hi.max(b.hi));
        let r = interval::un(UnOp::Sqrt, interval::add_o(interval::un(UnOp::Square, local[0]), interval::un(UnOp::Square, local[1])));
        let out = interval::sub_o(r, I::point(self.r_out));
        let dr = if self.r_in > 0.0 { max(interval::sub_o(I::point(self.r_in), r), out) } else { out };
        max(dr, max(interval::sub_o(I::point(self.z_lo), local[2]), interval::sub_o(local[2], I::point(self.z_hi))))
    }
}

/// A fastener mate's zone: the union of `pieces`, in part `anchor_part`'s frame.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoFastenerZone {
    pub anchor_part: usize,
    pub pieces: Vec<AnnularCylZ>,
}

impl AutoFastenerZone {
    /// The union field of its pieces on `g`, in the anchor's frame; `None` if it has none.
    pub fn build_local_sdf(&self, g: &mut Graph) -> Option<NodeId> {
        let fields: Vec<NodeId> = self.pieces.iter().map(|p| p.build_sdf(g)).collect();
        fields.into_iter().reduce(|a, b| g.min(a, b))
    }

    /// Outward-rounded enclosure of the union field over the box `local` in the anchor's frame; `+inf` if empty.
    pub fn eval_local_box(&self, local: &[I; 3]) -> I {
        self.pieces.iter().fold(I::new(f64::INFINITY, f64::INFINITY), |acc, p| {
            let v = p.eval_interval(local);
            I::new(acc.lo.min(v.lo), acc.hi.min(v.hi))
        })
    }
}

/// One side of a pair: its index (what `eval_mate` and `anchor_part` name it by), instance name, proper rigid
/// placement and catalog spec.
pub struct FastenerPart<'a> {
    pub index: usize,
    pub name: &'a str,
    pub pose: Rigid,
    pub spec: Option<&'a FastenerSpec>,
}

/// Whether the shape under `root` has a `nylon-insert` tag.
pub fn has_nylon_insert_tag(g: &Graph, root: NodeId) -> bool {
    g.pieces(&[root]).into_iter().any(|n| matches!(g.nodes[n as usize], Node::Tag(t, _) if g.tag_names[t as usize] == "nylon-insert"))
}

const FAMILIES: &[&str] = &[
    "button-head",
    "socket-cap",
    "flat-head",
    "hex-cap",
    "hex-bolt",
    "slotted-pan",
    "slotted-round",
    "slotted-flat",
    "set-screw",
    "shoulder-screw",
    "source-socket-screw",
    "nylon-lock-nut",
    "thin-lock-nut",
    "hex-nut",
    "jam-nut",
    "flange-nut",
    "large-flange-nut",
    "sae-washer",
    "uss-washer",
    "oversized-washer",
    "iso4762",
    "iso7380",
    "iso10642",
    "din7984",
    "din7991",
    "din912",
    "iso4014",
    "iso4017",
    "din931",
    "din933",
    "din6921",
    "iso7045",
    "iso7046",
    "iso4032",
    "iso4035",
    "iso7040",
    "iso4161",
    "din934",
    "din985",
    "din6923",
    "iso7089",
    "iso7090",
    "iso7092",
    "iso7093",
    "din9021",
];

/// Split and tooth washers, rivets, circlips, T-nuts and pins: no planar seat or thread to recognize.
const EXCLUDED: &[&str] = &[
    "split-washer",
    "din127",
    "din6797",
    "din6798",
    "b18.21.1-slw",
    "blind-rivet",
    "rivet",
    "circlip",
    "retaining",
    "din471",
    "din472",
    "hnta5",
    "t-nut",
    "tnut",
    "dowel",
    "cotter",
    "clevis",
    "spring-pin",
    "roll-pin",
];

/// A catalog fastener's spec from its record, the file it came from, its own box, whether it carries a
/// `nylon-insert` tag and whether it has a `seat` frame; `None` for anything else.
pub fn extract_fastener_spec(rec: &Data, source_file: Option<&str>, (lo, hi): (V3, V3), has_nylon_tag: bool, has_seat_frame: bool) -> Option<FastenerSpec> {
    if !(0..3).all(|a| lo[a].is_finite() && hi[a].is_finite() && lo[a] <= hi[a]) {
        return None;
    }
    let rec = rec.value();
    let pos = |x: Option<f64>| x.filter(|n| n.is_finite() && *n > 0.0);
    let dim = |keys: &[&str]| -> Option<f64> {
        for s in ["dimensions", "geometry"] {
            let Some(sec) = rec.get(s).and_then(|x| x.as_object()) else { continue };
            for k in keys {
                let Some(v) = sec.get(*k) else { continue };
                let found = pos(v.as_f64()).or_else(|| {
                    let o = v.as_object()?;
                    let mm = o.get("mm").and_then(|m| {
                        pos(m.as_f64()).or_else(|| {
                            let mo = m.as_object()?;
                            ["model", "max", "min"].iter().find_map(|f| pos(mo.get(*f)?.as_f64()))
                        })
                    });
                    mm.or_else(|| ["model", "max", "min"].iter().find_map(|f| pos(o.get(*f)?.as_f64())))
                });
                if found.is_some() {
                    return found;
                }
            }
        }
        None
    };
    let lower = |k: &str| rec.get(k).and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
    let (fam, name, frame) = (lower("family"), lower("name"), lower("frame-of-reference"));
    let src = source_file.unwrap_or("").replace('\\', "/").to_ascii_lowercase();
    let any = |ks: &[&str]| ks.iter().any(|k| fam.contains(k));
    let listed = src.contains("/fastener/") || src.contains("/fastener-imperial/") || any(FAMILIES);
    if !listed || frame.contains("no planar") || EXCLUDED.iter().any(|k| fam.contains(k) || name.contains(k) || src.contains(k)) {
        return None;
    }
    let xy_half = 0.5 * (hi[0] - lo[0]).max(hi[1] - lo[1]);
    let (d, p) = (dim(&["diameter", "d", "thread-major"]), dim(&["pitch", "p"]));
    let washer = fam.contains("washer")
        || name.contains("washer")
        || any(&["iso7089", "iso7090", "iso7092", "iso7093", "din9021"])
        || ["sae-fw", "uss-fw", "iso7089"].iter().any(|k| src.contains(k));
    if washer && p.is_none() {
        if lo[2] < -0.05 || hi[2] <= 0.05 {
            return None;
        }
        let od = dim(&["outer-diameter", "d2"]).unwrap_or(2.0 * xy_half);
        return Some(FastenerSpec {
            kind: FastenerKind::Washer,
            thread_diameter_mm: None,
            thread_pitch_mm: None,
            length_mm: dim(&["thickness", "h"]).unwrap_or(hi[2]).max(0.05),
            thread_length_mm: 0.0,
            bearing_radius_mm: (0.5 * od).max(xy_half),
            underhead_fillet_mm: 0.0,
            has_planar_seat: true,
            has_nylon_insert: false,
        });
    }
    let (d, p) = (d?, p?);
    let nut = fam.contains("nut")
        || name.contains("nut")
        || any(&["iso4032", "iso4035", "iso7040", "iso4161", "din934", "din985", "din6923"])
        || src.contains("-nln-")
        || src.contains("-hfn-")
        || frame.starts_with("bottom bearing");
    if nut && lo[2] >= -0.25 && hi[2] > 0.3 {
        let h = dim(&["height", "m"]).unwrap_or(hi[2]).max(0.3);
        return Some(FastenerSpec {
            kind: FastenerKind::Nut,
            thread_diameter_mm: Some(d),
            thread_pitch_mm: Some(p),
            length_mm: h,
            thread_length_mm: h,
            bearing_radius_mm: dim(&["flange-diameter", "dc"]).map_or(xy_half, |x| 0.5 * x).max(xy_half),
            underhead_fillet_mm: 0.0,
            has_planar_seat: has_seat_frame || lo[2].abs() <= 0.05,
            has_nylon_insert: has_nylon_tag || fam.contains("nylon") || fam.contains("lock-nut") || any(&["iso7040", "din985"]) || src.contains("-nln-") || name.contains("nylon"),
        });
    }
    if lo[2] >= -0.5 {
        return None;
    }
    let length = dim(&["length-mm", "length"]).or_else(|| dim(&["length-inch"]).map(|i| i * 25.4)).unwrap_or(-lo[2]).max(0.5);
    let flush =
        hi[2] <= 0.05 || ["flush", "countersunk", "socket face"].iter().any(|k| frame.contains(k)) || any(&["flat-head", "slotted-flat", "set-screw", "iso10642", "din7991"]);
    let thread_length = match dim(&["thread-length", "b"]) {
        Some(_) if dim(&["full-thread-length-limit"]).is_some_and(|lim| length <= lim + 1e-6) => length,
        Some(b) => b.min(length),
        None => length,
    };
    Some(FastenerSpec {
        kind: FastenerKind::Screw,
        thread_diameter_mm: Some(d),
        thread_pitch_mm: Some(p),
        length_mm: length,
        thread_length_mm: thread_length,
        bearing_radius_mm: dim(&["head-diameter", "dk", "dc"]).map_or(xy_half, |x| 0.5 * x).max(0.5 * d),
        underhead_fillet_mm: if flush { 0.0 } else { dim(&["underhead-radius", "r"]).unwrap_or((0.05 * d).clamp(0.12, 0.35)) },
        has_planar_seat: !flush,
        has_nylon_insert: false,
    })
}

/// Perpendicular distance from `p` to the line through `origin` along unit `axis`.
pub fn axis_offset(origin: V3, axis: V3, p: V3) -> f64 {
    let v: V3 = std::array::from_fn(|i| p[i] - origin[i]);
    let along: f64 = (0..3).map(|i| v[i] * axis[i]).sum();
    (0..3).map(|i| (v[i] - along * axis[i]).powi(2)).sum::<f64>().sqrt()
}

fn z_axis(pose: &Rigid) -> V3 {
    std::array::from_fn(|i| pose.r[i][2])
}

/// `p` in `pose`'s frame.
fn local(pose: &Rigid, p: V3) -> V3 {
    let d: V3 = std::array::from_fn(|i| p[i] - pose.t[i]);
    std::array::from_fn(|j| (0..3).map(|i| pose.r[i][j] * d[i]).sum())
}

/// Outward-rounded box in `pose`'s frame enclosing the world box `(lo, hi)`.
fn local_box(pose: &Rigid, (lo, hi): (V3, V3)) -> (V3, V3) {
    let d: [I; 3] = std::array::from_fn(|i| interval::sub_o(I::new(lo[i], hi[i]), I::point(pose.t[i])));
    let b: [I; 3] = std::array::from_fn(|j| (0..3).fold(I::point(0.0), |acc, i| interval::add_o(acc, interval::mul_o(I::point(pose.r[i][j]), d[i]))));
    (b.map(|v| v.lo), b.map(|v| v.hi))
}

fn coaxial(a: &Rigid, b: &Rigid, max_offset: f64) -> bool {
    let (za, zb) = (z_axis(a), z_axis(b));
    if (0..3).map(|i| za[i] * zb[i]).sum::<f64>().abs() < COAXIAL_MIN_COS {
        return false;
    }
    axis_offset(a.t, za, b.t) <= max_offset
}

/// Internal thread core radius, `max(d/2 - 0.54127 p, d/4)`.
fn core_radius(d: f64, p: f64) -> f64 {
    (0.5 * d - 0.541_27 * p).max(0.25 * d)
}

/// The tapped annulus's inner radius, `max(d/2 - 0.58 p, d/4)`: inside it the screw's core stays unexempt.
fn tapped_inner(d: f64, p: f64) -> f64 {
    (0.5 * d - 0.58 * p).max(0.25 * d)
}

/// Top of a screw's threaded stem in its frame, a pitch of runout included, at most the seat band.
fn thread_top(s: &FastenerSpec, p: f64, band: f64) -> f64 {
    (-(s.length_mm - s.thread_length_mm) + p).min(band)
}

/// Just past a screw's tip in its frame: as far down as its thread can engage.
fn thread_bottom(s: &FastenerSpec) -> f64 {
    -(s.length_mm + 0.05)
}

/// The annulus of thread engagement from `r_in` out past the major diameter, along a screw's threaded stem
/// down to `z_lo`.
fn thread(s: &FastenerSpec, r_in: f64, d: f64, p: f64, band: f64, z_lo: f64) -> AnnularCylZ {
    AnnularCylZ { r_in, r_out: 0.5 * d + RADIAL_MARGIN, z_lo, z_hi: thread_top(s, p, band) }
}

fn disk(r: f64, z: f64, band: f64) -> AnnularCylZ {
    AnnularCylZ { r_in: 0.0, r_out: r, z_lo: z - band, z_hi: z + band }
}

/// A screw's bearing seat out to `r_bear` and its underhead fillet collar, both hollow about its core.
fn screw_seat(s: &FastenerSpec, r_bear: f64, band: f64) -> Option<Vec<AnnularCylZ>> {
    let (d, p) = (s.thread_diameter_mm?, s.thread_pitch_mm?);
    let core = core_radius(d, p);
    let mut v = vec![AnnularCylZ { r_in: core, r_out: r_bear, z_lo: -band, z_hi: band }];
    if s.underhead_fillet_mm > 0.0 {
        let f = s.underhead_fillet_mm + RADIAL_MARGIN;
        v.push(AnnularCylZ { r_in: core, r_out: 0.5 * d + f, z_lo: -f, z_hi: band });
    }
    Some(v)
}

/// An instance named as a bolt, screw, stud or rivet, though not from the catalog.
fn named_as_screw(name: &str) -> bool {
    let leaf = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    leaf.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "bolt" | "screw" | "stud" | "rivet" | "shcs" | "bhcs" | "fhcs"))
}

const H: f64 = std::f64::consts::FRAC_1_SQRT_2;
/// Directions about a screw's axis: the 4 orthogonal ones, then the 4 between.
const DIRS: [[f64; 2]; 8] = [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0], [H, H], [-H, H], [H, -H], [-H, -H]];

/// Where `mate` (a field in world space) surrounds screw `s` at `pose` with a 360° coaxial tapped bore at some
/// station along their threaded overlap (near the witness, then 5 spread along it): air on the axis, wall at 7 of
/// 8 points (all 4 orthogonal) just outside the major diameter, and material inside it to thread depth in all 4
/// orthogonal directions within a pitch (a helical thread's crest phase shifts with azimuth). Gives how far down
/// the screw's frame that bore is thread ([`modelled_thread_end`]); `None` for no such bore.
fn tapped_bore(mate: &dyn Fn(V3) -> f64, s: &FastenerSpec, pose: &Rigid, region: (V3, V3), witness: Option<V3>, d: f64, p: f64, band: f64) -> Option<f64> {
    let (lo, hi) = local_box(pose, region);
    let (z0, z1) = (lo[2].max(thread_bottom(s)), hi[2].min(thread_top(s, p, band)));
    if !(z0.is_finite() && z1.is_finite() && z1 - z0 >= 0.05) {
        return None;
    }
    let mut stations = Vec::with_capacity(8);
    if let Some(w) = witness.map(|w| local(pose, w)[2]).filter(|z| z.is_finite()) {
        stations.extend([0.0, -0.5 * p, 0.5 * p].map(|dz| (w + dz).clamp(z0, z1)));
    }
    stations.extend([0.15, 0.32, 0.50, 0.68, 0.85].map(|f| z0 + f * (z1 - z0)));
    let (r_wall, r_engage) = (0.5 * d + (0.25 * p).clamp(0.15, 0.40), (0.5 * d - 0.08 * p).max(tapped_inner(d, p)));
    let solid = |r: f64, dir: [f64; 2], z: f64| {
        let f = mate(pose.apply([r * dir[0], r * dir[1], z]));
        f.is_finite() && f < 0.0
    };
    let tapped = stations.into_iter().any(|z| {
        let centre = mate(pose.apply([0.0, 0.0, z]));
        if !(centre.is_finite() && centre > 0.2 * d) {
            return false;
        }
        let wall: Vec<bool> = DIRS.iter().map(|&dir| solid(r_wall, dir, z)).collect();
        if !wall[..4].iter().all(|&x| x) || wall.iter().filter(|&&x| x).count() < 7 {
            return false;
        }
        DIRS[..4].iter().all(|&dir| [0.0, 0.25, -0.25, 0.5, -0.5].iter().any(|&f| solid(r_engage, dir, (z + f * p).clamp(z0, z1))))
    });
    tapped.then(|| modelled_thread_end(mate, pose, (z0, z1), d, p).map_or(thread_bottom(s), |end| (end - 0.5 * p).max(thread_bottom(s))))
}

/// The most steps [`modelled_thread_end`] climbs in one direction: 512 pitches.
const CLIMB: usize = 4096;

/// How far down the frame at `pose` the helix `mate` models about its z axis runs, from `z1` down to a pitch
/// and a half under `z0`: the floor of its lowest groove. `None` where `mate` models no helix of pitch `p`
/// there: a plain bore, where nothing says the thread ends short.
///
/// A modelled internal thread is solid out to the major diameter but for one groove a pitch: at the radius read
/// here, 0.15 p inside the major diameter and well outside any tap drill, air 0.3 of each pitch and metal the
/// rest. Climbing from below in each orthogonal direction, the helix is two groove floors (metal under air) a
/// pitch apart, and it ends at the lower of them, or at a floor closer under that: the last groove, cut short
/// where the thread stops. A plain pilot shows metal all the way, a clearance bore air: neither has a floor. The
/// helix turns a quarter pitch between directions, so the lowest floor of the 4 is within a quarter pitch of the
/// thread's end; 3 of them must show it, since a slot or cross hole may open one. A thread under two pitches
/// long shows no two floors, and reads as a plain bore.
fn modelled_thread_end(mate: &dyn Fn(V3) -> f64, pose: &Rigid, (z0, z1): (f64, f64), d: f64, p: f64) -> Option<f64> {
    let (r, h) = (0.5 * d - 0.15 * p, 0.125 * p);
    let from = z0 - 1.5 * p;
    let steps = ((z1 - from) / h).ceil();
    if !(steps.is_finite() && steps >= 1.0 && r > 0.0) {
        return None;
    }
    let steps = (steps as usize).min(CLIMB);
    let ends: Vec<f64> = DIRS[..4]
        .iter()
        .filter_map(|dir| {
            let solid = |i: usize| {
                let f = mate(pose.apply([r * dir[0], r * dir[1], from + i as f64 * h]));
                f.is_finite() && f < 0.0
            };
            // The last two groove floors met.
            let (mut under, mut last): (Option<f64>, Option<f64>) = (None, None);
            let mut below = solid(0);
            for i in 1..=steps {
                let here = solid(i);
                if below && !here {
                    let floor = from + (i - 1) as f64 * h;
                    if let Some(l) = last
                        && (floor - l - p).abs() <= 1.5 * h
                    {
                        return Some(under.filter(|u| l - u < p).unwrap_or(l));
                    }
                    (under, last) = (last, Some(floor));
                }
                below = here;
            }
            None
        })
        .collect();
    // The direction that showed none may have held the lowest floor, a quarter pitch under the next.
    let unseen = if ends.len() == 4 { 0.0 } else { 0.25 * p };
    (ends.len() >= 3).then(|| ends.into_iter().fold(f64::INFINITY, f64::min) - unseen)
}

fn screw_nut(s: &FastenerPart, ss: &FastenerSpec, n: &FastenerPart, ns: &FastenerSpec, band: f64) -> Option<AutoFastenerZone> {
    let (d, p) = (ss.thread_diameter_mm?, ss.thread_pitch_mm?);
    if (d - ns.thread_diameter_mm?).abs() > 0.06 || (p - ns.thread_pitch_mm?).abs() > 0.06 || !coaxial(&s.pose, &n.pose, 0.08) {
        return None;
    }
    // Along the stem, not buried in the head.
    let z0 = local(&s.pose, n.pose.t)[2];
    let z1 = local(&s.pose, n.pose.apply([0.0, 0.0, ns.length_mm]))[2];
    if z0.max(z1) > band || z0.min(z1) > thread_top(ss, p, band) + 0.05 {
        return None;
    }
    let r_in = (0.5 * d - if ns.has_nylon_insert { 0.72 } else { 0.62 } * p).max(0.25 * d);
    Some(AutoFastenerZone { anchor_part: s.index, pieces: vec![thread(ss, r_in, d, p, band, thread_bottom(ss))] })
}

/// Fastener `f` seated coaxially on washer `w` (or a washer on a washer).
fn with_washer(f: &FastenerPart, fs: &FastenerSpec, w: &FastenerPart, ws: &FastenerSpec, band: f64) -> Option<AutoFastenerZone> {
    if !fs.has_planar_seat || !ws.has_planar_seat || !coaxial(&f.pose, &w.pose, 0.25) {
        return None;
    }
    let r = fs.bearing_radius_mm.max(ws.bearing_radius_mm) + 0.05;
    let pieces = match fs.kind {
        FastenerKind::Screw => screw_seat(fs, r, band)?,
        FastenerKind::Nut => vec![disk(r, 0.0, band)],
        FastenerKind::Washer => vec![disk(r, 0.0, band), disk(r, fs.length_mm, band)],
    };
    Some(AutoFastenerZone { anchor_part: f.index, pieces })
}

/// Fastener `f` in non-fastener part `m`.
fn in_part(f: &FastenerPart, s: &FastenerSpec, m: &FastenerPart, mate: &dyn Fn(usize, V3) -> f64, region: (V3, V3), witness: Option<V3>, band: f64) -> Option<AutoFastenerZone> {
    let r = s.bearing_radius_mm + 0.05;
    let pieces = match s.kind {
        FastenerKind::Washer | FastenerKind::Nut if !s.has_planar_seat => return None,
        FastenerKind::Washer => vec![disk(r, 0.0, band), disk(r, s.length_mm, band)],
        FastenerKind::Nut => vec![disk(r, 0.0, band)],
        FastenerKind::Screw => {
            if named_as_screw(m.name) {
                return None;
            }
            let (d, p) = (s.thread_diameter_mm?, s.thread_pitch_mm?);
            let mut v = if s.has_planar_seat { screw_seat(s, r, band)? } else { Vec::new() };
            if let Some(z_lo) = tapped_bore(&|x| mate(m.index, x), s, &f.pose, region, witness, d, p, band) {
                v.push(thread(s, tapped_inner(d, p), d, p, band, z_lo));
            }
            v
        }
    };
    (!pieces.is_empty()).then_some(AutoFastenerZone { anchor_part: f.index, pieces })
}

/// The automatic zone for a pair with no declared contact, in one fastener's frame; `None` if it is no valid
/// fastener mate (two screws or nuts, a mismatched or off-axis screw and nut, no fastener at all).
///
/// `eval_mate(index, p)` is part `index`'s field at world point `p`; `overlap_region` is the world box the pair
/// may overlap in and `witness_world` a point of their overlap, if known; `seat_band` is the bearing seat's
/// half-thickness, mm.
pub fn contact_zone(
    a: &FastenerPart<'_>,
    b: &FastenerPart<'_>,
    eval_mate: &dyn Fn(usize, V3) -> f64,
    overlap_region: (V3, V3),
    witness_world: Option<V3>,
    seat_band: f64,
) -> Option<AutoFastenerZone> {
    use FastenerKind::{Nut, Screw, Washer};
    match (a.spec, b.spec) {
        (None, None) => None,
        (Some(sa), Some(sb)) => match (sa.kind, sb.kind) {
            (Screw, Screw) | (Nut, Nut) => None,
            (Screw, Nut) => screw_nut(a, sa, b, sb, seat_band),
            (Nut, Screw) => screw_nut(b, sb, a, sa, seat_band),
            (Washer, Screw | Nut) => with_washer(b, sb, a, sa, seat_band),
            (_, Washer) => with_washer(a, sa, b, sb, seat_band),
        },
        (Some(s), None) => in_part(a, s, b, eval_mate, overlap_region, witness_world, seat_band),
        (None, Some(s)) => in_part(b, s, a, eval_mate, overlap_region, witness_world, seat_band),
    }
}
