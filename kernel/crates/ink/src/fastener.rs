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
//!   under a blind thread is not thread. Where that helix is of another pitch or hand (an M3x0.5 screw in an
//!   M3x0.35 tap), or too short to tell, there is no such annulus: what the two share is an overlap like any other.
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
    /// Whether a screw's record calls it thread-forming or self-tapping.
    pub is_self_tapping: bool,
    /// The strength class its record states ("8.8", "A2-70"), where every offer it lists is of that one.
    pub property_class: Option<String>,
    /// Whether its record calls it a set screw: one that holds by pressing with its tip, and is not made for tension.
    pub is_set_screw: bool,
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
    "clinch-stud",
    "broaching-stud",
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
    "iso4026",
    "iso4027",
    "iso4028",
    "iso4029",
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

/// A catalog heat-set insert, melted into a plastic part along its own z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeatSetInsert {
    /// The hole its maker asks for.
    pub hole_mm: f64,
    /// Over its knurl.
    pub outer_d_mm: f64,
}

impl HeatSetInsert {
    /// The insert `rec` describes, by the fields std's `heat-set` fit reads. `None` for any other part.
    pub fn of(rec: &Data) -> Option<HeatSetInsert> {
        let rec = rec.value();
        let mm = |section: &str, key: &str| rec.get(section)?.get(key)?.as_f64().filter(|d| d.is_finite() && *d > 0.0);
        let (hole_mm, outer_d_mm) = (mm("installation", "hole-diameter")?, mm("geometry", "outer-d")?);
        (rec.get("family")?.as_str()? == "heat-set" && hole_mm < outer_d_mm).then_some(HeatSetInsert { hole_mm, outer_d_mm })
    }

    /// Where its knurl may bite: the zone of `(relate INSERT PART (heat-set RECORD HOLE))` for the smallest hole
    /// that fit allows, 0.1 mm under the maker's. `index` is the insert's in the pair.
    pub fn zone(&self, index: usize) -> AutoFastenerZone {
        let ring = AnnularCylZ { r_in: (0.5 * (self.hole_mm - 0.1) - 0.02).max(0.0), r_out: 0.5 * self.outer_d_mm + 0.05, z_lo: -100.0, z_hi: 100.0 };
        AutoFastenerZone { anchor_part: index, pieces: vec![ring] }
    }
}

/// A catalog fastener's spec from its record, the file it came from, its own box, whether it carries a
/// `nylon-insert` tag and whether it has a `seat` frame; `None` for anything else.
pub fn extract_fastener_spec(rec: &Data, source_file: Option<&str>, (lo, hi): (V3, V3), has_nylon_tag: bool, has_seat_frame: bool) -> Option<FastenerSpec> {
    if !(0..3).all(|a| lo[a].is_finite() && hi[a].is_finite() && lo[a] <= hi[a]) {
        return None;
    }
    let property_class = stated_class(rec);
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
            is_self_tapping: false,
            property_class: None,
            is_set_screw: false,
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
            is_self_tapping: false,
            property_class: None,
            is_set_screw: false,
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
    let kind = lower("kind");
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
        is_self_tapping: ["thread-forming", "thread forming", "self-tapping", "self tapping", "thread-cutting", "thread cutting"]
            .iter()
            .any(|k| fam.contains(k) || name.contains(k) || kind.contains(k)),
        property_class,
        is_set_screw: kind == "set screw" || fam.contains("set-screw"),
    })
}

