//! Measure an insert pocket in the insert's frame, with its seat at z = length.
//! These are readings of the drawing, not a certificate of the finished print.
use ink_core::V3;
/// Catalog installation dimensions in mm, relative to a heat-set threaded insert
/// (`z = 0` at insertion/pilot end, `z = installed_length_mm` at flush boss top face).
#[derive(Clone, Copy, Debug)]
pub struct HeatSetMount {
    /// Embedded shank length from insertion end (`z = 0`) to boss top face (`z = installed_length_mm`).
    pub installed_length_mm: f64,
    pub cnc_kitchen: bool,
    /// Outer diameter of the embedded insert body (mm).
    pub outer_dia_mm: f64,
    /// Tapered pilot lead-in diameter (mm), if published.
    pub pilot_dia_mm: Option<f64>,
    /// A point on the lower edge of the pilot, (radius, height).
    tip: Option<(f64, f64)>,
    /// Recommended pilot hole diameter (mm).
    pub hole_dia_mm: Option<f64>,
    pub hole_max_mm: Option<f64>,
    pub hole_min_mm: Option<f64>,
    /// Minimum blind hole depth from the boss top face (mm), if published.
    pub blind_depth_min_mm: Option<f64>,
    /// Minimum thickness of a plate with a through hole (mm), where the maker asks for more
    /// than the insert's own length.
    pub through_min_mm: Option<f64>,
    /// Minimum radial boss wall thickness around the pilot hole (mm), if published.
    pub wall_min_mm: Option<f64>,
    /// Minimum outer boss diameter (mm), if published or derived from `boss-od` frame.
    pub boss_od_min_mm: Option<f64>,
}

/// `plastic` here means one that softens when heated, so the insert can be melted in. A name
/// that covers both kinds (polyester, resin, plastic) leaves the class open; phenolic never
/// melts, and PTFE and UHMW-PE do not flow around the knurl. The stock list skips words it
/// does not know, so the ones that say a plastic sets, or only imitates one, are read here.
pub fn host_class(material: &str) -> Option<&'static str> {
    let name = material.trim();
    if name.eq_ignore_ascii_case("metal") {
        return Some("metal");
    }
    let class = crate::materials::stock_class(name)?;
    let stocks = crate::materials::stocks(name);
    let melts = !stocks.iter().any(|s| matches!(s.name, "phenolic" | "polyester" | "resin") || s.name.starts_with("ptfe") || s.name.starts_with("uhmw"))
        && !name
            .to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| matches!(w, "epoxy" | "ester" | "vinylester" | "photopolymer" | "thermoset" | "thermosetting" | "like" | "sla"))
        && !stocks.iter().all(|s| matches!(s.name, "plastic" | "polymer"));
    (class != "plastic" || melts).then_some(class)
}

pub enum PilotFit {
    TooWide(f64),
    TooNarrow(f64),
    Within,
    Nominal,
    Unknown,
}

impl HeatSetMount {
    /// The only slack here is the roundoff of placing and unplacing the two parts.
    pub fn roundoff(&self, at: V3) -> f64 {
        32. * f64::EPSILON * at.into_iter().map(f64::abs).fold(self.outer_dia_mm, f64::max)
    }

    pub fn pilot_fit(&self, d: f64, at: V3) -> PilotFit {
        let err = self.roundoff(at);
        if let Some(max) = self.hole_max_mm.filter(|&max| d > max + err) {
            return PilotFit::TooWide(max);
        }
        if d >= self.outer_dia_mm - err {
            return PilotFit::TooWide(self.outer_dia_mm);
        }
        if let Some(min) = self.hole_min_mm.or(self.pilot_dia_mm).filter(|&min| d < min - err) {
            return PilotFit::TooNarrow(min);
        }
        if self.hole_min_mm.is_some() && self.hole_max_mm.is_some() {
            return PilotFit::Within;
        }
        if self.hole_dia_mm.is_some_and(|size| (d - size).abs() <= err) {
            if self.hole_max_mm.is_none() && self.hole_min_mm.is_none() { PilotFit::Nominal } else { PilotFit::Within }
        } else {
            PilotFit::Unknown
        }
    }
}

