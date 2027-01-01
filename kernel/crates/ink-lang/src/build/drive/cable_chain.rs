//! `(drive NAME (cable-chain LINK COUNT) (clamp PATH FRAME) (clamp PATH FRAME) OPTION ...)`: a cable chain (drag chain,
//! energy chain) between two parts that move apart along it (std.ink, a cable chain between two clamps).
//!
//! Its links are rigid parts and stay so: NAME is an assembly of COUNT of LINK, each placed on the next where the two
//! clamps' frames put it. So a link keeps its colours, mass and record, and is drawn, weighed and held clear as any part
//! that moves. What the drive adds is that they are one thing: bought as one, bent into place as one, their own hinges
//! the maker's. The solved chain stays with the assembly, for what lies in it to follow ([`Doc::chain_path`]).
use super::*;
use crate::model::{CableChain, ChainRoom, Kind};

const USAGE_CABLE_CHAIN: &str = "usage: (drive NAME (cable-chain LINK COUNT) (clamp PATH FRAME) (clamp PATH FRAME) OPTION ...): LINK a body, one link \
                     (two for a chain of two in turn, (cable-chain LINK LINK COUNT)), that names its hinges (frame hinge-a F) and (frame hinge-b F) and says \
                     (attr bend-radius MM) and, for what lies in it, (attr cable-chain (data width MM inside MM outside MM cable MM)); PATH FRAME the hinge the chain's end turns on, x the way the \
                     chain leaves it, z along the pin, instances placed above, link 0's hinge-a at the first; OPTION (climb PATH POINT [FROM]), the edge its run \
                     is lifted over, (fit MM). `ink spec --section Drives`";
const RADIUS: &str = "a link says the least radius the line of its hinges bends to, its maker's: (attr bend-radius 28)";
/// How far out of line two clamps may be, as a cosine.
const IN_LINE: f64 = 1.0 - 1e-9;
/// The most of its whole height, outside to outside, a chain climbs. Past it the bend, shrinking as it comes to the edge,
/// goes back faster than the clamp goes on (std's course would have two answers).
const MOST_CLIMB: f64 = 0.2;
/// The tightest a chain is drawn, its radius over its pitch: two links on their way into the bend are drawn under a
/// hundredth of a pitch off their hinge there, and further where they are longer (the tightest sold, igus 04 at 15 mm: 0.9).
const TIGHTEST: f64 = 0.8;
/// How much wider than the minimum before the bend claim also calls attention to possible sag.
const SAGS: f64 = 1.1;

struct Clamp {
    path: String,
    at: Sexp,
    /// The end's hinge, in its part's own coordinates and in the assembly's.
    local: Xf,
    xf: Xf,
}

/// How far the links `pitch` long, reaching `long` from their middle and `outside` across, come out of a run that turns into a
/// bend of radius r: below it anywhere, and to the bend's inside short of `outside` from where it starts. They stand as std's
/// `cable-chain-link` puts them, their middle between two places on the chain's line and their way the mean of its own. That is
/// asked at every hundredth or so of a millimetre, and a corner goes no farther between two of those than is added. A link
/// tips the more the tighter the bend: r is the least it comes to.
fn tipping(pitch: f64, long: f64, outside: f64, r: f64) -> (f64, f64) {
    const PLACES: usize = 1024;
    let rho = pitch / (2.0 * (0.5 * pitch / r).min(1.0).asin());
    let step = pitch / PLACES as f64;
    let off = 0.5 * step * (1.0 + long.hypot(outside) / rho);
    let at = |s: f64| if s < 0.0 { [s, 0.0] } else { [r * (s / rho).sin(), r * (1.0 - (s / rho).cos())] };
    let turned = |s: f64| 0.5 * s.max(0.0).powi(2) / rho;
    let (mut under, mut within) = (outside, outside);
    for k in 0.. {
        let s = -pitch + k as f64 * step;
        let (a, b, way) = (at(s), at(s + pitch), (turned(s + pitch) - turned(s)) / pitch);
        // (From where a link stands across the runs, it is as from the other run.)
        if way >= std::f64::consts::FRAC_PI_2 {
            break;
        }
        let (sin, cos, mid) = (way.sin(), way.cos(), [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]);
        let corner = |along: f64, across: f64| [mid[0] + along * cos - across * sin, mid[1] + along * sin + across * cos];
        under = under.max(-corner(-long, -outside)[1]);
        let (back, front) = (corner(-long, outside), corner(long, outside));
        let cut = off - outside;
        if back[0] <= cut {
            within = within.max(front[1].min(back[1] + (cut - back[0]) * sin / cos));
        }
    }
    (under + off, within + off)
}

/// Exactly an axis where it is one to rounding.
fn snapped(v: [f64; 3]) -> [f64; 3] {
    match (0..3).find(|&k| v[k].abs() > 1.0 - 1e-12) {
        Some(k) => std::array::from_fn(|i| if i == k { v[k].signum() } else { 0.0 }),
        None => v,
    }
}

impl Doc {
    /// One link of a chain: the body it is, and its middle, x to its far hinge, y to the inside of the bend.
    fn chain_link(&mut self, e: &Sexp, name: &str) -> R<(Body, f64, Xf)> {
        let child = self.resolve_child(e, &format!("{name}/link"), Vec::new())?;
        let Some(body) = self.body(&child).cloned() else {
            return Err(self.err_hint(
                e,
                format!("a chain's LINK is one body: '{child}' is an assembly"),
                Some("make the link's pieces one body, (body link (shape (min ...)))".into()),
            ));
        };
        if self.g.depends_on_t(body.shape) {
            return Err(self.err(e, format!("link '{child}' changes with t: a chain's links are rigid")));
        }
        let hinge = |n: &str| -> R<([[f64; 3]; 3], [f64; 3])> {
            let Some((_, xf)) = body.frames.iter().find(|(m, _)| m == n) else {
                let hint = "a link names its two hinges: (frame hinge-a F) and (frame hinge-b F), each on the middle of its pin, x toward the next link and z along \
                            the pin, so that the chain bends clockwise about z";
                return Err(self.err_hint(e, format!("link '{child}' has no frame '{n}'"), Some(hint.into())));
            };
            if xf.r.iter().flatten().chain(&xf.t).any(|&f| self.g.constant_value(f).is_none()) {
                return Err(self.err(e, format!("link '{child}': its frame '{n}' is where it is for good: a chain's pitch reads no t and no param")));
            }
            let axis = |j: usize| std::array::from_fn(|i| self.load_eval(xf.r[i][j]));
            Ok(([axis(0), axis(1), axis(2)], xf.t.map(|f| self.load_eval(f))))
        };
        let ((a, oa), (b, ob)) = (hinge("hinge-a")?, hinge("hinge-b")?);
        let to: [f64; 3] = std::array::from_fn(|i| ob[i] - oa[i]);
        let pitch = dot(to, to).sqrt();
        if !(pitch > 0.0 && dot(to, a[0]) >= pitch * IN_LINE && dot(a[2], b[2]) >= IN_LINE) {
            let hint = "hinge-a's x points at hinge-b, and the z of each is along its pin, the same way";
            return Err(self.err_hint(e, format!("link '{child}': its hinge-b is not ahead of its hinge-a along hinge-a's x, their pins alike"), Some(hint.into())));
        }
        let (x, up) = (snapped(a[0]), snapped(a[2].map(|v| -v)));
        let y = cross(up, x);
        let mut n = |v: f64| self.g.constant(v);
        let middle = Xf { r: std::array::from_fn(|i| [x[i], y[i], up[i]].map(&mut n)), t: std::array::from_fn(|i| n(0.5 * (oa[i] + ob[i]))) };
        Ok((body, pitch, middle))
    }

