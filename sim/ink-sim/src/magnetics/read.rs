//! `(permanent-magnet ...)`, `(current-coil ...)` and `(magnetics ...)`, read.

use super::{MagneticsDef, Part, R, Stated};
use crate::graph::NodeId;
use crate::lang::*;
use crate::sexp::{SK, Sexp};
use std::sync::Arc;

const MAGNET: &str = "(permanent-magnet SHAPE (remanence BR) [FRAME]): SHAPE (cylinder R L [BORE-R]), magnetized along z, or (block SX SY SZ), magnetized \
    along z by (remanence BR) or any way by (remanence BX BY BZ); BR in tesla, a plain number (a neodymium N52's is about 1.45). Its middle \
    is at the body's origin, or at FRAME's, a frame in the body: (attr magnetic (permanent-magnet (cylinder 5mm 3mm) (remanence 1.45)))";
const COIL: &str = "(current-coil SHAPE (turns N) (current I) [FRAME]): SHAPE (loop R), (solenoid R L), (solenoid R-INNER R-OUTER L LAYERS), \
    (helmholtz R), (maxwell R) or (path P P ...), each P (vec x y z); I in amperes, a plain number, round z by the right hand (or from the first P to the last). \
    Its middle is at the body's origin, or at FRAME's, a frame in the body: (attr magnetic (current-coil (loop 40mm) (turns 100) (current 0.5)))";
const FORM: &str = "(magnetics NAME [(of TARGET)] [(region SHAPE FRAME)]): the field of every magnet and coil under TARGET (default root), \
    over a region: SHAPE (sphere R), (box X Y Z) or (cylinder R L), its middle at FRAME's origin and along its axes, e.g. \
    (region (sphere 1mm) (at (move 0 0 5))) or (region (box 2 2 0.5) (frame-of root/sensor die)); flux-tilt is from FRAME's z";

/// The first of a source's value: what tells it from any other vec.
const MARK: &str = "ink:magnetic-source";

fn head_of(e: &Sexp) -> Option<(&str, &[Sexp])> {
    let l = e.list()?;
    Some((l.first()?.sym()?, &l[1..]))
}

/// A number of no unit: the language has none for tesla or amperes.
fn plain(r: &mut Reader, e: &Sexp, what: &str, unit: &str) -> R<NodeId> {
    match r.value(e)? {
        Value::Field(f, None) => still(r, e, f, what),
        Value::Field(..) => Err(r.err(e, format!("{what} is a plain number{unit}, with no unit written"))),
        other => Err(r.err(e, format!("{what} is a number, not a {}", other.kind()))),
    }
}

fn length(r: &mut Reader, e: &Sexp, what: &str) -> R<NodeId> {
    let f = r.field_of(e, Quantity::Length, what)?;
    still(r, e, f, what)
}

fn still(r: &mut Reader, e: &Sexp, f: NodeId, what: &str) -> R<NodeId> {
    if r.graph().depends_on_spatial(f) { Err(r.err(e, format!("{what} is one number, not a field of x, y and z"))) } else { Ok(f) }
}

/// A path's points, each a (vec x y z), or vecs of them.
fn points(r: &mut Reader, args: &[Sexp], out: &mut Vec<NodeId>) -> R<()> {
    fn walk(r: &mut Reader, e: &Sexp, v: &Value, out: &mut Vec<NodeId>) -> R<()> {
        let Value::Vec(xs) = v else { return Err(r.err(e, "a path's point is a (vec x y z)")) };
        if xs.iter().all(|x| matches!(x, Value::Vec(_))) {
            return xs.iter().try_for_each(|x| walk(r, e, x, out));
        }
        let [x, y, z] = &xs[..] else { return Err(r.err(e, format!("a path's point is a (vec x y z), not {} values", xs.len()))) };
        for c in [x, y, z] {
            match c {
                Value::Field(f, said) if said.as_ref().is_none_or(|s| s.unit.quantity == Quantity::Length) => out.push(still(r, e, *f, "a path's coordinate")?),
                _ => return Err(r.err(e, "a path's coordinates are lengths")),
            }
        }
        Ok(())
    }
    for e in args {
        let v = r.value(e)?;
        walk(r, e, &v, out)?;
    }
    Ok(())
}

/// A frame that ends a form: at most one.
fn placed(r: &mut Reader, c: &Sexp, at: &mut Option<Xf>, usage: &str) -> R<()> {
    if at.is_some() {
        return Err(r.err_hint(c, "it has one frame", Some(usage.into())));
    }
    *at = Some(r.frame(c, "where it is").map_err(|e| InkError { hint: e.hint.or(Some(usage.into())), ..e })?);
    Ok(())
}