impl HeatSetMount {
    pub fn from_record(record: &serde_json::Value, frame: impl Fn(&str) -> Option<V3>) -> Option<Self> {
        if record.get("family").and_then(serde_json::Value::as_str) != Some("heat-set") {
            return None;
        }
        let pos = |v: Option<&serde_json::Value>| v.and_then(serde_json::Value::as_f64).filter(|x| x.is_finite() && *x > 0.0);
        let g = record.get("geometry")?;
        let inst = &record["installation"];
        let installed_length_mm = pos(g.get("installed-length")).or_else(|| pos(g.get("length")))?;
        let (hole_dia_mm, outer_dia_mm) = (pos(inst.get("hole-diameter")), pos(g.get("outer-d"))?);
        let pilot_dia_mm = pos(g.get("pilot-d"));
        let hole_max_mm = pos(inst.get("hole-diameter-max"));
        let hole_min_mm = pos(inst.get("hole-diameter-min"));
        let blind_depth_min_mm = pos(inst.get("blind-hole-depth-min"))
            .or_else(|| pos(inst.get("material-thickness-min")))
            .or_else(|| frame("hole-bottom").map(|t| installed_length_mm - t[2]).filter(|&d| d.is_finite() && d > 0.0));
        let through_min_mm = pos(inst.get("through-hole-depth-min")).or_else(|| pos(inst.get("material-thickness-min")));
        let wall_min_mm = pos(inst.get("wall-min"));
        let boss_od_min_mm = pos(inst.get("boss-od-min"))
            .or_else(|| frame("boss-od").map(|t| 2.0 * t[0].hypot(t[1])).filter(|&d| d.is_finite() && d > 0.0))
            .or_else(|| wall_min_mm.zip(hole_dia_mm).map(|(w, d)| d + 2.0 * w));
        Some(Self {
            cnc_kitchen: record["manufacturer"] == "CNC Kitchen",
            installed_length_mm,
            outer_dia_mm,
            pilot_dia_mm,
            tip: g["exterior"]["section"][1].as_array().and_then(|p| Some((p.first()?.as_f64()?, p.get(1)?.as_f64()?))),
            hole_dia_mm,
            hole_min_mm,
            hole_max_mm,
            blind_depth_min_mm,
            through_min_mm,
            wall_min_mm,
            boss_od_min_mm,
        })
    }

    pub fn wall_limit(&self, diameter: f64) -> Option<f64> {
        let from_boss = self.boss_od_min_mm.map(|od| (od - diameter) / 2.);
        self.wall_min_mm.or(from_boss).map(|w| w.max(from_boss.unwrap_or_default()))
    }

    pub fn guidance(&self, fdm: bool) -> &'static str {
        if self.cnc_kitchen && fdm {
            " CNC Kitchen typically adds 0.2 to 0.3 mm for smaller inserts before printing. Check the finished hole on this printer and material."
        } else {
            ""
        }
    }
}

#[derive(Debug)]
pub struct Seat {
    pub diameter: f64,
    pub offset: f64,
    pub round: bool,
    pub wall: f64,
    pub edge: V3,
    pub rim: V3,
    pub floor: V3,
    pub depth: Option<f64>,
    pub continues: bool,
    pub through: Option<f64>,
    /// A chamfer or vent opens a through hole before the far face, so `through` is
    /// the full bore and not the thickness of the plate.
    pub eased: bool,
    /// The depth ends where the wall opens rather than on a floor.
    pub opens: bool,
    pub interrupted: bool,
    pub blocked: bool,
}