/// The one strength class a record states: its own, or that of every offer in it.
fn stated_class(rec: &Data) -> Option<String> {
    let rec = rec.value();
    let mut classes = std::iter::once(rec.get("property-class"))
        .filter(Option::is_some)
        .chain(rec.get("suppliers").and_then(|o| o.as_array()).into_iter().flatten().map(|o| o.get("property-class")));
    let first = classes.next()??.as_str()?;
    classes.all(|c| c.and_then(|c| c.as_str()) == Some(first)).then(|| first.to_string())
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
pub fn tapped_inner(d: f64, p: f64) -> f64 {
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

/// How wide a 60 degree thread is [`GROOVE_IN`] inside its major radius, and its groove, in pitches.
const THREAD_WIDTH: f64 = 0.25 * 0.5 + 2.0 * 0.15 * 0.577_350_269_189_625_8;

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

/// What a screw's thread clears one drawn to its own size by, on both flanks together along its axis, mm, at the least: the
/// allowance of an ISO 965-1 6g screw, (15 + 11 p) um on its pitch diameter, along flanks at 30 degrees.
pub fn thread_play_mm(p: f64) -> f64 {
    1e-3 * (15.0 + 11.0 * p) * (std::f64::consts::PI / 6.0).tan()
}

/// How far beside a thread's own axis its screw may be drawn and still go into it, mm: what a hole of ISO 273's fine series, the
/// tightest a screw is given to pass through, lets it stand off by.
pub fn thread_off_mm(d: f64) -> f64 {
    const FINE: [(f64, f64); 7] = [(1.8, 0.05), (3.5, 0.1), (5.5, 0.15), (8.0, 0.2), (10.0, 0.25), (45.0, 0.5), (f64::INFINITY, 1.0)];
    // The poses of imported assemblies are rounded to about a micron.
    1e-3 + FINE.iter().find(|(to, _)| d <= *to).map_or(0.0, |f| f.1)
}

/// How far, and which way, the hole or thread of a part is beside the axis of a screw `d` x `p`, by how far its wall is each way over
/// the pitch round `z`. `None` where it is open on too many sides, or not round.
///
/// A wall `R` round an axis `c` away is `R + e.c` from the screw's in the way `e`. Any three of the eight say what the two are, and
/// the three are taken that most of the others agree with: the roof of a hole printed lying down, or a hole that grazes it, are no part of the round.
pub fn thread_axis(solid: &dyn Fn(V3) -> bool, d: f64, p: f64, z: f64) -> Option<[f64; 2]> {
    const N: usize = 8;
    const MOST: usize = 6;
    let reach = 0.5 * d + p;
    let mut at = [0.0; 2];
    // Again from the axis found, till that is where it stays: the line is only as straight as `c` is small.
    for _ in 0..4 {
        let wall = |dir: [f64; 2]| -> Option<f64> {
            let mut sum = 0.0;
            for i in 0..N {
                let h = z + p * ((i as f64 + 0.5) / N as f64 - 0.5);
                let is = |r: f64| solid([at[0] + r * dir[0], at[1] + r * dir[1], h]);
                if is(0.0) || !is(reach) {
                    return None;
                }
                let (mut air, mut mat) = (0.0, reach);
                for _ in 0..16 {
                    let mid = 0.5 * (air + mat);
                    if is(mid) { mat = mid } else { air = mid }
                }
                sum += mat;
            }
            Some(sum / N as f64)
        };
        let walls: Vec<([f64; 2], f64)> = DIRS.iter().filter_map(|&e| Some((e, wall(e)?))).collect();
        let axis = |(i, j, k): (usize, usize, usize)| {
            let ((o, r), (e, s), (f, t)) = (walls[i], walls[j], walls[k]);
            let (a, b) = ([e[0] - o[0], e[1] - o[1], s - r], [f[0] - o[0], f[1] - o[1], t - r]);
            let det = a[0] * b[1] - a[1] * b[0];
            let c = [(a[2] * b[1] - a[1] * b[2]) / det, (a[0] * b[2] - a[2] * b[0]) / det];
            let round = r - o[0] * c[0] - o[1] * c[1];
            let mut out: Vec<f64> = walls.iter().map(|(e, w)| (w - round - e[0] * c[0] - e[1] * c[1]).abs()).collect();
            out.sort_by(f64::total_cmp);
            (out.get(MOST - 1).copied().unwrap_or(f64::INFINITY), c)
        };
        let n = walls.len();
        let threes = (0..n).flat_map(|i| (i + 1..n).flat_map(move |j| (j + 1..n).map(move |k| (i, j, k))));
        let (out, c) = threes.map(axis).min_by(|a, b| a.0.total_cmp(&b.0))?;
        // As round as a thread is to fit its screw, but for how far from straight a wall `c` away is.
        if out > thread_play_mm(p) + c[0].hypot(c[1]).powi(2) / d {
            return None;
        }
        at = [at[0] + c[0], at[1] + c[1]];
        if f64::hypot(c[0], c[1]) < 1e-4 {
            break;
        }
    }
    Some(at)
}

/// What a part models round a screw's axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bore {
    /// No helix: a bore drawn plain stands for the thread that belongs in it.
    Plain,
    /// An internal thread of this pitch, mm, and hand.
    Thread {
        pitch: f64,
        left: bool,
        /// How far round the screw is to be turned to be in it all along, as a share of one turn, from and to. `None` where no
        /// turn does that: it is a thread of another pitch, hand or size.
        turn: Option<(f64, f64)>,
    },
    /// It turns, but over under half a turn, or about an axis well beside the screw's: whether it is the screw's cannot be told.
    Unread,
}

impl Bore {
    /// Whether the screw turns into it: `None` where that cannot be told.
    pub fn takes(self) -> Option<bool> {
        match self {
            Bore::Plain => Some(true),
            Bore::Thread { turn, .. } => Some(turn.is_some()),
            Bore::Unread => None,
        }
    }
}

/// Where the groove of a modelled thread is open, height by height, round the axis `about`, [`GROOVE_IN`] inside its major radius: each
/// opening from and to, as shares of a turn.
#[derive(Clone, Debug, Default)]
pub struct Groove {
    r: f64,
    p: f64,
    about: [f64; 2],
    open: Vec<(f64, Vec<(f64, f64)>)>,
}

/// How far inside the major radius a thread's groove is read, in pitches.
const GROOVE_IN: f64 = 0.15;

/// Where a screw is to be put, from where it is drawn, to be in its thread: a turn, as shares of one, from and to, and a shift across.
/// (Along its axis is the same as a turn.)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThreadPose {
    pub turn: (f64, f64),
    pub shift: [f64; 2],
}