pub(super) fn source(r: &mut Reader, e: &Sexp, head: &str, args: &[Sexp]) -> R<Value> {
    let magnet = head == "permanent-magnet";
    let usage = if magnet { MAGNET } else { COIL };
    let bad = |r: &Reader, at: &Sexp, what: String| r.err_hint(at, what, Some(usage.into()));
    let args = r.clauses(args)?;
    let Some((shape, sizes)) = args.first().and_then(head_of) else { return Err(bad(r, e, format!("{head} needs a shape first"))) };
    let zero = r.graph().constant(0.0);
    let mut n = Vec::new();
    if shape == "path" && !magnet {
        points(r, sizes, &mut n)?;
    } else {
        for (i, s) in sizes.iter().enumerate() {
            n.push(if shape == "solenoid" && i == 3 { plain(r, s, "a solenoid's layers", "")? } else { length(r, s, "a size")? });
        }
    }
    let shape: &'static str = match (magnet, shape, n.len()) {
        (true, "cylinder", 2 | 3) => {
            n.resize(3, zero);
            "cylinder"
        }
        (true, "block", 3) => "block",
        (false, "loop", 1) => "loop",
        (false, "helmholtz", 1) => "helmholtz",
        (false, "maxwell", 1) => "maxwell",
        (false, "solenoid", 2) => {
            n = vec![n[0], n[0], n[1], r.graph().constant(1.0)];
            "solenoid"
        }
        (false, "solenoid", 4) => "solenoid",
        (false, "path", 6..) => "path",
        _ => return Err(bad(r, &args[0], format!("bad {head} shape {}", args[0]))),
    };
    let (mut br, mut turns, mut current, mut at) = (None, None, None, None);
    for c in &args[1..] {
        let (slot, given) = match head_of(c) {
            Some(("remanence", v)) if magnet => {
                let mut b = v.iter().map(|b| plain(r, b, "a remanence", " of tesla")).collect::<R<Vec<_>>>()?;
                match (shape, b.len()) {
                    ("block", 1) => b = vec![zero, zero, b[0]],
                    ("cylinder", 1) | ("block", 3) => {}
                    _ => return Err(bad(r, c, "bad remanence".into())),
                }
                (&mut br, b)
            }
            Some(("turns", [v])) if !magnet => (&mut turns, vec![plain(r, v, "a coil's turns", "")?]),
            Some(("current", [v])) if !magnet => (&mut current, vec![plain(r, v, "a coil's current", " of amperes")?]),
            _ => {
                placed(r, c, &mut at, usage)?;
                continue;
            }
        };
        if slot.replace(given).is_some() {
            return Err(bad(r, c, "it is given twice".into()));
        }
    }
    for (needs, given) in if magnet { vec![("(remanence BR)", br)] } else { vec![("(turns N)", turns), ("(current I)", current)] } {
        let Some(v) = given else { return Err(bad(r, e, format!("{head} needs {needs}"))) };
        n.extend(v);
    }
    let mut v = vec![Value::Str(MARK.into()), Value::Str(shape.into())];
    v.extend(at.map(|f| Value::Frame(f, Arc::from([]))));
    v.extend(n.into_iter().map(|f| Value::Field(f, None)));
    Ok(Value::Vec(Arc::new(v)))
}

fn shape_named(name: &str) -> Option<&'static str> {
    ["cylinder", "block", "loop", "helmholtz", "maxwell", "solenoid", "path"].into_iter().find(|s| *s == name)
}

/// The sources an attribute's value holds: one, or a vec of them. None: something else.
fn declared(r: &mut Reader, v: &Value, out: &mut Vec<(Stated, Option<Xf>)>) -> Option<()> {
    let Value::Vec(xs) = v else { return None };
    match &xs[..] {
        [Value::Str(mark), Value::Str(shape), rest @ ..] if mark == MARK => {
            let (at, numbers) = match rest {
                [Value::Frame(f, _), n @ ..] => (Some(*f), n),
                n => (None, n),
            };
            let numbers = numbers.iter().map(|x| if let Value::Field(f, _) = x { Some(*f) } else { None }).collect::<Option<_>>()?;
            let stated = Stated { head: shape_named(shape)?, numbers };
            if !stated.whole() || stated.numbers.iter().any(|&f| r.graph().depends_on_spatial(f)) {
                return None;
            }
            out.push((stated, at));
            Some(())
        }
        [] => None,
        many => many.iter().try_for_each(|x| declared(r, x, out)),
    }
}

