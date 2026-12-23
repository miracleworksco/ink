//! `(magnetics ...)`: the field of the magnets and coils a model's bodies declare, over a region, as
//! claims. A body says what it is by `(attr magnetic (permanent-magnet ...))` or `(current-coil ...)`,
//! so the parts, their placements and their motion are the model's own. The fields are
//! `ink_fem::magnetostatics`'.

mod command;
mod picture;
mod read;

use crate::V3;
use crate::eval::Ctx;
use crate::graph::NodeId;
use crate::lang::*;
use crate::sexp::Sexp;
use crate::tape::Tape;
use ink_core::v3;
use ink_fem::magnetostatics::{Force, Frame, Kind, Overlap, Region, Rig, Source, UNBOUNDED, Uniformity, length};
use ink_lang::InkError;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

type R<T> = Result<T, InkError>;

pub struct Magnetics;

const FLUX: [(&str, &str); 5] = [
    ("min-flux-density", "the least |B| over its region, T"),
    ("max-flux-density", "the largest |B| over its region, T"),
    ("mean-flux-density", "the mean |B| over its region, T"),
    ("flux-variation", "the largest |B| over its region less the least, over the mean: a fraction (1e-4 is 100 ppm)"),
    ("flux-tilt", "the widest angle in its region between B and the region's z axis, deg"),
];
const PULLS: [(&str, &str); 2] = [
    ("magnetic-force", "the size of the force on a magnet or coil from every other, N: (of PATH) names it"),
    ("magnetic-torque", "the size of the torque on a magnet or coil from every other, about its own origin, N mm: (of PATH) names it"),
];
static METRICS: [(&str, &str); 7] = [FLUX[0], FLUX[1], FLUX[2], FLUX[3], FLUX[4], PULLS[0], PULLS[1]];

impl Package for Magnetics {
    fn name(&self) -> &'static str {
        "magnetics"
    }

    fn forms(&self) -> &'static [&'static str] {
        &["magnetics"]
    }

    fn code(&self) -> Option<u128> {
        Some(crate::code())
    }

    fn values(&self) -> &'static [&'static str] {
        &["permanent-magnet", "current-coil", read::PLACED]
    }

    fn value(&self, r: &mut Reader, e: &Sexp, head: &str, args: &[Sexp]) -> R<Value> {
        if head == read::PLACED { read::placed_sources(r, e, args) } else { read::source(r, e, head, args) }
    }

    fn metrics(&self) -> &'static [(&'static str, &'static str)] {
        &METRICS
    }

    fn metric_quantity(&self, metric: &str) -> Option<Quantity> {
        match metric {
            "flux-tilt" => Some(Quantity::Angle),
            "magnetic-force" => Some(Quantity::Force),
            "magnetic-torque" => Some(Quantity::Torque),
            _ => None,
        }
    }

    fn commands(&self) -> &'static [ink_lang::command::Command] {
        &command::COMMANDS
    }

    fn read(&self, r: &mut Reader, form: &Sexp, _head: &str, args: &[Sexp]) -> R<Arc<dyn Form>> {
        Ok(Arc::new(read::magnetics(r, form, args)?))
    }
}

/// What a shape's name and numbers say: a source's or a region's.
#[derive(Clone, Debug)]
struct Stated {
    head: &'static str,
    numbers: Vec<NodeId>,
}

/// One magnet or coil a body declares, placed.
struct Part {
    /// Its instance's path (with `:1`, `:2` ... where the body declares several).
    path: String,
    stated: Stated,
    /// In its body, and its body in the world.
    at: [Xf; 2],
    shape: NodeId,
}

pub struct MagneticsDef {
    name: String,
    parts: Vec<Part>,
    region: Option<(Stated, Xf)>,
}

fn frame(doc: &Doc, ctx: &Ctx, f: &Xf) -> Frame {
    let n = |i| doc.scalar(i, ctx);
    Frame { origin: f.t.map(n), axes: std::array::from_fn(|j| std::array::from_fn(|i| n(f.r[i][j]))) }
}

impl Stated {
    /// Whether it has as many numbers as `kind` reads for a source of its shape.
    fn whole(&self) -> bool {
        match self.head {
            "cylinder" => self.numbers.len() == 4,
            "block" | "solenoid" => self.numbers.len() == 6,
            "loop" | "helmholtz" | "maxwell" => self.numbers.len() == 3,
            "path" => self.numbers.len() >= 8 && self.numbers.len() % 3 == 2,
            _ => false,
        }
    }
}