/// How wide a screw's own thread is at the radius a [`Groove`] is read at, along its axis, mm, at the most: what [`thread_play_mm`] leaves of it.
pub fn thread_width_mm(p: f64) -> f64 {
    THREAD_WIDTH * p - thread_play_mm(p)
}

/// How wide a screw's own thread is drawn there, `solid` its shape and `z` a height of its thread; no wider than a standard one is made.
pub fn drawn_width_mm(solid: &dyn Fn(V3) -> bool, d: f64, p: f64, z: f64) -> f64 {
    const N: usize = 1024;
    let r = 0.5 * d - GROOVE_IN * p;
    let at = |k: usize| (std::f64::consts::TAU * k as f64 / N as f64).sin_cos();
    let width = p / N as f64 * (0..N).filter(|&k| solid([r * at(k).1, r * at(k).0, z])).count() as f64;
    if width > 0.0 { width.min(thread_width_mm(p)) } else { thread_width_mm(p) }
}

/// The one pose that puts a screw, a rigid body whose thread is `width` mm wide, in all of `threads` at once.
///
/// At each edge of an opening the screw's flank must not have reached it. How near it is goes in a straight line with the turn and with
/// the shift: a flank at 30 degrees stands out by tan 30 of what the screw is moved that way. So each edge is a half space of poses, and
/// what is asked is a point in all of them.
pub fn thread_pose(threads: &[&Groove], width: f64) -> Option<ThreadPose> {
    use std::f64::consts::TAU;
    // An edge: the turn it bounds with no shift, and what each mm of shift adds to that.
    type Edge = (f64, [f64; 2]);
    let first = threads.first()?;
    let half = 0.5 * width / first.p;
    let edge = |g: &Groove, z: f64, at: f64, side: f64| -> Edge {
        let (s, c) = (TAU * at).sin_cos();
        let (out, round) = (side * (std::f64::consts::PI / 6.0).tan() / g.p, 1.0 / (TAU * g.r));
        let by = [out * c + round * s, out * s - round * c];
        (at + side * half - z / g.p - by[0] * g.about[0] - by[1] * g.about[1], by)
    };
    let rings: Vec<Vec<(Edge, Edge)>> =
        threads.iter().flat_map(|g| g.open.iter().map(|(z, opens)| opens.iter().map(|o| (edge(g, *z, o.0, 1.0), edge(g, *z, o.1, -1.0))).collect())).collect();
    let at = |e: &Edge, c: [f64; 2]| e.0 + e.1[0] * c[0] + e.1[1] * c[1];
    let most = 1.0 / first.open.len().max(1) as f64;
    // The opening of each ring the screw's thread is in, or nearest to, once it is turned by `turn`, and that turn on its own round.
    let taken = |turn: f64| -> Vec<(Edge, Edge)> {
        let near = |(low, high): &(Edge, Edge)| {
            let k = (turn - 0.5 * (low.0 + high.0)).round();
            ((low.0 + k, low.1), (high.0 + k, high.1))
        };
        let room = |o: &(Edge, Edge)| (turn - o.0.0).min(o.1.0 - turn);
        rings.iter().filter_map(|opens| opens.iter().map(near).max_by(|a, b| room(a).total_cmp(&room(b)))).collect()
    };
    // The turn most rings agree on, from sixteen of them.
    let (few, close) = ((rings.len() / 16).max(1), 0.05);
    let tries = rings.iter().step_by(few).flatten().map(|(low, high)| 0.5 * (low.0 + high.0));
    let agree = |turn: f64| {
        taken(turn)
            .iter()
            .map(|(low, high)| (turn - low.0).min(high.0 - turn))
            .fold((0, 0.0), |(n, sum): (usize, f64), room| (n + usize::from(room > -close), sum + room.min(0.0) * most))
    };
    let best = tries.map(|t| (agree(t), t)).max_by(|a, b| a.0.0.cmp(&b.0.0).then(a.0.1.total_cmp(&b.0.1)))?.1;
    let edges = taken(best);
    // The turns left at a shift, and how many.
    let turns = |c: [f64; 2]| edges.iter().fold((f64::NEG_INFINITY, f64::INFINITY), |(from, to), (low, high)| (f64::max(from, at(low, c)), f64::min(to, at(high, c))));
    let room = |c: [f64; 2]| turns(c).1 - turns(c).0;
    let n = threads.len() as f64;
    let mean = [0, 1].map(|a| threads.iter().map(|g| g.about[a]).sum::<f64>() / n);
    let found = |shift: [f64; 2]| (room(shift) >= 0.0).then(|| ThreadPose { turn: turns(shift), shift });
    // As it is drawn, on the first one's axis, or between them; else where the most room is. That is a hill with one top.
    if let Some(pose) = [[0.0; 2], first.about, mean].into_iter().find_map(found) {
        return Some(pose);
    }
    let reach = threads.iter().map(|g| f64::hypot(g.about[0] - mean[0], g.about[1] - mean[1])).fold(0.05 * first.p, f64::max);
    let top = |f: &dyn Fn(f64) -> f64, mid: f64| {
        let (mut a, mut b) = (mid - reach, mid + reach);
        for _ in 0..24 {
            let (x, y) = (a + 0.382 * (b - a), b - 0.382 * (b - a));
            if f(x) < f(y) { a = x } else { b = y }
        }
        0.5 * (a + b)
    };
    let along = |x: f64| top(&|y| room([x, y]), mean[1]);
    let x = top(&|x| room([x, along(x)]), mean[0]);
    found([x, along(x)])
}