    pub(super) fn drive_cable_chain(&mut self, c: &Sexp, parts: &[Sexp], name: String, member: &[Sexp]) -> R<()> {
        let bad = |me: &Self, at: &Sexp, msg: &str| me.err_hint(at, msg, Some(USAGE_CABLE_CHAIN.into()));
        let asm = self.building.as_ref().unwrap().asm.name.clone();
        let whole = format!("{asm}/{name}");
        let (link_at, count_at) = match member {
            [links @ .., count] if matches!(links.len(), 1 | 2) => (links, count),
            _ => return Err(bad(self, &parts[2], "a cable chain is (cable-chain LINK COUNT)")),
        };
        let count = self.drive_number(count_at, "a cable chain's COUNT")?;
        let Some(count) = self.g.as_const(count).filter(|n| *n >= 3.0 && n.fract() == 0.0 && *n <= 10_000.0) else {
            return Err(self.err(count_at, "a cable chain's COUNT is its links, a whole number of 3 or more fixed when the model loads"));
        };
        let links = link_at.iter().map(|l| self.chain_link(l, &name)).collect::<R<Vec<_>>>()?;
        let pitch = links[0].1;
        if links.iter().any(|l| (l.1 - pitch).abs() > 1e-9 * pitch) {
            return Err(self.err(&parts[2], format!("the two links of a chain have one pitch: these are {pitch} and {} mm from hinge to hinge", links[1].1)));
        }
        if let [a, b] = &links[..]
            && a.0.file != b.0.file
        {
            let hint = "the two links of a chain in turn are one chain's, bought and made as one: (cable-chain chain.link chain.inner-link COUNT)";
            return Err(self.err_hint(&link_at[1], format!("links '{}' and '{}' are of two chains", a.0.name, b.0.name), Some(hint.into())));
        }
        // What every kind of its links says: the most any asks of a bend, and the least room any has.
        let facts: Vec<Option<Value>> = links.iter().map(|l| l.0.attrs.iter().find(|(k, _)| k == "cable-chain").map(|(_, v)| v.clone())).collect();
        let fact = |me: &Self, k: &str| {
            let each = facts.iter().map(|f| f.as_ref().and_then(|f| me.record_number(f, k)).filter(|v| *v > 0.0 && v.is_finite()));
            // (No kind that says nothing lets in a thicker cable than one that says how thick.)
            let each = if k == "cable" { each.filter(Option::is_some).collect() } else { each.collect::<Option<Vec<f64>>>() };
            each.and_then(|v| v.into_iter().reduce(f64::min))
        };
        // The rooms they leave, each kind's cut by the other's.
        let parted = |f: &Option<Value>| -> Option<Vec<ChainRoom>> {
            let Some(Value::Data(d)) = f else { return Some(Vec::new()) };
            let one = |p: &serde_json::Value| {
                let [left, right, low, high] = &p.as_array()?[..] else { return None };
                Some(ChainRoom { left: left.as_f64()?, right: right.as_f64()?, low: low.as_f64()?, high: high.as_f64()? })
            };
            d.value().get("lanes").map_or(Some(Vec::new()), |l| l.as_array()?.iter().map(one).collect())
        };
        let mut lanes: Vec<ChainRoom> = Vec::new();
        for (k, f) in facts.iter().enumerate() {
            let of = |k: &str| f.as_ref().and_then(|f| self.record_number(f, k)).filter(|v| *v > 0.0 && v.is_finite());
            let (Some(width), Some(inside), Some(outside)) = (of("width"), of("inside"), of("outside")) else {
                lanes.clear();
                break;
            };
            let whole = ChainRoom { left: -0.5 * width, right: 0.5 * width, low: -outside, high: inside };
            let cut = |a: &ChainRoom, b: &ChainRoom| ChainRoom { left: a.left.max(b.left), right: a.right.min(b.right), low: a.low.max(b.low), high: a.high.min(b.high) };
            let Some(own) = parted(f) else {
                let msg = format!(
                    "link '{}': its lanes are (vec (vec LEFT RIGHT LOW HIGH) ...), mm across it from its middle and from its hinges' line toward the inside of the bend",
                    links[k].0.name
                );
                return Err(self.err(&link_at[k], msg));
            };
            let mut own: Vec<ChainRoom> = own.iter().map(|r| cut(&whole, r)).collect();
            let of = |r: &ChainRoom| format!("(vec {} {} {} {})", r.left, r.right, r.low, r.high);
            let shared = |a: &ChainRoom, b: &ChainRoom| Some(cut(a, b)).filter(|r| r.right > r.left && r.high > r.low);
            if let Some((a, b)) = own.iter().enumerate().flat_map(|(i, a)| own[..i].iter().map(move |b| (b, a))).find(|(a, b)| shared(a, b).is_some()) {
                return Err(self.err(&link_at[k], format!("link '{}': two of its lanes, {} and {}, are partly one room", links[k].0.name, of(a), of(b))));
            }
            if own.is_empty() {
                own.push(whole);
            }
            lanes = if k == 0 { own } else { lanes.iter().flat_map(|a| own.iter().map(move |b| cut(a, b))).collect() };
            lanes.retain(|r| r.right > r.left && r.high > r.low);
        }
        let mut least_of: Option<(NodeId, f64)> = None;
        for ((body, ..), at) in links.iter().zip(link_at) {
            let radius = body.attrs.iter().find(|(k, _)| k == "bend-radius").map(|(_, v)| v.clone());
            // (A param may say it, a chain's stock radii: it is read as one, not as its value now.)
            let radius = radius.map(|r| self.as_field(r, at)).transpose()?.filter(|f| !self.g.depends_on_t(*f) && !self.g.depends_on_spatial(*f));
            let Some((f, r)) = radius.map(|f| (f, self.load_eval(f))).filter(|(_, r)| *r > 0.0 && r.is_finite()) else {
                return Err(self.err_hint(at, format!("link '{}' does not say the least radius it bends to, a number that does not change", body.name), Some(RADIUS.into())));
            };
            if r < TIGHTEST * pitch {
                let msg = format!(
                    "link '{}' bends to {r} mm and is {pitch} mm long: links longer than 1.25 of the radius they bend to part at their hinges as they are drawn",
                    body.name
                );
                return Err(self.err_hint(at, msg, Some(RADIUS.into())));
            }
            least_of = Some(least_of.map_or((f, r), |(g, s)| (self.g.max(g, f), s.max(r))));
        }
        let (r_least, least) = least_of.expect("a chain has a link");

        let (mut clamps, mut climb, mut fit): (Vec<Clamp>, Option<([NodeId; 3], Sexp, Option<f64>)>, Option<NodeId>) = (Vec::new(), None, None);
        for s in &self.expand_for(&parts[3..])? {
            let Some((head, args)) = s.head_args() else { return Err(bad(self, s, "bad drive clause")) };
            match (head, args) {
                ("clamp", [path_at, frame]) => {
                    let (path, part) = self.cable_part(path_at)?;
                    let hint = "a clamp's FRAME is the hinge the chain's end turns on, a frame its part names or (at ...) in its coordinates: x the way the chain leaves it, z along the pin";
                    let local = self.frame_on(&path, frame, hint)?;
                    let xf = self.compose(&local, &part);
                    clamps.push(Clamp { path, at: path_at.clone(), local, xf });
                }
                ("clamp", _) => return Err(bad(self, s, "a cable chain's end is (clamp PATH FRAME)")),
                ("climb", [path_at, point, from @ ..]) if climb.is_none() && from.len() < 2 => {
                    let (path, part) = self.cable_part(path_at)?;
                    let o = self.station_point(&path, path_at, &part, point, "the edge a chain climbs over", USAGE_CABLE_CHAIN)?;
                    let from = match from {
                        [e] => {
                            let f = self.drive_number(e, "where a chain leaves what it lies on")?;
                            let Some(f) = self.g.as_const(f).filter(|v| *v >= pitch) else {
                                let msg =
                                    format!("a climb's FROM is how far along its run the chain leaves what it lies on, a link ({pitch} mm) or more, fixed when the model loads");
                                return Err(self.err(e, msg));
                            };
                            Some(f)
                        }
                        _ => None,
                    };
                    climb = Some((o.map(|f| self.still(f)), s.clone(), from));
                }
                ("fit", [e]) if fit.is_none() => fit = Some(self.drive_number(e, "a drive's fit")?),
                ("tension" | "length" | "links" | "teeth" | "advance" | "phase", _) => {
                    return Err(bad(self, s, &format!("a cable chain is so many links between its clamps and pulls nothing: it has no ({head} ...)")));
                }
                ("attr", _) => return Err(bad(self, s, "a cable chain is made of its LINK: its attributes are that body's")),
                _ => return Err(bad(self, s, &format!("'{head}' is not a cable chain's clamp or option, or is given twice"))),
            }
        }
        if clamps.len() != 2 {
            return Err(bad(self, c, "a cable chain is held at its two ends: (clamp PATH FRAME) twice"));
        }

        // (What only moves both clamps goes with them. Which run goes over the edge is chosen once too.)
        let read = clamps.iter().map(|clamp| (format!("the direction of clamp '{}'", clamp.path), clamp.xf.r.concat()));
        let edge = climb.as_ref().map(|(edge, ..)| ("the climb between its clamps".to_string(), [clamps[0].xf.t, clamps[1].xf.t, *edge].concat()));
        let read: Vec<_> = read.chain(edge).collect();
        self.drive_unsettled(c, &name, read)?;

        // Where the clamps are as the model loads gives the plane: x the way both ends leave, y from the run the solved
        // chain starts with to the other.
        let load = |me: &Self, f: [NodeId; 3]| f.map(|f| me.load_eval(f));
        let axis = |x: &Xf, j: usize| [x.r[0][j], x.r[1][j], x.r[2][j]];
        let (x0, x1) = (load(self, axis(&clamps[0].xf, 0)), load(self, axis(&clamps[1].xf, 0)));
        let (z0, z1) = (load(self, axis(&clamps[0].xf, 2)), load(self, axis(&clamps[1].xf, 2)));
        let say = |v: [f64; 3]| format!("({:.4} {:.4} {:.4})", v[0], v[1], v[2]);
        if !(dot(x0, x1) >= IN_LINE) {
            let msg = format!(
                "the chain leaves '{}' along {} and '{}' along {}: its two ends leave the same way, for it turns half round between them",
                clamps[0].path,
                say(x0),
                clamps[1].path,
                say(x1)
            );
            let hint = "turn one clamp's frame, x the way the chain goes from it. A chain that turns a quarter, runs on round a circle, or twists is not drawn";
            return Err(self.err_hint(&clamps[1].at, msg, Some(hint.into())));
        }
        if !(dot(z0, z1).abs() >= IN_LINE) {
            let msg = format!(
                "the chain's pins at '{}' are along {} and at '{}' along {}: a chain bends in one plane, its pins parallel",
                clamps[0].path,
                say(z0),
                clamps[1].path,
                say(z1)
            );
            return Err(self.err_hint(&clamps[1].at, msg, Some("the z of a clamp's frame is along the pin".into())));
        }
        let origins = [0, 1].map(|k| clamps[k].xf.t);
        let origins = origins.map(|o| o.map(|f| self.still(f)));
        let at = origins.map(|o| load(self, o));
        let x = snapped(x0);
        let to = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] { std::array::from_fn(|i| b[i] - a[i]) };
        let mut y = snapped(cross(z0, x));
        let apart = dot(to(at[0], at[1]), y);
        if apart < 0.0 {
            y = y.map(|v| -v);
        }
        let apart = apart.abs();
        if !(apart > 1.05 * pitch) {
            let msg = format!(
                "the chain's two runs are {apart:.3} mm apart, too near for links {pitch} mm long to turn between them: it bends to {least} mm, runs {} mm apart",
                2.0 * least
            );
            return Err(self.err_hint(&clamps[1].at, msg, Some("move a clamp square to the run, across the chain's pins".into())));
        }
        // A climb is of the run its edge is nearer to: the chain is solved from that end.
        let from_last = climb.as_ref().is_some_and(|(o, ..)| dot(to(at[0], load(self, *o)), y) > 0.5 * apart);
        let base = usize::from(from_last);
        if from_last {
            y = y.map(|v| -v);
        }
        let plane = Plane { x, y, n: cross(x, y) };
        let from_base = |me: &mut Self, p: [NodeId; 3]| -> [NodeId; 3] { std::array::from_fn(|i| me.g.sub(p[i], origins[base][i])) };
        let v = from_base(self, origins[1 - base]);
        let [m, g, off] = [plane.x, plane.y, plane.n].map(|a| self.along(v, a)).map(|f| self.still(f));