fn kind(head: &str, n: &[f64]) -> Kind {
    match (head, n) {
        ("cylinder", &[r, length, bore, br]) => Kind::CylinderMagnet { r, length, bore, br },
        ("block", &[x, y, z, bx, by, bz]) => Kind::BlockMagnet { size: [x, y, z], br: [bx, by, bz] },
        ("loop", &[r, turns, amps]) => Kind::Loop { r, turns, amps },
        ("helmholtz", &[r, turns, amps]) => Kind::Helmholtz { r, turns, amps },
        ("maxwell", &[r, turns, amps]) => Kind::Maxwell { r, turns, amps },
        ("solenoid", &[inner, outer, length, layers, turns, amps]) => {
            // Not whole: no layers, refused as a source.
            let layers = if layers.fract() == 0.0 && (1.0..=1000.0).contains(&layers) { layers as usize } else { 0 };
            Kind::Solenoid { inner, outer, length, layers, turns, amps }
        }
        ("path", [points @ .., turns, amps]) => Kind::Path { points: points.chunks(3).map(|p| [p[0], p[1], p[2]]).collect(), turns: *turns, amps: *amps },
        _ => unreachable!("a {head} read is whole"),
    }
}

/// The model's magnets and coils at one moment.
struct Placed {
    rig: Rig,
    region: Option<(Region, Frame)>,
    warnings: Vec<String>,
}

impl MagneticsDef {
    fn placed(&self, doc: &Doc, ctx: &Ctx) -> R<Placed> {
        let numbers = |s: &Stated| -> Vec<f64> { s.numbers.iter().map(|&n| doc.scalar(n, ctx)).collect() };
        let (mut rig, mut warnings) = (Rig::default(), Vec::new());
        for p in &self.parts {
            let [inner, outer] = [&p.at[0], &p.at[1]].map(|f| frame(doc, ctx, f));
            let at = outer.compose(&inner);
            if v3::det3(&at.axes) < 0.0 {
                return Err(InkError {
                    hint: Some("place it unmirrored: std's (right-handed F) makes a mirrored frame F one".into()),
                    ..InkError::msg(format!("'{}': {} is placed mirrored, and a mirror turns a magnet's poles and a coil's current no one way", self.name, p.path))
                });
            }
            let s = Source::new(&p.path, kind(p.stated.head, &numbers(&p.stated)), at).map_err(|why| InkError::msg(format!("'{}': {}: {why}", self.name, p.path)))?;
            if let Some(gap) = s.open_by() {
                warnings.push(format!(
                    "{}: its path's ends are {gap:.4} mm apart, and a current flows in a loop: the field of its way back is left out. Close the path, or carry the leads back beside each other",
                    p.path
                ));
            }
            warnings.extend(unlike_its_body(doc, ctx, p, &s, &outer));
            rig.sources.push(s);
        }
        match rig.overlaps() {
            Some(Overlap { names: [a, b], depth: Some(deep) }) => {
                return Err(InkError {
                    hint: Some("move them apart: a magnet may touch another, or a coil, and shares its space with neither".into()),
                    ..InkError::msg(format!("'{}': {a} and {b} share space: one is {deep:.1e} mm deep or more in the other's magnet", self.name))
                });
            }
            Some(Overlap { names: [a, b], depth: None }) => {
                warnings.push(format!("{a} and {b} are not shown to be apart: where they share space the forces on them are not what is given"));
            }
            None => {}
        }
        let region = self.region.as_ref().map(|(s, f)| {
            let n = numbers(s);
            let region = match (s.head, &n[..]) {
                ("sphere", &[r]) => Region::Ball { r },
                ("box", &[x, y, z]) => Region::Box { size: [x, y, z] },
                ("cylinder", &[r, length]) => Region::Cylinder { r, length },
                _ => unreachable!("read::magnetics gives a {} its numbers", s.head),
            };
            (region, frame(doc, ctx, f))
        });
        if let Some(why) = region.as_ref().and_then(|(r, _)| r.refusal()) {
            return Err(InkError::msg(format!("'{}': {why}", self.name)));
        }
        Ok(Placed { rig, region, warnings })
    }
}

/// Whether a magnet's body is the shape its magnet states, read a little inside and outside each face
/// away from the edges (which a real magnet has rounded).
fn unlike_its_body(doc: &Doc, ctx: &Ctx, p: &Part, s: &Source, body: &Frame) -> Option<String> {
    s.magnet_depth(s.at.origin)?;
    let (at, half) = s.extent();
    let step = 0.04 * half.iter().copied().fold(f64::INFINITY, f64::min);
    let tape = Tape::new(&doc.g, p.shape);
    // From well outside each face inwards, at places on it: where the magnet's surface is crossed.
    for k in 0..3 {
        for side in [1.0, -1.0] {
            for (u, v) in [(0.0, 0.0), (0.55, 0.0), (0.0, 0.55), (-0.55, 0.0), (0.0, -0.55)] {
                for off in [step, -step] {
                    let mut q = [0.0; 3];
                    q[k] = side * (half[k] + off);
                    q[(k + 1) % 3] = u * half[(k + 1) % 3];
                    q[(k + 2) % 3] = v * half[(k + 2) % 3];
                    let world = at.point(q);
                    let depth = s.magnet_depth(world).expect("a magnet");
                    if depth.abs() < 0.5 * step {
                        continue;
                    }
                    let is = crate::eval::eval_point(&tape, ctx, body.local(world)) < 0.0;
                    if is != (depth < 0.0) {
                        let at = body.local(world).map(|x| format!("{x:.3}")).join(", ");
                        let (has, not) = if is { ("material", "no magnet") } else { ("no material", "magnet") };
                        return Some(format!(
                            "{}: its body is not the magnet it states: at [{at}], in the body's coordinates, the body has {has} and there is {not}. The field is the stated magnet's",
                            p.path
                        ));
                    }
                }
            }
        }
    }
    None
}