/// The thread a part models round the axis of a screw `d` x `p` over `z0..z1` of the screw's frame; `solid` samples the part there.
///
/// [`GROOVE_IN`] inside the major radius a modelled internal thread is one groove, air over a third of the way round. Climbing, a
/// helix's groove turns once a pitch, anticlockwise for a right-hand one. A plain bore, a chamfer or a ring is the same all
/// round; a slot, a cross hole or a bore off the axis is open on a side that does not turn.
///
/// The screw, whose own thread is as wide there as its groove, turns into it if one pose puts it in every groove met, within
/// [`thread_play_mm`] ([`thread_pose`]): every catalog screw is right-hand. One drawn beside it by no more than [`thread_off_mm`] is
/// taken to stand on its axis; further off than that, whether it goes in cannot be told.
pub fn read_bore(solid: &dyn Fn(V3) -> bool, d: f64, p: f64, span: (f64, f64)) -> Bore {
    read_groove(solid, d, p, span, thread_width_mm(p)).0
}

/// [`read_bore`] for a screw whose thread is `width` mm wide, and the groove it read.
pub fn read_groove(solid: &dyn Fn(V3) -> bool, d: f64, p: f64, span: (f64, f64), width: f64) -> (Bore, Groove) {
    let (bore, groove) = read_round(solid, d, p, span, width);
    let (Bore::Thread { turn: None, .. }, Some(middle)) = (bore, groove.open.get(groove.open.len() / 2)) else { return (bore, groove) };
    let Some([x, y]) = thread_axis(solid, d, p, middle.0) else { return (bore, groove) };
    let (on_axis, there) = read_round(&|q| solid([q[0] + x, q[1] + y, q[2]]), d, p, span, width);
    match on_axis {
        Bore::Thread { turn: Some(_), .. } if f64::hypot(x, y) > thread_off_mm(d) => (Bore::Unread, groove),
        _ => (on_axis, there.about([x, y])),
    }
}

impl Groove {
    /// The same, read round an axis that is `by` beside the screw's.
    pub fn about(mut self, by: [f64; 2]) -> Self {
        self.about = [self.about[0] + by[0], self.about[1] + by[1]];
        self
    }
}

/// The points a ring round a bore is read at.
const N: usize = 32;