/// Distance along a ray to the first change of side. Refine the bracket to
/// roundoff so a maker's nominal size needs no fit tolerance.
fn crossing(f: impl Fn(f64) -> f64, end: f64) -> Option<f64> {
    let mut a = 0.;
    let mut v = f(a);
    if v <= 0. || !v.is_finite() {
        return None;
    }
    for _ in 0..256 {
        let mut b = (a + v.max(end * 1e-7)).min(end);
        let next = f(b);
        if next <= 0. {
            if next == 0. {
                // A union can be zero on a shared face with solid on both
                // sides. Continue into the next piece in that case.
                let after = b + 32. * f64::EPSILON * end;
                if after < end && f(after) > 0. {
                    a = after;
                    v = f(a);
                    continue;
                }
                return Some(b);
            }
            for _ in 0..55 {
                let mid = (a + b) * 0.5;
                if mid == a || mid == b {
                    break;
                }
                if f(mid) > 0. {
                    a = mid;
                } else {
                    b = mid;
                }
            }
            return Some(b);
        }
        if b == end || !next.is_finite() {
            break;
        }
        a = b;
        v = next;
    }
    None
}

/// `f` is the host's signed distance in the insert frame. Measure the axis
/// from two perpendicular chords, then check the circle about that axis.
impl HeatSetMount {
    pub fn measure(&self, f: &dyn Fn(V3) -> f64, at: V3) -> Option<Seat> {
        let outer = self.outer_dia_mm;
        let length = self.installed_length_mm;
        let need = self.blind_depth_min_mm.unwrap_or(length);
        let err = self.roundoff(at);
        let z = length * 0.5;
        // Opposite chords find the centre even when the insert is
        // displaced. Two further sections give the direction of the bore.
        let centre = |w| {
            let axis = |x: f64, y: f64| crossing(|r| f([r * x, r * y, w]), outer);
            let [a, b, c, d] = [axis(1., 0.)?, axis(-1., 0.)?, axis(0., 1.)?, axis(0., -1.)?];
            let min = a.min(b).min(c).min(d);
            Some(if a.max(b).min(c.max(d)) - min <= err { (0., 0.) } else { ((a - b) * 0.5, (c - d) * 0.5) })
        };
        let (u, v) = centre(z)?;
        let (du, dv) = match (centre(length * 0.2), centre(length * 0.8)) {
            (Some((a, b)), Some((c, d))) => ((c - a) / (length * 0.6), (d - b) / (length * 0.6)),
            _ => (0., 0.),
        };
        let at_height = |x: f64, y: f64, w: f64| [u + du * (w - z) + x, v + dv * (w - z) + y, w];
        let directions: [_; 24] = std::array::from_fn(|j| (std::f64::consts::TAU * j as f64 / 24.).sin_cos());
        let mut radius = f64::INFINITY;
        let mut narrowest = f64::INFINITY;
        let mut wall = f64::INFINITY;
        let mut round = true;
        let mut edge = [0.; 3];
        let mut rim = [0.; 3];
        for height in [z, length * 0.2, length * 0.8] {
            if height != z && centre(height).is_none() {
                round = false;
                continue;
            }
            let mut contacts = [0.; 24];
            if f(at_height(0., 0., height)) < -err {
                continue;
            }
            for (j, (x, y)) in directions.into_iter().enumerate() {
                let ray = |r| f(at_height(r * x, r * y, height));
                let r = crossing(ray, outer)?;
                contacts[j] = r;
                narrowest = narrowest.min(r);

                if height == z && r < radius {
                    rim = at_height(r * x, r * y, height);
                    radius = r;
                }
                if r < radius - err {
                    round = false;
                }
                let start = r + 4. * err;
                if ray(start) >= 0. {
                    return None;
                }
                let thickness = crossing(|s| -ray(start + s), outer).map_or(outer, |s| (start + s) - r);
                if thickness < wall {
                    wall = thickness;
                    edge = at_height((r + wall) * x, (r + wall) * y, height);
                }
            }
            // Permit a peaked roof only where the pilot bears on at least a
            // semicircle, including two diametrically opposed contacts.
            round &= contacts.iter().filter(|&&r| r - radius <= err).count() >= 12 && (0..12).any(|i| contacts[i].max(contacts[i + 12]) - radius <= err);
        }
        if !radius.is_finite() {
            return None;
        }
        // Walk around the wall as well as along it. At each axial
        // section the distance to air bounds how far we may walk on the
        // arc before checking again, even for a slit between two rays.
        if let Some(limit) = self.wall_limit(2. * radius).filter(|&w| w > 0.) {
            for height in [z, length * 0.2, length * 0.8] {
                if centre(height).is_none() {
                    continue;
                }
                for j in 1..=8 {
                    let r = radius + limit * j as f64 / 9.;
                    let mut a: f64 = 0.;
                    for _ in 0..4096 {
                        if a >= std::f64::consts::TAU {
                            break;
                        }
                        let (x, y) = a.sin_cos();
                        let point = |r| at_height(x * r, y * r, height);
                        let v = f(point(r));
                        if !v.is_finite() {
                            return None;
                        }
                        if v > err {
                            // A peaked roof has material beyond its larger bore.
                            let inner = crossing(|t| f(point(t)), outer);
                            if inner.is_none_or(|t| t < r) {
                                let w = if inner.is_none() { 0. } else { (r - v - radius).max(0.) };
                                if w < wall {
                                    wall = w;
                                    edge = point(radius + w);
                                }
                            }
                        }
                        a += v.abs().max(limit / 90.) / r;
                    }
                    if a < std::f64::consts::TAU {
                        return None;
                    }
                }
            }
        }
        // The insert may be recessed. Locate the entrance on the solid
        // around the bore, rather than counting from the inserted part.
        let shoulder = radius + if wall <= err { outer * 0.5 - radius } else { wall.min(outer * 0.5) * 0.5 };
        let mut mouths: Vec<_> = directions
            .iter()
            .filter_map(|(x, y)| {
                let start = z;
                crossing(|t| -f(at_height(x * shoulder, y * shoulder, start + t)), length * 2.).map(|t| start + t)
            })
            .collect();
        mouths.sort_by(f64::total_cmp);
        let mouth = *mouths.get(mouths.len() / 2)?;
        // Follow the wall from the mouth to the bottom of the insert.
        // Trace along the material as well as outwards, so a narrow slot
        // between radial sections cannot disappear between them.
        let mut back = f64::INFINITY;
        let mut interrupted = false;
        for (x, y) in directions {
            let side = |r, h| -f(at_height(x * r, y * r, h));
            // Follow the knurl from the middle to its visible end. A
            // counterbore or groove can remove this support at any height.
            let grip = outer * 0.5;
            if side(grip, z) > err && crossing(|s| side(grip, z + s), z).is_some_and(|s| s < z - err) {
                interrupted = true;
            }
            if let Some(distance) = crossing(|s| side(shoulder, z - s), length * 2.) {
                back = back.min(mouth - z + distance);
            }
            let Some(limit) = self.wall_limit(2. * radius) else {
                continue;
            };
            for j in 1..=8 {
                let r = radius + limit * j as f64 / 9.;
                let end = length.min(mouth);
                let start = end - 8. * err;
                if let Some(distance) = crossing(|s| side(r, start - s), start)
                    && distance < start - err
                {
                    let w = start - distance;
                    let mut lo = radius;
                    let mut hi = r;
                    for _ in 0..48 {
                        let mid = (lo + hi) * 0.5;
                        if side(mid, w) > 0. {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    if hi - radius < wall {
                        edge = at_height(x * hi, y * hi, w);
                        wall = hi - radius;
                    }
                }
            }
        }
        // Where the edge of the bore first gives way on one bearing. It lies
        // too close to the bore to trace by distance, so bracket it axially
        // like the floor below. Trace further out for the thin cuts that
        // would slip between brackets. One that stops short of the bore
        // thins the wall and leaves the depth alone. Two joined solids read
        // zero on the face they share, so look just past each hit for air.
        let wall_end = |a: f64, out: f64| {
            let (x, y) = a.sin_cos();
            let side = |r, s| -f(at_height(x * r, y * r, z - s));
            let rim = crossing(|r| -side(r, 0.), outer)? + out;
            let far = length * 2.;
            let cuts = [outer * 0.5, shoulder].into_iter().filter_map(|r| crossing(|s| side(r, s), far)).map(|s| s + 8. * err);
            let mut stops: Vec<_> = (1..=32).map(|k| far * k as f64 / 32.).chain(cuts).collect();
            stops.sort_by(f64::total_cmp);
            let mut solid = 0.;
            loop {
                let mut hi = stops.iter().copied().find(|&s| s > solid && side(rim, s) <= 0.)?;
                let mut lo = stops.iter().copied().filter(|&s| s < hi).fold(solid, f64::max);
                for _ in 0..52 {
                    let m = (lo + hi) * 0.5;
                    if side(rim, m) > 0. {
                        lo = m;
                    } else {
                        hi = m;
                    }
                }
                if side(rim, hi + 8. * err) <= 0. {
                    return Some((mouth - z + hi, at_height(x * rim, y * rim, z - hi)));
                }
                solid = hi + 8. * err;
            }
        };
        // The lowest point of a slanted or curved exit falls between the
        // rays, so close in on it from the shortest one. Separate exits each
        // have their own, and the ray nearest the lowest may not be shortest.
        // A flat exit can hide the next one past either end.
        let pitch = std::f64::consts::TAU / 24.;
        let ends: [_; 24] = std::array::from_fn(|j| wall_end(pitch * j as f64, 4. * err));
        let drop = |j: usize| ends[j % 24].map_or(f64::INFINITY, |e| e.0);
        let shortest = (0..24).min_by(|&a, &b| drop(a).total_cmp(&drop(b))).unwrap_or(0);
        let mut opening: Option<(f64, V3)> = None;
        let mut bearing = 0.;
        let lowest = |j: usize| {
            let (a, b) = (drop(j + 23), drop(j + 1));
            drop(j) <= a.min(b) + err && drop(j) < a.max(b) - err
        };
        for j in (0..24).filter(|&j| ends[j].is_some() && (j == shortest || lowest(j))) {
            let (mut low, mut at) = (ends[j], pitch * j as f64);
            let mut step = pitch;
            for _ in 0..40 {
                step *= 0.5;
                for a in [at - step, at + step] {
                    if let Some(e) = wall_end(a, 4. * err).filter(|e| low.is_none_or(|o| e.0 < o.0)) {
                        (low, at) = (Some(e), a);
                    }
                }
            }
            if low.is_some_and(|e| opening.is_none_or(|o| e.0 < o.0)) {
                (opening, bearing) = (low, at);
            }
        }
        // On a slope even that step off the bore moves the exit. Take it back.
        if let Some(o) = &mut opening
            && let Some(e) = wall_end(bearing, 8. * err).filter(|e| (o.0 - e.0).abs() < 1024. * err)
        {
            o.0 += o.0 - e.0;
        }
        let reach = if back.is_finite() { back.max(need) } else { need.max(length) };
        let mut depth = None;
        let mut floor = [0.; 3];
        // Find the first shoulder, even with a screw passage below it. A
        // signed distance along the rim can stay near zero for the whole
        // bore, so bracket axially before refining the first hit.
        for (x, y) in directions {
            let inside = narrowest - 4. * err;
            let ray = |s| f(at_height(x * inside, y * inside, mouth - s));
            if ray(0.) < -err {
                round = false;
                continue;
            }
            let end = depth.unwrap_or(reach);
            let mut lo = 0.;
            for k in 1..=16 {
                let mut hi = end * k as f64 / 16.;
                if ray(hi) < -err {
                    for _ in 0..52 {
                        let m = (lo + hi) * 0.5;
                        if ray(m) < 0. {
                            hi = m;
                        } else {
                            lo = m;
                        }
                    }
                    depth = Some(hi);
                    floor = at_height(x * inside, y * inside, mouth - hi);
                    break;
                }
                lo = hi;
            }
        }
        let continues = depth.is_some_and(|d| f(at_height(0., 0., mouth - d - 4. * err)) > 0.);
        // Check the actual insertion face, centred and flush. A taper or a
        // smaller screw passage alone is not evidence of a blocked pilot.
        // A sloping entrance may allow a higher seat. A blockage must
        // persist even there.
        let tip = mouths.last()? - length;
        // A relief groove or a socket crossing the bore can look like the
        // back of a thin plate. It is a through hole only if this part never
        // returns along the bore. A ray that grazes a cavity wall until its
        // steps run out has not shown that.
        let empty_for = |far: f64| {
            depth.is_none()
                && back.is_finite()
                && directions.iter().all(|(x, y)| {
                    let mut s = 4. * err;
                    for _ in 0..4096 {
                        let gap = f(at_height(x * shoulder, y * shoulder, mouth - back - s));
                        if gap.is_nan() || gap <= 0. {
                            return false;
                        }
                        s += gap.max(length * 1e-4);
                        if s >= far {
                            return true;
                        }
                    }
                    false
                })
        };
        // A thin sleeve that carries the bore on below the part does not make
        // the part any thicker.
        if empty_for(length) && opening.is_none_or(|o| back < o.0) {
            opening = Some((back, at_height(shoulder, 0., mouth - back)));
        }
        // A chamfer or vent that opens the bore early in a thick enough plate
        // shortens the wall. It does not make the plate too thin.
        let through = empty_for(length * 1e4).then_some(opening.map_or(back, |o| o.0)).filter(|&t| t >= length - err || back < length - err);
        let eased = through.is_some_and(|t| t < back - 0.002);
        // The insert's end hangs in a cavity it cannot reach across.
        let unheld = through.is_none() && back < length - 0.002 && opening.is_some_and(|o| o.0 < length - 0.002) && empty_for(length);
        interrupted |= length > mouth + err;
        // A tilted or uneven rim gives no single plane for a flush seat.
        let blocked = unheld
            || mouths.last()? - mouths.first()? <= err
            // A possible clash within the two faces' combined 0.002 mm
            // resolution stays open. It never satisfies a depth minimum.
            && depth.is_some_and(|d| d < length - 0.002)
            && (f(at_height(0., 0., tip)) < -err
                || self.tip.is_some_and(|(r, w)| {
                    directions
                        .iter()
                        .all(|(x, y)| f(at_height(x * r, y * r, tip + w)) < -err)
                }));
        // Below an opening the bore is no longer a hole of this depth, however
        // far away its floor is.
        let opens = through.is_none() && opening.is_some_and(|o| depth.is_none_or(|d| o.0 < d));
        if let Some((d, at)) = opening.filter(|_| opens) {
            (depth, floor) = (Some(d), at);
        }
        Some(Seat { round, diameter: 2. * radius, offset: u.hypot(v), wall, edge, rim, floor, depth, continues: continues && !opens, blocked, through, eased, opens, interrupted })
    }
}

#[test]
fn an_insert_without_a_hole_size_does_not_supply_one() {
    let spec = serde_json::json!({"family": "heat-set", "geometry": {"outer-d": 4.7, "length": 5}});
    let mount = HeatSetMount::from_record(&spec, |_| None).unwrap();
    assert!(matches!(mount.pilot_fit(4., [0.; 3]), PilotFit::Unknown));
}

#[test]
fn only_a_plastic_that_melts_takes_an_insert() {
    for name in ["pla", "PETG", "abs plastic", "nylon", "PC-ABS", "hdpe", "polycarbonate", "vinyl", "thermoplastic"] {
        assert_eq!(host_class(name), Some("plastic"), "{name}");
    }
    for name in [
        "phenolic",
        "Phenolic plastic",
        "polyester",
        "PBT polyester",
        "resin",
        "SLA resin",
        "ABS-like resin",
        "ptfe",
        "PTFE sheet",
        "plastic",
        "polymer",
        "vinyl ester",
        "vinylester",
        "ABS-like photopolymer",
        "ABS-like SLA",
        "PP-like photopolymer",
        "nylon-filled epoxy",
        "nylon epoxy laminate",
        "thermoset, nylon-filled",
        "UHMW",
        "UHMWPE",
        "PE1000",
        "uhmw-pe",
    ] {
        assert_eq!(host_class(name), None, "{name}");
    }
    assert_eq!(host_class("aluminum-6061"), Some("metal"));
}