impl Form for MagneticsDef {
    fn name(&self) -> &str {
        &self.name
    }

    fn metrics(&self) -> Vec<&'static str> {
        FLUX.iter().filter(|_| self.region.is_some()).chain(&PULLS).map(|m| m.0).collect()
    }

    fn metric_parts(&self, metric: &str) -> Vec<String> {
        if PULLS.iter().any(|p| p.0 == metric) { self.parts.iter().map(|p| p.path.clone()).collect() } else { Vec::new() }
    }

    fn metric_whole(&self, metric: &str) -> bool {
        FLUX.iter().any(|f| f.0 == metric)
    }

    fn run(&self, doc: &mut Doc, ctx: &Ctx, _opts: &RunOpts) -> R<Box<dyn Outcome>> {
        Ok(Box::new(Field { placed: self.placed(doc, ctx)?, over: OnceLock::new(), forces: Mutex::default() }))
    }
}

struct Field {
    placed: Placed,
    over: OnceLock<Result<Uniformity, String>>,
    forces: Mutex<HashMap<usize, Option<Force>>>,
}

fn measured(value: f64, at: V3, (low, high): (f64, f64), part: &str, basis: &str, narrows: &str) -> Measured {
    let half = (high - value).max(value - low);
    Measured {
        value: Ok(value),
        at: Some(at),
        unbounded: None,
        band: Some(Band { low, high, parts: vec![(part.into(), half)], basis: basis.into(), narrows: vec![(part.into(), narrows.into())] }),
        ..Measured::none(String::new())
    }
}

impl Outcome for Field {
    fn metric(&self, metric: &str) -> Option<Measured> {
        let (region, at) = self.placed.region.as_ref()?;
        let over = self.over.get_or_init(|| self.placed.rig.over(region, at).map_err(|r| r.to_string()));
        let u = match over {
            Ok(u) => u,
            Err(why) => return Some(Measured::none(why.clone())),
        };
        let v = match metric {
            "min-flux-density" => Some(u.least),
            "max-flux-density" => Some(u.largest),
            "mean-flux-density" => Some(u.mean),
            "flux-variation" => u.spread,
            "flux-tilt" => u.tilt,
            _ => return None,
        };
        let Some(v) = v else { return Some(Measured::none(NO_FIELD.into())) };
        let m = match v.bounds {
            Some(b) => measured(
                v.value,
                v.at,
                b,
                "between the points read",
                "the field between the points read is bounded by how fast one this far from its sources can vary",
                "a smaller region, or one farther from the magnets and coils, is read closer",
            ),
            None => {
                Measured::none(format!("{} at the points read, and the field between them is not bounded: {}", claims::sig(v.value), u.unbounded.as_deref().unwrap_or_default()))
            }
        };
        Some(Measured { warnings: self.placed.warnings.clone(), ..m })
    }

    fn metric_of(&self, metric: &str, of: Option<&str>) -> Option<Measured> {
        let Some(of) = of else { return self.metric(metric) };
        let k = PULLS.iter().position(|p| p.0 == metric)?;
        let i = self.placed.rig.sources.iter().position(|s| s.name == of)?;
        let force = *self.forces.lock().unwrap_or_else(|e| e.into_inner()).entry(i).or_insert_with(|| self.placed.rig.force(i));
        let Some(f) = force else { return Some(Measured::none(NO_FORCE.into())) };
        let size = length([f.force, f.torque][k]);
        let m = match f.error.map(|e| e[k]) {
            Some(off) => measured(
                size,
                self.placed.rig.sources[i].at.origin,
                ((size - off).max(0.0), size + off),
                "the points it is summed at",
                "the sum's error is bounded by how fast the others' field can vary this far from them",
                "a wider gap between the parts is summed closer",
            ),
            None => Measured::none(format!("about {} by a sum with no bound on its error: {UNBOUNDED}", claims::sig(size))),
        };
        Some(Measured { warnings: self.placed.warnings.clone(), ..m })
    }
}

const NO_FORCE: &str = "the force has no finite value: a wire of no thickness runs along another, or along a magnet's edge";
const NO_FIELD: &str = "undefined: the field in the region is zero, or may be somewhere, and a zero field has no evenness and no direction";