/// Each stretch over which one side of a bore stands open and turns one way: how far it turns, and from which of the `n` steps of
/// `h` up from `z0` to which.
fn climbs(ring: &dyn Fn(f64) -> [bool; N], z0: f64, h: f64, n: usize) -> Vec<(f64, usize, usize)> {
    use std::f64::consts::{PI, TAU};
    // Which way round the bore is open, if on one side.
    let open = |ring: &[bool; N]| {
        let air = (0..N).filter(|&k| !ring[k]).map(|k| (TAU * k as f64 / N as f64).sin_cos());
        let (n, x, y) = air.fold((0.0, 0.0, 0.0), |(n, x, y), (s, c)| (n + 1.0, x + c, y + s));
        (n > 0.0 && f64::hypot(x, y) > 0.5 * n).then(|| f64::atan2(y, x))
    };
    let mut climbs: Vec<(f64, usize, usize)> = Vec::new();
    let mut below = open(&ring(z0));
    let mut on = false;
    for i in 1..=n {
        let here = open(&ring(z0 + i as f64 * h));
        let step = below.zip(here).map(|(a, b)| (b - a + PI).rem_euclid(TAU) - PI).filter(|s| s.abs() > 0.05);
        match (step, climbs.last_mut()) {
            // Turning on as it was, or not turning yet.
            (Some(s), Some(climb)) if on && s * climb.0 >= 0.0 => (climb.0, climb.2) = (climb.0 + s, i),
            (Some(s), _) => climbs.push((s, i - 1, i)),
            (None, _) => {}
        }
        on = step.is_some();
        below = here;
    }
    climbs
}

/// [`read_groove`] about the screw's own axis.
fn read_round(solid: &dyn Fn(V3) -> bool, d: f64, p: f64, (z0, z1): (f64, f64), width: f64) -> (Bore, Groove) {
    use std::f64::consts::{PI, TAU};
    let (r, h) = (0.5 * d - GROOVE_IN * p, (0.125 * p).max((z1 - z0) / CLIMB as f64));
    if !(r > 0.0 && h > 0.0 && z1 > z0 && (z1 - z0).is_finite()) {
        return (Bore::Plain, Groove::default());
    }
    let at = |turn: f64, z: f64| {
        let (s, c) = (TAU * turn).sin_cos();
        solid([r * c, r * s, z])
    };
    let ring = |z: f64| -> [bool; N] { std::array::from_fn(|k| at(k as f64 / N as f64, z)) };
    let climbs = climbs(&ring, z0, h, ((z1 - z0) / h) as usize);
    let turned = climbs.iter().map(|c| c.0).max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0);
    if turned.abs() < PI / 4.0 {
        return (Bore::Plain, Groove::default());
    } else if turned.abs() < PI {
        return (Bore::Unread, Groove::default());
    }
    let (_, from, to) = *climbs.iter().find(|c| c.0 == turned).expect("the climb it turns furthest over");
    // Where the ring at `z` is open.
    let opens = |z: f64| -> Vec<(f64, f64)> {
        let ring = ring(z);
        let edge = |k: usize| {
            let (mut a, mut b) = (k as f64, k as f64 + 1.0);
            for _ in 0..10 {
                let mid = 0.5 * (a + b);
                if at(mid / N as f64, z) == ring[k] { a = mid } else { b = mid }
            }
            0.5 * (a + b) / N as f64
        };
        let open = |k: usize| {
            let end = (k + 1..k + N).find(|&e| ring[(e + 1) % N]).unwrap_or(k + N - 1);
            (edge(k), edge(end % N) + if end >= N { 1.0 } else { 0.0 })
        };
        (0..N).filter(|&k| ring[k] && !ring[(k + 1) % N]).map(open).collect()
    };
    // But for its two ends, where it may be a face's own plane that is read.
    let grooved = climbs.iter().filter(|c| c.0.abs() >= PI / 4.0).flat_map(|c| c.1 + 1..c.2).map(|i| z0 + i as f64 * h);
    let groove = Groove { r, p, about: [0.0; 2], open: grooved.map(|z| (z, opens(z))).collect() };
    let turn = thread_pose(&[&groove], width).map(|pose| pose.turn);
    (Bore::Thread { pitch: TAU * (to - from) as f64 * h / turned.abs(), left: turned < 0.0, turn }, groove)
}

/// A screw and a part, each by its field: the screw's in its own frame.
#[derive(Clone, Copy)]
pub struct Meeting<'a> {
    pub spec: &'a FastenerSpec,
    pub screw: &'a dyn Fn(V3) -> f64,
    pub mate: &'a dyn Fn(V3) -> f64,
}