        // How far a link reaches from its hinges' line, out of the bend and along its pins, and from its middle along that line.
        let (mut reach, mut shapes) = ([0.0f64; 3], Vec::new());
        let middles: Vec<Xf> = links.iter().map(|l| l.2).collect();
        for (body, _, middle) in &links {
            let back = self.inverse(middle);
            let shape = self.to_world(&Value::Field(body.shape, None), &back);
            shapes.push(self.as_field(shape.clone(), c)?);
            self.args.push(("drive.link".into(), shape));
            let sym = |k: &str| Sexp::new(SK::Sym(k.to_string()), c.line, c.col);
            let found = self.eval(&Sexp::new(SK::List([sym("bounds"), sym("drive.link")].into()), c.line, c.col), &mut self.arg_env());
            self.args.pop();
            let Value::Vec(corners) = found? else { unreachable!("bounds gives two corners") };
            let corner = |k: usize| self.point_of(&corners[k], c).map(|p| p.map(|f| self.load_eval(f)));
            let (lo, hi) = (corner(0)?, corner(1)?);
            reach = [reach[0].max(-lo[1]), reach[1].max(hi[2]).max(-lo[2]), reach[2].max(hi[0]).max(-lo[0])];
        }
        let [outside, side, long] = reach;
        let fld = |f: NodeId| Value::Field(f, None);
        let num = |me: &mut Self, v: f64| Value::Field(me.g.constant(v), None);
        // How far a run that climbs is tilted, at most.
        let mut tilted = 0.0;
        let over = match &climb {
            None => Vec::new(),
            Some((o, at, from)) => {
                let q = from_base(self, *o);
                let (ex, ey) = (self.along(q, plane.x), self.along(q, plane.y));
                let (ex, ey) = (self.still(ex), self.still(ey));
                let (far, high) = (self.load_eval(ex), self.load_eval(ey) + outside);
                // Unsaid, a link lies straight before its knee begins, however far it is tilted.
                let tilt = |from: f64| (high - outside).atan2(far - from) + ((outside + 0.5) / (far - from).hypot(high - outside)).min(1.0).asin();
                let from = from.unwrap_or_else(|| (0..32).fold(pitch, |from, _| pitch + least * (0.5 * tilt(from)).tan() + 1e-6));
                if high <= 0.0 {
                    let msg = format!("the chain's run already passes {:.3} mm clear of this edge: it climbs over nothing there", -high);
                    return Err(self.err_hint(at, msg, Some("leave the climb out, or give the edge that stands in its way".into())));
                }
                let all = apart + 2.0 * outside;
                if high > MOST_CLIMB * all {
                    let msg = format!(
                        "this edge stands {high:.3} mm into the chain's way, over a fifth of its height ({all:.3} mm, outside to outside): a chain is not lifted so far in its bend"
                    );
                    return Err(self.err_hint(at, msg, Some("move the obstacle or the clamp; what stands higher is what the chain lies on".into())));
                }
                // The bend meets the edge this far short of it, flat until then: its knee is behind it by then.
                let first = (high * (all - high)).sqrt();
                if from + pitch > far - first {
                    let msg = format!(
                        "the chain's bend meets this edge with its middle {:.3} mm along the run, and it is to climb from {from:.3} mm: it has to leave what it lies on a link or more before",
                        far - first
                    );
                    return Err(self.err_hint(at, msg, Some("an edge so near the clamp is the clamp's own height: raise that end over it".into())));
                }
                tilted = tilt(from);
                vec![fld(ex), fld(ey), num(self, from)]
            }
        };
        let smooth = 0.5 * apart - pitch / (2.0 * (pitch / apart).asin());
        let args = vec![num(self, pitch), num(self, count), fld(r_least), fld(g), fld(m), num(self, outside), num(self, smooth), Value::list(over)];
        let course = self.std_call("cable-chain-course", args, c)?;