pub(super) fn magnetics(r: &mut Reader, form: &Sexp, args: &[Sexp]) -> R<MagneticsDef> {
    let Some((name, clauses)) = args.split_first() else { return Err(r.err_hint(form, "bad magnetics", Some(FORM.into()))) };
    let name = r.name(name)?;
    let (mut of, mut region) = (None, None);
    for c in &r.clauses(clauses)? {
        match head_of(c) {
            Some(("of", [t])) if of.is_none() => of = Some((r.path(t)?, c.clone())),
            Some(("region", [shape, at])) if region.is_none() => {
                let Some((head, sizes)) = head_of(shape) else { return Err(r.err_hint(shape, "a region needs a shape", Some(FORM.into()))) };
                let head = match (head, sizes.len()) {
                    ("sphere", 1) => "sphere",
                    ("box", 3) => "box",
                    ("cylinder", 2) => "cylinder",
                    _ => return Err(r.err_hint(shape, format!("bad region shape {shape}"), Some(FORM.into()))),
                };
                let numbers = sizes.iter().map(|s| length(r, s, "a region's size")).collect::<R<_>>()?;
                let mut placed_at = None;
                placed(r, at, &mut placed_at, FORM)?;
                region = Some((Stated { head, numbers }, placed_at.expect("a frame")));
            }
            _ => return Err(r.err_hint(c, format!("unknown or repeated magnetics clause {c}"), Some(FORM.into()))),
        }
    }
    let (target, at) = of.unwrap_or_else(|| ("root".into(), form.clone()));
    let part = |k: SK| Sexp { k, line: at.line, col: at.col };
    let ask = part(SK::List([PLACED, &target].map(|s| part(SK::Sym(s.into()))).into()));
    let Value::Vec(placed) = r.value(&ask)? else { unreachable!("{PLACED} gives a vec") };
    if placed.is_empty() {
        return Err(r.err_hint(&at, format!("no body under {target} is a magnet or a coil"), Some(format!("give one (attr magnetic ...): {MAGNET}; {COIL}"))));
    }
    let parts = placed.iter().map(|p| Part::from_value(p).expect("as placed_sources writes it")).collect();
    Ok(MagneticsDef { name, parts, region })
}

/// The value a `(magnetics ...)` reads its sources by, `(PLACED TARGET)`: not one an author writes.
///
/// A form rests on all its `Reader` read, and `Reader::items` reads all that every body under a target says: densities
/// solved from a mass, joints' limits. A value is read by a reader of its own, so the form reads only what the value
/// holds: each source, its placement and its body's shape, which are all the field is worked out from.
pub(super) const PLACED: &str = "placed-magnetic-sources";

pub(super) fn placed_sources(r: &mut Reader, e: &Sexp, args: &[Sexp]) -> R<Value> {
    let [target] = args else { return Err(r.err_hint(e, format!("bad {PLACED}"), Some(FORM.into()))) };
    let target = r.name(target)?;
    let items = r.items(&target).map_err(|m| r.err_hint(e, m, Some(FORM.into())))?;
    let mut parts = Vec::new();
    for it in &items {
        let Some((_, v)) = it.attrs.iter().find(|(k, _)| k == "magnetic") else { continue };
        let mut found = Vec::new();
        declared(r, v, &mut found).ok_or_else(|| {
            let hint = format!("{MAGNET}; {COIL}; or a (vec ...) of them");
            r.err_hint(e, format!("{}: its (attr magnetic ...) is no magnet or coil", it.label), Some(hint))
        })?;
        let several = found.len() > 1;
        for (i, (stated, at)) in found.into_iter().enumerate() {
            let own = at.unwrap_or_else(|| identity(r));
            let placed = it.instance.as_ref().map_or_else(|| identity(r), |(_, f)| *f);
            let path = if several { format!("{}:{}", it.label, i + 1) } else { it.label.clone() };
            parts.push(Part { path, stated, at: [own, placed], shape: it.shape }.into_value());
        }
    }
    Ok(Value::Vec(Arc::new(parts)))
}

impl Part {
    fn into_value(self) -> Value {
        let mut v = vec![Value::Str(self.path), Value::Str(self.stated.head.into())];
        v.extend(self.at.map(|f| Value::Frame(f, Arc::from([]))));
        v.extend(std::iter::once(self.shape).chain(self.stated.numbers).map(|f| Value::Field(f, None)));
        Value::Vec(Arc::new(v))
    }

    fn from_value(v: &Value) -> Option<Part> {
        let Value::Vec(v) = v else { return None };
        let [Value::Str(path), Value::Str(head), Value::Frame(own, _), Value::Frame(placed, _), Value::Field(shape, _), numbers @ ..] = &v[..] else { return None };
        let numbers = numbers.iter().map(|x| if let Value::Field(f, _) = x { Some(*f) } else { None }).collect::<Option<_>>()?;
        Some(Part { path: path.clone(), stated: Stated { head: shape_named(head)?, numbers }, at: [*own, *placed], shape: *shape })
    }
}

fn identity(r: &mut Reader) -> Xf {
    let g = r.graph();
    let (zero, one) = (g.constant(0.0), g.constant(1.0));
    Xf { r: std::array::from_fn(|i| std::array::from_fn(|j| if i == j { one } else { zero })), t: [zero; 3] }
}