impl Meeting<'_> {
    /// [`read_bore`] for this very screw, `solid` the part in its frame.
    fn bore(&self, solid: &dyn Fn(V3) -> bool, d: f64, p: f64, span: (f64, f64)) -> Bore {
        let bore = read_bore(solid, d, p, span);
        if bore.takes() != Some(false) {
            return bore;
        }
        // A thread drawn narrower than the widest one made goes in further.
        let middle = 0.5 * (thread_bottom(self.spec) + thread_top(self.spec, 0.0, 0.0));
        read_groove(solid, d, p, span, drawn_width_mm(&|q| (self.screw)(q) < 0.0, d, p, middle)).0
    }
}

/// Does a part model a thread round this screw's threaded stem that the screw does not turn into ([`read_bore`])? The screw
/// stands at `pose` (mirrored, it is left-hand). No contact makes an M3x0.5 screw go into an M3x0.35 tap.
pub fn other_thread(m: Meeting, pose: &Rigid) -> bool {
    let s = m.spec;
    let (FastenerKind::Screw, Some(d), Some(p)) = (s.kind, s.thread_diameter_mm, s.thread_pitch_mm) else { return false };
    m.bore(&inside(pose, m.mate), d, p, (thread_bottom(s), thread_top(s, p, 0.0))).takes() == Some(false)
}

fn inside<'a>(pose: &'a Rigid, mate: &'a dyn Fn(V3) -> f64) -> impl Fn(V3) -> bool + 'a {
    move |q| {
        let f = mate(pose.apply(q));
        f.is_finite() && f < 0.0
    }
}

/// A screw's thread: its diameter and pitch, and where it is on the screw, from its tip up.
pub fn thread_of(s: &FastenerSpec) -> Option<(f64, f64, (f64, f64))> {
    let (FastenerKind::Screw, Some(d), Some(p)) = (s.kind, s.thread_diameter_mm, s.thread_pitch_mm) else { return None };
    (d > 0.0 && p > 0.0 && 0.5 * d > GROOVE_IN * p).then(|| (d, p, (thread_bottom(s), thread_top(s, p, 0.0))))
}

/// How far from its axis a thread `d` x `p` is told from a plain bore, mm.
pub fn groove_radius(d: f64, p: f64) -> f64 {
    0.5 * d - GROOVE_IN * p
}

/// Each thread a part models about the z axis of `axis`, over `z0..z1` of it: where it is, as wide as the screw's own, and
/// whether the screw turns into it (`None` where that cannot be told). No matter where the screw stands: `axis` is mirrored if
/// the two parts are of different hands.
pub fn threads_about(m: Meeting, axis: &Rigid, (z0, z1): (f64, f64)) -> Vec<(AnnularCylZ, Option<bool>)> {
    use std::f64::consts::{PI, TAU};
    let Some((d, p, (tip, top))) = thread_of(m.spec) else { return vec![] };
    if !((z1 - z0).is_finite() && z1 > z0) {
        return vec![];
    }
    let solid = inside(axis, m.mate);
    let r = groove_radius(d, p);
    let ring = |z: f64| -> [bool; N] {
        std::array::from_fn(|k| {
            let (s, c) = (TAU * k as f64 / N as f64).sin_cos();
            solid([r * c, r * s, z])
        })
    };
    let h = 0.125 * p;
    let mut turns = climbs(&ring, z0, h, ((z1 - z0) / h) as usize);
    turns.retain(|c| c.0.abs() >= PI / 4.0);
    turns.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
    let mut out: Vec<(AnnularCylZ, Option<bool>)> = Vec::new();
    for (turn, from, to) in turns {
        let (lo, hi) = (z0 + (from as f64 - 1.0) * h, z0 + (to as f64 + 1.0) * h);
        // The run-out or the chamfer a longer thread ends in turns as it likes, but not half round.
        if turn.abs() < PI && out.iter().any(|(t, _)| lo <= t.z_hi && t.z_lo <= hi) {
            continue;
        }
        // The screw is never in more of it than it has itself: a stretch as long as that at a time, each half in the last.
        let (long, past) = (top - tip, (hi - lo - (top - tip)).max(0.0));
        let parts = (2.0 * past / long).ceil();
        let read: Vec<Option<bool>> = (0..=parts as usize).map(|k| lo + past * k as f64 / parts.max(1.0)).map(|a| m.bore(&solid, d, p, (a, hi.min(a + long))).takes()).collect();
        let takes = if read.contains(&Some(false)) { Some(false) } else { (!read.contains(&None)).then_some(true) };
        out.push((AnnularCylZ { r_in: 0.0, r_out: 0.5 * d + 0.5 * p, z_lo: lo - p, z_hi: hi + p }, takes));
    }
    out
}

/// How near a nut's recorded diameter and pitch are to its screw's, mm.
const NUT_TOL: f64 = 0.06;