        // Its links: the part each is, with the solved chain beside what it says of itself.
        let Value::Vec(runs) = self.std_call("cable-chain-runs", vec![course.clone()], c)? else { unreachable!("cable-chain-runs gives five numbers") };
        let of = |me: &mut Self, k: usize| me.as_field(runs[k].clone(), c);
        let (first, last, knee, best, known) = (of(self, 0)?, of(self, 1)?, of(self, 2)?, of(self, 3)?, of(self, 4)?);
        let Value::Vec(solved) = &course else { unreachable!("a course is a vec") };
        let radius = self.as_field(solved[8].clone(), c)?;
        let n = |v: f64| serde_json::Number::from_f64(v).map_or(serde_json::Value::Null, serde_json::Value::Number);
        let room = ["width", "inside", "outside", "cable"].map(|k| (k, fact(self, k)));
        let said: serde_json::Map<String, serde_json::Value> = room.iter().map(|(k, v)| (k.to_string(), v.map_or(serde_json::Value::Null, n))).collect();
        let runs = if from_last { [last, first] } else { [first, last] };
        let data = serde_json::json!({
            "member": "cable-chain", "link": links[0].0.name, "links": count, "pitch": pitch, "length": pitch * count, "closed": false, "least_radius": least,
            "radius": n(self.load_eval(radius)), "sags": self.load_eval(radius) > SAGS * least, "room": said, "plane": {"normal": plane.n, "x": plane.x, "y": plane.y},
            "stations": clamps.iter().zip(runs).map(|(s, l)| serde_json::json!({"kind": "clamp", "part": s.path, "straight": n(self.load_eval(l))})).collect::<Vec<_>>(),
        });
        let data = Value::Data(Data::new(data));
        let mut made_of = Vec::new();
        for (k, (body, _, middle)) in links.into_iter().enumerate() {
            let own = format!("{whole}/{}", ["link", "link-in-turn"][k]);
            let mut attrs: Vec<(String, Value)> = body.attrs.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            attrs.push(("drive".into(), data.clone()));
            // What its part was made with, for whoever draws the link from its part's source.
            if let Some(rec) = &mut self.construction {
                let arguments = rec.arguments.get(&body.name).cloned().unwrap_or_default();
                rec.arguments.insert(own.clone(), arguments);
            }
            let of = body.of.clone().unwrap_or_else(|| body.name.clone());
            let shape = self.drive_marked(body.shape);
            self.made_kept(Body { name: own.clone(), shape, of: Some(of), attrs: Attrs::new(attrs), ..body });
            made_of.push((own, self.inverse(&middle)));
        }
        let half_turn = {
            let (one, no, zero) = (self.g.constant(1.0), self.g.constant(-1.0), self.g.constant(0.0));
            Xf { r: [[no, zero, zero], [zero, one, zero], [zero, zero, no]], t: [zero; 3] }
        };
        // An end link whose run is straight past it at every moment stays on its clamp, and is placed as that is.
        let [first_stays, last_stays] = [knee, last].map(|f| self.over_motion(f).is_some_and(|(least, _)| least >= pitch));
        let on_clamps = {
            let [one, no, zero, half] = [1.0, -1.0, 0.0, 0.5 * pitch].map(|v| self.g.constant(v));
            let on = |x: NodeId, y: NodeId, w: NodeId| Xf { r: [[w, zero, zero], [zero, w, zero], [zero, zero, one]], t: [x, y, zero] };
            let past = self.g.add(m, half);
            [first_stays.then(|| on(half, zero, one)), last_stays.then(|| on(past, g, no))]
        };
        let mut instances = Vec::new();
        for k in 0..count as usize {
            // Told from its other end, a link is the same link turned round about its y.
            let along = if from_last { count as usize - 1 - k } else { k };
            let on_clamp = if along == 0 { on_clamps[0] } else { on_clamps[1].filter(|_| along + 1 == count as usize) };
            let mut at = match on_clamp {
                Some(at) => at,
                None => {
                    let k_at = num(self, along as f64);
                    let Value::Frame(at, _) = self.std_call("cable-chain-link", vec![course.clone(), k_at], c)? else { unreachable!("cable-chain-link gives a frame") };
                    at
                }
            };
            if from_last {
                at = self.compose(&half_turn, &at);
            }
            let (body, back) = &made_of[k % made_of.len()];
            let at = self.compose(back, &at);
            instances.push(Instance::of(format!("link-{k}"), body.clone(), at));
        }
        let end = instances.len() - 1;
        let place = {
            let mut cst = |v: f64| self.g.constant(v);
            Xf { r: std::array::from_fn(|i| [plane.x[i], plane.y[i], plane.n[i]].map(&mut cst)), t: origins[base] }
        };
        let now = self.load_eval(radius);
        let bends = self.over_motion(radius).map_or([now; 2], |(lo, hi)| [lo, hi]);
        let nominal = self.building.as_ref().unwrap().unsettled.is_some() || self.drive_allowance(&[radius]).is_some();
        let across = if from_last { plane.y.map(|v| -v) } else { plane.y };
        // Two runs, and what its links pass over in the bend and as they tip into it from either run. How the bend stands to them is
        // the same however long they are. A run lifted over something is as high as the bend's middle at most.
        let middle = self.g.add(last, m);
        let ranges = [m, g, first, last, middle, knee].map(|f| self.over_motion(f));
        // How far off its clamp the second link's first hinge is at the least, with no run at all.
        let rho = 0.5 * pitch / (0.5 * pitch / bends[0]).min(1.0).asin();
        let second = pitch.min(bends[0] * (pitch / rho).min(std::f64::consts::FRAC_PI_2).sin());
        let swept = (|| {
            if nominal {
                return None;
            }
            let (m, up, runs) = (ranges[0]?, ranges[1]?, [ranges[2]?, ranges[3]?]);
            let (bend, knee) = ([ranges[4]?, ranges[3]?], ranges[5]?);
            let reach = [-side, side];
            let (half, past) = (0.5 * pitch, long - 0.5 * pitch);
            let far = |r: f64| long.hypot((r * r - half * half).max(0.0).sqrt() + outside);
            let walls = ["outside", "inside"].map(|k| fact(self, k).unwrap_or(0.0).clamp(0.0, outside));
            let (under, within) = tipping(pitch, long, outside, bends[0]);
            // A run that climbs turns its links at its knee too, and into the bend from there.
            let low = match (climb.is_some(), past <= half) {
                (false, _) => under,
                (true, true) => under.max(outside + past * (tilted + 2.0 * (half / bends[0]).min(1.0).asin()).min(std::f64::consts::FRAC_PI_2).sin()),
                (true, false) => outside + past,
            };
            // However near its clamp a chain bends, no link but the end one comes nearer it than from that hinge back. (It stands
            // off its hinges by up to pitch^2 / 250 r as it tips: std.)
            let from = (second - past.hypot(outside) - pitch * pitch / (200.0 * bends[0])).min(bends[0] - outside);
            // The other hinge, from the first solved's and from the last's.
            let of = |k: usize| {
                let (run, there, bend) = (runs[k], if k == 0 { m.0 } else { -m.1 }, bend[k]);
                let climbs = |here: usize| climb.is_some() && k == here;
                let (near, inner) = if climbs(0) { (up.1 - bends[0], under.max(within)) } else { (0.0, within) };
                // Up to the bend's middle a tilted run is r + r / cos off the other, and more by its links' half height.
                let (other, over) = if climbs(1) { (bends[0] * (1.0 + tilted.cos()), low) } else { (up.0, under) };
                let (tips, turns, down) = (bend.0 - pitch - past, bend.0 - outside, if climbs(1) { under } else { low });
                // (Over the end link here one that tips is left what that reaches past its own walls, where wires come out of it:
                // `outside` is a box's and a little over.)
                let knees = [[from.max(knee.0 - pitch - past), pitch], [-low, -walls[0]], reach];
                let all = [
                    [[pitch, run.1.max(pitch)], [if climbs(0) { -low } else { -outside }, near + outside], reach],
                    [[there - past.max(outside), bend.1], [other - outside, up.1 + if climbs(1) { low } else { outside }], reach],
                    [[from.max(turns), bend.1 + far(bends[1])], [-down, up.1 + over], reach],
                    [[turns, from], [outside, up.1 + over], reach],
                    [[from.max(tips), turns], [-down, -walls[0]], reach],
                    [[from.max(tips), turns], [walls[1], near + inner], reach],
                    [[tips, turns], [other - under.max(within), up.1 + over], reach],
                ];
                all.into_iter().chain(climbs(0).then_some(knees)).filter(|b| b.iter().all(|s| s[0] < s[1])).collect::<Vec<_>>()
            };
            Some(if from_last { [of(1), of(0)] } else { [of(0), of(1)] })
        })();
        // An end link lies straight at its clamp, or turns about its hinge there where the chain's run is shorter: its middle is
        // half way between two places of the chain's line, and its way the mean of the line's.
        let end_links = [0, 1].map(|k| {
            let run = ranges[2 + if from_last { 1 - k } else { k }].map_or(0.0, |r| r.0.clamp(0.0, pitch));
            let sin = ((pitch - run).powi(2) / (2.0 * rho * pitch)).min(std::f64::consts::FRAC_PI_2).sin();
            let (back, up) = (0.5 * if run < pitch { second } else { pitch }, 0.5 * bends[0] * (1.0 - ((pitch - run) / rho).min(std::f64::consts::PI).cos()));
            [[back - long - outside * sin, 0.5 * pitch + long + outside * sin], [-outside - long * sin, outside + up + long * sin], [-side, side]]
        });
        let aside = if self.g.as_const(off) == Some(0.0) { Some((0.0, 0.0)) } else { self.over_motion(off) };
        let hinges = {
            let zero = self.g.constant(0.0);
            let way = [1.0, if from_last { -1.0 } else { 1.0 }].map(|v| self.g.constant(v));
            let r = std::array::from_fn(|i| std::array::from_fn(|j| if i == j { way[i.min(1)] } else { zero }));
            [0, 1].map(|k| Xf { r, t: if k == base { [zero; 3] } else { [m, g, off] } })
        };
        // (Room for wires is worked out at the one bend there is to draw.)
        if nominal {
            lanes.clear();
        }
        let kept = CableChain {
            course,
            from_last,
            links: count as usize,
            pitch,
            radius: r_least,
            over: smooth,
            bends,
            bend: radius,
            clamps: [0, 1].map(|k| Xf { r: clamps[k].xf.r, t: origins[k] }),
            parts: [0, 1].map(|k| clamps[k].path.clone()),
            axes: [plane.x, across, cross(plane.x, across)],
            hinges,
            swept,
            end_links,
            shapes,
            middles,
            tightest: if climb.is_some() { bends[0].min(least) } else { bends[0] },
            aside: aside.map_or(f64::INFINITY, |(lo, hi)| hi.max(-lo)),
            width: fact(self, "width"),
            inside: fact(self, "inside"),
            outside: fact(self, "outside"),
            cable: fact(self, "cable"),
            lanes,
        };
        self.made_assembly(&name, instances, place, Some(Arc::new(kept)));

        // What its parts are to each other and to what it is held by.
        let site = format!("{}:{}", self.file, c.line);
        let kind = |name: &str, skipped: String| {
            Some(Arc::new(Kind {
                name: name.into(),
                skipped: Some(skipped),
                mend: None,
                claims: Vec::new(),
                data: Vec::new(),
                clauses: Vec::new(),
                site: site.clone(),
                unasked: name == "cable-chain",
                wiring: false,
            }))
        };
        // Even a small excess over two bend radii admits other returns. SAGS is only
        // the threshold for pointing out a conspicuously wide installation.
        let wide = ranges[1].zip(self.over_motion(r_least)).is_none_or(|((_, gap), (r, _))| gap > 2.0 * r);
        let mut hinges = format!("how a link of '{name}' turns on the next, which is its maker's");
        if wide {
            hinges += ". Check reach and clearance of links and wires through travel if the chain turns more tightly than the drawn half-circle";
        }
        self.building.as_mut().unwrap().asm.relations.push(Relation { a: name.clone(), b: name.clone(), zone: None, kind: kind("cable-chain", hinges) });
        for (k, clamp) in [0, end].into_iter().zip(&clamps) {
            let (r, l) = (num(self, 0.5 * pitch), num(self, 2.0 * side + 2.0));
            let about = self.std_field("cylinder-z", vec![r, l], c)?;
            let Value::Field(zone, _) = self.to_world(&Value::Field(about, None), &clamp.local) else { unreachable!("a placed field is a field") };
            let skipped = format!("the end hinge of '{name}' in '{}', within half a link of its pin", clamp.path);
            let relation = Relation { a: clamp.path.clone(), b: format!("{name}/link-{k}"), zone: Some(Zone { a: zone, b: None }), kind: kind("cable-chain-end", skipped) };
            self.building.as_mut().unwrap().asm.relations.push(relation);
        }