/// Whether a nut's recorded thread is none that a screw turns into; `mirrored` if the two are of different hands.
pub fn other_nut(s: &FastenerSpec, nut: &FastenerSpec, mirrored: bool) -> bool {
    let (FastenerKind::Screw, FastenerKind::Nut, Some(p), Some(q)) = (s.kind, nut.kind, s.thread_pitch_mm, nut.thread_pitch_mm) else { return false };
    mirrored || (p - q).abs() > NUT_TOL
}

fn screw_nut(s: &FastenerPart, ss: &FastenerSpec, n: &FastenerPart, ns: &FastenerSpec, band: f64) -> Option<AutoFastenerZone> {
    let (d, p) = (ss.thread_diameter_mm?, ss.thread_pitch_mm?);
    if (d - ns.thread_diameter_mm?).abs() > NUT_TOL || (p - ns.thread_pitch_mm?).abs() > NUT_TOL || !coaxial(&s.pose, &n.pose, 0.08) {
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
                let engaged = thread(s, tapped_inner(d, p), d, p, band, z_lo);
                let solid = |q: V3| {
                    let f = mate(m.index, f.pose.apply(q));
                    f.is_finite() && f < 0.0
                };
                let (lo, hi) = local_box(&f.pose, region);
                let pair = Meeting { spec: s, screw: &|q| mate(f.index, f.pose.apply(q)), mate: &|x| mate(m.index, x) };
                if pair.bore(&solid, d, p, (engaged.z_lo.max(lo[2]), engaged.z_hi.min(hi[2]))).takes() == Some(true) {
                    v.push(engaged);
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A groove of `pitch` and hand, `turned` from the screw's own and `wide` (in pitches) in a bore round an M3x0.5 screw, over `z`
    /// in `span`; `air` opens more of it.
    fn groove(pitch: f64, left: bool, turned: f64, wide: f64, span: (f64, f64), air: impl Fn(V3) -> bool) -> Bore {
        let solid = |q: V3| {
            let turn = f64::atan2(q[1], q[0]) / std::f64::consts::TAU * if left { -1.0 } else { 1.0 };
            let groove = pitch > 0.0 && span.0 <= q[2] && q[2] <= span.1 && (turn - q[2] / pitch - turned + 0.5 * wide).rem_euclid(1.0) < wide;
            !groove && !air(q)
        };
        read_bore(&solid, 3.0, 0.5, (-10.0, 0.5))
    }

    fn read(pitch: f64, left: bool, span: (f64, f64), air: impl Fn(V3) -> bool) -> Bore {
        groove(pitch, left, 0.0, THREAD_WIDTH, span, air)
    }

    /// The groove tells its pitch and hand from half a turn up; less than that is not known, and what does not turn is no thread.
    #[test]
    fn a_bore_says_whose_thread_it_models() {
        let none = |_: V3| false;
        for (pitch, left, takes) in [(0.5, false, true), (0.35, false, false), (0.7, false, false), (0.5, true, false)] {
            for depth in [0.6, 1.3, 8.0] {
                let bore = read(pitch, left, (-depth, 0.0), none);
                let Bore::Thread { pitch: q, left: l, .. } = bore else { panic!("{pitch} {left} {depth}: {bore:?}") };
                assert!((q - pitch).abs() < 0.05 * pitch && l == left && bore.takes() == Some(takes), "{pitch} {left} {depth}: {bore:?}");
            }
        }
        assert_eq!(read(0.5, false, (-0.2, 0.0), none), Bore::Unread);
        assert_eq!(Bore::Unread.takes(), None);
        // A pilot, one with a chamfer, a ring for a seal, a slot along it, a cross hole, a hole off the axis.
        assert_eq!(read(0.0, false, (0.0, 0.0), none), Bore::Plain);
        assert_eq!(read(0.0, false, (0.0, 0.0), |q| q[2] > -0.5), Bore::Plain);
        assert_eq!(read(0.0, false, (0.0, 0.0), |q| (-4.0..-3.0).contains(&q[2])), Bore::Plain);
        assert_eq!(read(0.0, false, (0.0, 0.0), |q| q[0] > 0.0 && q[1].abs() < 0.6), Bore::Plain);
        assert_eq!(read(0.0, false, (0.0, 0.0), |q| q[1] > 0.0 && f64::hypot(q[0], q[2] + 5.0) < 1.0), Bore::Plain);
        assert_eq!(read(0.0, false, (0.0, 0.0), |q| f64::hypot(q[0] - 0.3, q[1]) < 1.3), Bore::Plain);
    }

    /// However it is turned in the drawing, one turn puts a screw into its own thread all along. None does where the lead runs off
    /// by more than the two clear each other by, or where the groove is too shallow for the screw's crests.
    #[test]
    fn one_turn_puts_a_screw_in_its_own_thread_and_in_no_other() {
        let none = |_: V3| false;
        for turned in [0.0, 0.1, 0.5, 0.93] {
            let Bore::Thread { turn: Some((from, to)), .. } = groove(0.5, false, turned, THREAD_WIDTH, (-8.0, 0.0), none) else { panic!("{turned}") };
            assert!((to - from - thread_play_mm(0.5) / 0.5).abs() < 2e-3 && ((0.5 * (from + to) - turned + 0.5).rem_euclid(1.0) - 0.5).abs() < 1e-3, "{turned}: {from} {to}");
        }
        // 0.005 mm a turn: within the 0.012 mm the two clear for two turns, not for sixteen.
        assert_eq!([1.0, 8.0].map(|deep| read(0.505, false, (-deep, 0.0), none).takes()), [Some(true), Some(false)]);
        assert_eq!(groove(0.5, false, 0.0, 0.5 * THREAD_WIDTH, (-8.0, 0.0), none).takes(), Some(false));
        // Drawn beside it by what a clearance hole gives, and by more.
        let beside = |x: f64| {
            let solid = |q: V3| {
                let (turn, r) = (f64::atan2(q[1], q[0] - x) / std::f64::consts::TAU, f64::hypot(q[0] - x, q[1]));
                let off = ((turn - q[2] / 0.5 + 0.5).rem_euclid(1.0) - 0.5).abs() * 0.5;
                // The groove of a 60 degree thread: 0.4375 mm wide at the minor radius of 1.23 mm, 0.0625 mm at the major, 1.5 mm.
                r > 1.23 && (r > 1.5 || off > 0.031 + (1.5 - r) * 0.577)
            };
            read_bore(&solid, 3.0, 0.5, (-8.0, 0.0)).takes()
        };
        assert_eq!([0.0, 0.1, 0.13].map(beside), [Some(true), Some(true), None]);
        // Two stretches a relief parts, in line and not.
        let bands = |shift: f64| {
            let solid = |q: V3| {
                let z = if q[2] < -4.0 { q[2] + shift } else { q[2] };
                let turn = f64::atan2(q[1], q[0]) / std::f64::consts::TAU;
                !(-4.0..-3.0).contains(&q[2]) && (turn - z / 0.5 + 0.5 * THREAD_WIDTH).rem_euclid(1.0) >= THREAD_WIDTH
            };
            read_bore(&solid, 3.0, 0.5, (-8.0, 0.0)).takes()
        };
        assert_eq!([bands(0.0), bands(0.1)], [Some(true), Some(false)]);
    }

    /// A screw drawn narrower than the widest one made has the room it is drawn with, wherever its thread is asked about.
    #[test]
    fn a_screw_goes_as_far_as_it_is_drawn_narrow() {
        let groove = |wide: f64, pitch: f64| {
            move |q: V3| {
                let turn = f64::atan2(q[1], q[0]) / std::f64::consts::TAU;
                (turn - q[2] / pitch + 0.5 * wide).rem_euclid(1.0) < wide
            }
        };
        let rec = Data::new(serde_json::json!({"family": "iso4762", "dimensions": {"d": 3.0, "p": 0.5, "length": 8.0, "dk": 5.5, "k": 3.0}}));
        let spec = extract_fastener_spec(&rec, None, ([-2.75, -2.75, -8.0], [2.75, 2.75, 3.0]), false, true).expect("a screw");
        assert_eq!((spec.kind, spec.thread_diameter_mm, spec.thread_pitch_mm), (FastenerKind::Screw, Some(3.0), Some(0.5)));
        // 0.03 mm off over eight millimetres.
        let mate = |q: V3| if groove(THREAD_WIDTH, 0.502)(q) { 1.0 } else { -1.0 };
        for (wide, goes) in [(THREAD_WIDTH, false), (THREAD_WIDTH - 0.1, true)] {
            let screw = |q: V3| if groove(wide, 0.5)(q) { -1.0 } else { 1.0 };
            let pair = Meeting { spec: &spec, screw: &screw, mate: &mate };
            assert_eq!(other_thread(pair, &Rigid::IDENTITY), !goes, "{wide}");
            let read: Vec<_> = threads_about(pair, &Rigid::IDENTITY, (-9.0, 1.0)).iter().map(|t| t.1).collect();
            assert_eq!(read, [Some(goes)], "{wide}");
        }
    }
}