        // It reaches: a whole link straight at each end, wherever the clamps go.
        let p = self.g.constant(pitch);
        let ends = self.g.min(first, last);
        let straight = self.g.sub(ends, p);
        let short = self.over_motion(straight).filter(|(lo, _)| *lo < 0.0).map(|(lo, _)| count + (-2.0 * lo / pitch - 1e-9).ceil());
        let mut terms = vec![("first".into(), runs[0]), ("last".into(), runs[1]), ("pitch".into(), p)];
        let mut spare = straight;
        let mut text =
            "the chain's ends are not pulled: value = min(first, last) - pitch >= 0, the straights from each clamp to its bend, a whole link of each at every moment.".to_string();
        if climb.is_some() {
            let least = self.g.min(ends, knee);
            spare = self.g.sub(least, p);
            terms.push(("climbs".into(), knee));
            text = "the chain's ends are not pulled: value = min(first, last, climbs) - pitch >= 0, the straights from each clamp to its bend, and to where its run starts to climb, a \
                    whole link of each at every moment."
                .to_string();
        }
        let mut drawn = "";
        if wide {
            text += " A tighter turn can change the link count. Reach here assumes the drawn half-circle.";
            terms.push(("best".into(), best));
            drawn = " On the drawn half-circle:";
            if self.over_motion(known).is_none_or(|(lo, _)| lo <= 0.0) {
                let why = "the drawn half-circle comes up short, but a tighter turn could leave a whole link straight at each clamp. Work out how the chain lies at its own radius, and check reach and clearance there through travel";
                let guard = crate::estimate::marker(self, c, known, why.into())?;
                spare = self.g.add(spare, guard);
            }
            // What is open at some moments can be out of any reach at another. That needs no guard, so it is asked by itself,
            // over the moments the question is of.
            if self.over_motion(best).is_none_or(|(lo, _)| lo < 0.0) {
                let text = "the chain is not too short for its clamps on every course: value = best >= 0, a limit on what any course could leave over at each clamp with its end links straight and its joints \
                            within their stops. That it holds does not show that the chain reaches"
                    .to_string();
                self.drive_claim(c, format!("drive:{whole}/span"), text, best, vec![("best".into(), best)])?;
            }
        }
        if let Some(n) = short {
            text += &format!("{drawn} This motion takes {n} links, not {count}. Recheck clearance through travel after changing the count.");
        }
        if climb.is_none() {
            text += " Each extra link adds half a pitch at each end";
        }
        self.drive_claim(c, format!("drive:{whole}/closure"), text, spare, terms)?;
        let room = self.g.sub(radius, r_least);
        let mut text = "the chain bends no tighter than its links let it: value = radius - least >= 0, the radius of its hinges' line half what its two runs are apart, less what one of them climbs".to_string();
        if bends[1] > SAGS * least {
            text += &format!(
                ". The drawn radius reaches {:.1} mm. The links bend to {least} mm. Check whether a real one sags flatter between the runs and comes closer to what is under it",
                bends[1]
            );
        }
        self.drive_claim(c, format!("drive:{whole}/bend"), text, room, vec![("radius".into(), radius), ("least".into(), r_least)])?;
        if self.g.as_const(off) != Some(0.0) {
            let fit = fit.unwrap_or_else(|| self.g.constant(0.01));
            let no = self.g.neg(fit);
            self.drive_within(c, format!("drive:{whole}/in-plane"), "offset", off, no, fit)?;
        }
        for clamp in &clamps {
            // The plane is fixed as the model loads: a clamp that turns takes the chain out of it.
            let (ax, az) = (axis(&clamp.xf, 0).map(|f| self.still(f)), axis(&clamp.xf, 2).map(|f| self.still(f)));
            let ahead = self.along(ax, plane.x);
            let pin = self.along(az, plane.n);
            let pin = if self.load_eval(pin) < 0.0 { self.g.neg(pin) } else { pin };
            let line = self.g.min(ahead, pin);
            if self.g.as_const(line).is_none() {
                let least = self.g.constant(IN_LINE);
                let value = self.g.sub(line, least);
                let text = "the clamp keeps to the chain's plane, facing the way the chain leaves it, all through the motion".to_string();
                self.drive_claim(c, format!("drive:{whole}/square-{}", clamp.path), text, value, vec![("cos(turn)".into(), line)])?;
            }
        }
        Ok(())
    }

    /// The cable chain a drive made as `name` in the assembly being built: what it says of its room, and least radius.
    pub fn chain_of(&self, name: &str) -> Option<Arc<CableChain>> {
        self.assembly(&self.end_child(name).ok()?)?.chain.clone()
    }

    /// The path of what lies in `chain`, `h` mm inside its hinges' line (toward the bend's centre) and `w` along its pins
    /// (std's cable-chain-path), from its first clamp's hinge to its last's, in the chain's own coordinates: its
    /// instance's. The same length whatever the pose, its links' less pi h, and pi `chain.over` more, so a wire laid
    /// along it moves and never stretches; it bends at the chain's radius less `h`.
    pub fn chain_path(&mut self, chain: &CableChain, h: NodeId, w: NodeId, at: &Sexp) -> R<Value> {
        let w = if chain.from_last { self.g.neg(w) } else { w };
        let path = self.std_call("cable-chain-path", vec![chain.course.clone(), Value::Field(h, None), Value::Field(w, None)], at)?;
        if chain.from_last { self.std_call("path-reversed", vec![path], at) } else { Ok(path) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link's box: from its first hinge back and on, and to each side out of the bend.
    const LINK: [f64; 3] = [-7.0, 27.0, 7.0];

    /// A chain of 24 links between two ends, the upper going 300 mm past the other, 64 mm over it, its run lifted or not.
    fn chain(clamps: &str, climb: &str) -> (Doc, Arc<CableChain>) {
        chain_moved(clamps, climb, "1s", "(- (* 300 (/ t 1s)) 210)", LINK)
    }

    /// The same over a motion of that `span`, its upper end at `m` past the other, of such links.
    fn chain_moved(clamps: &str, climb: &str, span: &str, m: &str, [back, front, tall]: [f64; 3]) -> (Doc, Arc<CableChain>) {
        static NONE: Registry = Registry::new(&[]);
        let walls = tall - 2.0;
        let src = format!(
            "(import \"std\")\n(t-span 0 {span})\n(body link (shape (box-bounds {back} {front} -10 10 -{tall} {tall})) (attr bend-radius 28)\n\
             (attr cable-chain (data width 18 inside {walls} outside {walls})) (frame hinge-a (at (rot-x -90))) (frame hinge-b (at (rot-x -90) (move 20 0 0))))\n\
             (body end (shape (box-bounds -20 -8 -10 10 -7 7)) (frame pin (at (rot-x 90))))\n\
             (assembly root (instance low end) (instance high end (at (move {m} 0 64)))\n\
             (drive chain (cable-chain link 24) {clamps} {climb}))"
        );
        let d = Doc::load_str_in(&NONE, &src, "chain.ink", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
        let chain = d.assembly("root/chain").unwrap().chain.clone().unwrap();
        (d, chain)
    }

    /// What lies in a chain at `(h, w)`: points along its path, from its first clamp to its last, at each of `times`, in the
    /// design's coordinates; and its length as std says it.
    fn along(d: &mut Doc, chain: &CableChain, [h, w]: [f64; 2], times: &[f64], points: usize) -> (Vec<Vec<[f64; 3]>>, Vec<f64>) {
        let at = crate::sexp::parse("path").unwrap().remove(0);
        let place = d.assembly("root").unwrap().instances.iter().find(|i| i.name == "chain").unwrap().at;
        let (h_at, w_at) = (d.g.constant(h), d.g.constant(w));
        let path = d.chain_path(chain, h_at, w_at, &at).unwrap();
        let length = d.std_field("path-length", vec![path.clone()], &at).unwrap();
        let all = chain.links as f64 * chain.pitch + std::f64::consts::PI * (chain.over - h);
        let mut nodes = vec![length];
        for k in 0..=points {
            let s = Value::Field(d.g.constant(all * k as f64 / points as f64), None);
            let p = d.std_call("path-point", vec![path.clone(), s], &at).unwrap();
            nodes.extend(d.point_of(&p, &at).unwrap());
        }
        nodes.extend(place.r.iter().flatten().chain(&place.t));
        let mut out = Vec::new();
        eval::eval_times_many(&Tape::from_roots(&d.g, &nodes), &d.load_ctx(), [0.0; 3], times, &mut out);
        let world = |row: &[f64]| {
            let (ps, x) = row[1..].split_at(3 * (points + 1));
            ps.chunks(3).map(|p| std::array::from_fn(|i| (0..3).map(|j| x[3 * i + j] * p[j]).sum::<f64>() + x[9 + i])).collect()
        };
        (out.chunks(nodes.len()).map(world).collect(), out.chunks(nodes.len()).map(|r| r[0]).collect())
    }

    const EITHER: [(&str, bool); 2] = [("(clamp low pin) (clamp high pin)", false), ("(clamp high pin) (clamp low pin)", true)];
    const TIMES: [f64; 7] = [0.0, 0.2, 0.4, 0.5, 0.58, 0.8, 1.0];

    /// A wire in a chain is one length at every pose, measured point to point along it, from clamp to clamp.
    #[test]
    fn a_path_runs_from_clamp_to_clamp_and_keeps_its_length() {
        for (clamps, flipped) in EITHER {
            let (mut d, chain) = chain(clamps, "(climb low (vec 160 0 -4) 60)");
            assert!(d.g.as_const(chain.radius) == Some(28.0) && chain.from_last == flipped && chain.cable.is_none());
            let (h, w) = (3.0, 2.0);
            let (points, said) = along(&mut d, &chain, [h, w], &TIMES, 4000);
            let long = |p: &[[f64; 3]]| p.windows(2).map(|q| (0..3).map(|i| (q[1][i] - q[0][i]).powi(2)).sum::<f64>().sqrt()).sum::<f64>();
            for ((p, said), t) in points.iter().zip(&said).zip(TIMES) {
                assert!((long(p) - long(&points[0])).abs() < 1e-3 && (said - long(p)).abs() < 1e-3, "{clamps} at {t} s: {} mm, said {said}", long(p));
                // Its two ends stand h inside the two clamps' pins, w along them.
                let (low, high) = if flipped { (p[p.len() - 1], p[0]) } else { (p[0], p[p.len() - 1]) };
                let m = 300.0 * t - 210.0;
                assert!(
                    low[0].abs() < 1e-6 && (low[2] - h).abs() < 1e-6 && (high[0] - m).abs() < 1e-6 && (high[2] - (64.0 - h)).abs() < 1e-6,
                    "{clamps} at {t} s: {low:?} {high:?}"
                );
                assert!((low[1] - high[1]).abs() < 1e-9 && (low[1].abs() - w).abs() < 1e-9, "{low:?} {high:?}");
            }
        }
    }

    /// What a chain is said to pass over, seen from either clamp, holds every link at every moment with where the end one there is,
    /// down to no run at all at either clamp (its claim asks a link's length of it), and where it climbs leaves the room between
    /// its two runs free.
    #[test]
    fn the_room_a_chain_takes_holds_its_links() {
        let dot = |a: [f64; 3], b: [f64; 3]| (0..3).map(|i| a[i] * b[i]).sum::<f64>();
        // Links that end at their hinges, that reach half a link and more past them, thin and high; and how far past each other
        // the ends go: 379 mm is no run at the one, 359 a link's length.
        let links = [LINK, [0.0, 20.0, 3.0], [-3.0, 24.0, 12.0], [-19.0, 39.0, 5.0], [-26.0, 46.0, 9.0]];
        let lift = |[_, _, tall]: [f64; 3], from: f64| format!("(climb low (vec 160 0 {}) {from})", 13.0 - tall);
        let moves = [(0.0, -210.0, 90.0), (60.0, -210.0, 90.0), (0.0, -379.0, -340.0), (0.0, 340.0, 379.0), (0.0, -359.0, 359.0), (20.0, -359.0, 100.0)];
        let mut missed = Vec::new();
        let cases = (0..EITHER.len() * links.len() * moves.len()).map(|k| (EITHER[k % 2].0, links[k / 2 % links.len()], moves[k / 2 / links.len()]));
        for (clamps, link, (from, start, to)) in cases {
            let climb = &if from > 0.0 { lift(link, from) } else { String::new() };
            let (mut d, chain) = chain_moved(clamps, climb, "1s", &format!("(+ {start} (* {} (/ t 1s)))", to - start), link);
            let mut swept = chain.swept.clone().unwrap();
            // (A wire comes out of the end link behind its clamp, where only links that long could be.)
            let out = |b: &[[f64; 2]; 3]| b.iter().zip([-1.0, 0.0, 0.0]).all(|(s, v)| s[0] <= v && v <= s[1]);
            assert!(link[0] <= -13.0 || !swept.iter().flatten().any(out), "{clamps} {climb} {link:?} {start} to {to}: {swept:?}");
            swept.iter_mut().zip(chain.end_links).for_each(|(boxes, end)| boxes.push(end));
            let places: Vec<Xf> = d.items("root/chain").unwrap().iter().map(|i| i.instance.as_ref().unwrap().1).collect();
            let nodes: Vec<NodeId> =
                chain.clamps.iter().flat_map(|c| c.t).chain(places.iter().flat_map(|x| x.r.iter().flatten().chain(&x.t).copied().collect::<Vec<_>>())).collect();
            let times: Vec<f64> = (0..=800).map(|k| k as f64 / 800.0).collect();
            let mut out = Vec::new();
            eval::eval_times_many(&Tape::from_roots(&d.g, &nodes), &d.load_ctx(), [0.0; 3], &times, &mut out);
            let [back, front, tall] = link;
            let mut worst = (1e-6, String::new());
            for (row, t) in out.chunks(nodes.len()).zip(&times) {
                for (k, link) in row[6..].chunks(12).enumerate() {
                    for (along, corner) in (0..=8).flat_map(|a| (0..4).map(move |c| (a, c))) {
                        let p = [back + (front - back) * along as f64 / 8.0, [-10.0, 10.0][corner & 1], [-tall, tall][corner >> 1]];
                        let at: [f64; 3] = std::array::from_fn(|i| dot([link[3 * i], link[3 * i + 1], link[3 * i + 2]], p) + link[9 + i]);
                        for (end, boxes) in swept.iter().enumerate() {
                            let from: [f64; 3] = std::array::from_fn(|i| at[i] - row[3 * end + i]);
                            let [x, y, w] = chain.axes;
                            let seen = [dot(x, from), dot(y, from) * if end == 0 { 1.0 } else { -1.0 }, dot(w, from)];
                            let by = |b: &[[f64; 2]; 3]| b.iter().zip(seen).map(|(s, v)| (s[0] - v).max(v - s[1])).fold(f64::NEG_INFINITY, f64::max);
                            let by = boxes.iter().map(by).fold(f64::INFINITY, f64::min);
                            if by > worst.0 {
                                worst = (
                                    by,
                                    format!("{clamps} {climb} {:?} {start} to {to} at {t} s: link {k} is {by} mm out at {seen:?} from clamp {end}: {boxes:?}", [back, front, tall]),
                                );
                            }
                        }
                    }
                }
            }
            missed.extend((!worst.1.is_empty()).then_some(worst.1));
            // The runs are twice the bend apart, or a little less where one climbs, and `tall` of that is the links' own.
            let far = &swept[usize::from(!chain.from_last)];
            if start == -210.0 {
                assert!(far[0][1][1] < 13.0 + tall && far[1][1][0] > 1.9 * chain.bends[0] - tall - 0.1, "{climb}: {far:?}");
            }
        }
        assert!(missed.is_empty(), "{} missed\n{}", missed.len(), missed.join("\n"));
    }

    /// A move done in an eighth of the motion, at rest before and after, takes the room it takes when it is all of it: what is
    /// bounded is where the chain goes, and not how fast.
    #[test]
    fn a_quick_move_takes_no_more_room_than_a_slow_one() {
        let quick = "(let ((u (clamp (/ (- (/ t 1s) 4) 1.5) 0 1))) (* u u u (+ 10 (* u (- (* 6 u) 15)))))";
        for (clamps, _) in EITHER {
            for climb in ["", "(climb low (vec 160 0 6) 60)"] {
                let [slow, fast] = [chain(clamps, climb), chain_moved(clamps, climb, "12s", &format!("(- (* 300 {quick}) 210)"), LINK)].map(|(_, c)| c.swept.clone().unwrap());
                for (slow, fast) in slow.iter().flatten().zip(fast.iter().flatten()) {
                    let apart = slow.as_flattened().iter().zip(fast.as_flattened()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
                    assert!(apart < 1.0, "{clamps} {climb}: {slow:?} and {fast:?}");
                }
            }
        }
    }

    /// Links are straight and a wire bends round: one laid as far out or in as the chain says a jacket may come is off the
    /// link's own wall at every place in every link it is ever in, at its hinges too, and by no more than 0.4 mm.
    #[test]
    fn a_wire_keeps_to_the_room_its_chain_says_in_every_link() {
        for climb in ["", "(climb low (vec 160 0 -4) 60)"] {
            for (clamps, _) in EITHER {
                let (mut d, chain) = chain(clamps, climb);
                let links: Vec<Xf> = d.assembly("root/chain").unwrap().instances.iter().map(|i| i.at).collect();
                let place = d.assembly("root").unwrap().instances.iter().find(|i| i.name == "chain").unwrap().at;
                let mut nodes = Vec::new();
                for l in links {
                    let x = d.compose(&l, &place);
                    nodes.extend(x.r.iter().flatten().chain(&x.t).copied());
                }
                let times: Vec<f64> = (0..=60).map(|k| f64::from(k) / 60.0).collect();
                let mut placed = Vec::new();
                eval::eval_times_many(&Tape::from_roots(&d.g, &nodes), &d.load_ctx(), [0.0; 3], &times, &mut placed);
                let [room] = chain.rooms().unwrap()[..] else { panic!("one room") };
                assert!(room.left == -9.0 && room.right == 9.0);
                for h in [room.low, room.high] {
                    let (points, _) = along(&mut d, &chain, [h, 0.0], &times, 960);
                    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
                    for (links, points) in placed.chunks(nodes.len()).zip(&points) {
                        for (k, x) in links.chunks(12).enumerate() {
                            // Between its hinges: the wire that is there by its place along the chain, not one that passes by.
                            let near = |i: usize| (i as f64 / 960.0 * 24.0 - k as f64 - 0.5).abs() < 1.0;
                            for p in points.iter().enumerate().filter(|(i, _)| near(*i)).map(|(_, p)| p) {
                                let own: [f64; 3] = std::array::from_fn(|j| (0..3).map(|i| x[3 * i + j] * (p[i] - x[9 + i])).sum());
                                if (0.0..=20.0).contains(&own[0]) {
                                    // (The link is written with the bend's inside up.)
                                    (low, high) = (low.min(own[2]), high.max(own[2]));
                                }
                            }
                        }
                    }
                    let off = if h < 0.0 { low + 5.0 } else { 5.0 - high };
                    assert!((0.0..0.4).contains(&off), "{clamps} {climb} at {h}: from {low} to {high}");
                }
            }
        }
    }
}
