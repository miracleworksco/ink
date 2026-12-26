use ink_core::graph::{BinOp, NodeId, Var};
use ink_lang::sexp::Sexp;
use ink_lang::{Doc, InkError, Kind, Quantity, Reader, Value, Xf};
use std::any::Any;
use std::sync::Arc;

const USAGE: &str = "(couple LINES T0 [E [EB]]): what A and B exert on each other along LINES, each (vec P U [H [L [K]]]): B pulled along U, A \
                     the other way, through point P, with a moment H (mm, a screw's lead / 2 pi) times the tension about U, L its length (mm, a \
                     belt span's), K its stiffness (N per mm its ends draw apart along it; not given: rigid); or each (vec \"torque\" P U), a \
                     torque-only line: a moment about U alone, turning B about the axis through P along U and A the other way, its tension that \
                     torque (N mm), with no force (a shaft coupling: T0 0, no efficiency, rigid); or each (vec \"link\" P U), a \
                     link's line: a rigid link pinned at both ends, or a pin's bearing, which pushes as it pulls, its tension the force along U on B, \
                     either sign (a loop's closure: T0 0, no efficiency, rigid); T0 the pretension (N) a tension the parts' \
                     balance leaves free is installed at, locked (the belt keeps its length; a span that would push slack), or (held T0), a \
                     constant-force tensioner holding the least line at T0, or \"unknown\" for a rigid belt of unknown installed tension; E the share of the power A gives that B receives, EB of what B gives \
                     that A receives (default E), not given: unknown; among them std's (tensile-stiffness EA), EA a force (16903N) the tension \
                     that would stretch a line by its length, makes each line a spring of EA / L, and std's (share W), a positive weight declaring \
                     how parallel couplings divide load";

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct Couple {
    pub lines: Vec<CoupleLine>,
    pub pretension: Option<NodeId>,
    pub held: bool,
    pub efficiency: Option<(NodeId, NodeId)>,
    pub share: Option<NodeId>,
    pub site: String,
}
}

ink_core::saved! {
#[derive(Clone, Copy, Debug)]
pub struct CoupleLine {
    pub at: [NodeId; 3],
    pub dir: [NodeId; 3],
    pub pitch: NodeId,
    pub length: Option<NodeId>,
    pub stiffness: Option<NodeId>,
    /// A torque-only line: its tension is a moment (N mm) about U, with no force.
    pub torque: bool,
    /// A link's line: it pushes as it pulls, its tension the force along U on B, either sign.
    pub link: bool,
}
}

impl Couple {
    /// Its lines pass torque alone (a shaft coupling): its tensions are moments, N mm.
    pub fn torque(&self) -> bool {
        self.lines.iter().any(|l| l.torque)
    }

    /// Its lines push as they pull (a pinned link, a pin: a loop's closure): its tensions are signed forces, N.
    pub fn link(&self) -> bool {
        self.lines.iter().any(|l| l.link)
    }

    pub fn fields(&self) -> Vec<NodeId> {
        let lines = self.lines.iter().flat_map(|l| l.at.into_iter().chain(l.dir).chain([l.pitch]).chain(l.length).chain(l.stiffness));
        lines.chain(self.pretension).chain(self.efficiency.iter().flat_map(|e| [e.0, e.1])).chain(self.share).collect()
    }

    pub fn of(kind: &Kind) -> Option<&Couple> {
        kind.clauses.iter().find(|c| c.package == "dynamics" && c.head == "couple").and_then(|c| c.kept.downcast_ref::<Couple>())
    }
}

pub struct Related {
    pub a: String,
    pub b: String,
    pub kind: Option<Arc<Kind>>,
    pub couple: Option<Couple>,
}

pub fn related(doc: &mut Doc, target: &str) -> Vec<Related> {
    let mut out = Vec::new();
    for r in doc.relations_under(target) {
        let couple = r.kind.as_deref().and_then(Couple::of).cloned().map(|mut c| {
            for l in &mut c.lines {
                let at = turned(doc, &r.at, l.at);
                l.at = std::array::from_fn(|i| doc.g.add(at[i], r.at.t[i]));
                l.dir = turned(doc, &r.at, l.dir);
            }
            c.site = r.kind.as_ref().map_or(String::new(), |k| k.site.clone());
            c
        });
        out.push(Related { a: r.a, b: r.b, kind: r.kind, couple });
    }
    out
}

fn turned(doc: &mut Doc, xf: &Xf, v: [NodeId; 3]) -> [NodeId; 3] {
    std::array::from_fn(|i| {
        let a = doc.g.mul(xf.r[i][0], v[0]);
        let b = doc.g.mul(xf.r[i][1], v[1]);
        let c = doc.g.mul(xf.r[i][2], v[2]);
        let ab = doc.g.add(a, b);
        doc.g.add(ab, c)
    })
}

pub fn read(r: &mut Reader, c: &Sexp, args: &[Sexp]) -> Result<Arc<dyn Any + Send + Sync>, InkError> {
    let [lines, t0, eff @ ..] = args else { return Err(r.err_hint(c, "bad couple", Some(USAGE.into()))) };
    if eff.len() > 2 {
        return Err(r.err_hint(c, "bad couple", Some(USAGE.into())));
    }
    let number = |r: &mut Reader, v: &Value, at: &Sexp| -> Result<NodeId, InkError> {
        let Value::Field(f, _) = v else { return Err(r.err_hint(at, format!("a coupling's numbers are numbers, not a {}", v.kind()), Some(USAGE.into()))) };
        if r.graph().depends_on(*f, |v| matches!(v, Var::X | Var::Y | Var::Z)) {
            return Err(r.err(at, "a coupling's numbers are of constants, params, t and frames, not fields of x y z"));
        }
        Ok(*f)
    };
    let force = |r: &mut Reader, v: &Value, at: &Sexp| -> Result<NodeId, InkError> {
        const WHAT: &str = "a tensile stiffness (EA)";
        let f = number(r, v, at)?;
        let n = match v {
            Value::Field(_, Some(said)) => match said.read_as(Quantity::Force, WHAT) {
                Ok(1.0) => f,
                Ok(k) => {
                    let k = r.graph().constant(k);
                    r.graph().mul(f, k)
                }
                Err(why) => return Err(r.err_hint(at, why, Some(USAGE.into()))),
            },
            _ if r.graph().as_const(f) == Some(0.0) => f,
            _ => {
                return Err(r.err_hint(
                    at,
                    format!("{WHAT} takes a force, and it is a bare number: say its unit ((tensile-stiffness 16903N), or of a value worked out (* 1N EA))"),
                    Some(format!("a bare number is a length in mm or a pure number; a force says its unit: {}", ink_lang::units::units_of(Quantity::Force))),
                ));
            }
        };
        match r.graph().as_const(n) {
            Some(k) if !(k >= 0.0 && k.is_finite()) => Err(r.err_hint(at, format!("{WHAT} is {k} N: a stiffness is at least 0 and finite"), Some(USAGE.into()))),
            _ => Ok(n),
        }
    };
    let three = |r: &mut Reader, v: &Value, at: &Sexp| -> Result<[NodeId; 3], InkError> {
        match v {
            Value::Vec(xs) if xs.len() == 3 => Ok([number(r, &xs[0], at)?, number(r, &xs[1], at)?, number(r, &xs[2], at)?]),
            _ => Err(r.err_hint(at, "a coupling line's point and direction are vecs of 3", Some(USAGE.into()))),
        }
    };
    let each = "each coupling line is (vec P U [H [L [K]]])";
    let Value::Vec(written) = r.value(lines)? else { return Err(r.err_hint(lines, "LINES is a vec of lines", Some(USAGE.into()))) };
    let mut out = Vec::new();
    for line in written.iter() {
        let Value::Vec(parts) = line else { return Err(r.err_hint(lines, each, Some(USAGE.into()))) };
        if let [Value::Str(tag), rest @ ..] = parts.as_slice()
            && tag == "torque"
        {
            let [p, u] = rest else {
                return Err(r.err_hint(lines, "a torque-only line is (vec \"torque\" P U): a point on its axis and the axis", Some(USAGE.into())));
            };
            let (at, dir) = (three(r, p, lines)?, three(r, u, lines)?);
            let pitch = r.graph().constant(1.0);
            out.push(CoupleLine { at, dir, pitch, length: None, stiffness: None, torque: true, link: false });
            continue;
        }
        if let [Value::Str(tag), rest @ ..] = parts.as_slice()
            && tag == "link"
        {
            let [p, u] = rest else {
                return Err(r.err_hint(lines, "a link's line is (vec \"link\" P U): a point on it and its direction", Some(USAGE.into())));
            };
            let (at, dir) = (three(r, p, lines)?, three(r, u, lines)?);
            let pitch = r.graph().constant(0.0);
            out.push(CoupleLine { at, dir, pitch, length: None, stiffness: None, torque: false, link: true });
            continue;
        }
        let (p, u, rest) = match parts.as_slice() {
            [p, u, rest @ ..] if rest.len() <= 3 => (p, u, rest),
            _ => return Err(r.err_hint(lines, each, Some(USAGE.into()))),
        };
        let (at, dir) = (three(r, p, lines)?, three(r, u, lines)?);
        let pitch = match rest.first() {
            Some(h) => number(r, h, lines)?,
            None => r.graph().constant(0.0),
        };
        let length = rest.get(1).map(|l| number(r, l, lines)).transpose()?;
        let stiffness = rest.get(2).map(|k| number(r, k, lines)).transpose()?;
        out.push(CoupleLine { at, dir, pitch, length, stiffness, torque: false, link: false });
    }
    if out.is_empty() {
        return Err(r.err_hint(lines, "a coupling has a line", Some(USAGE.into())));
    }
    let (pretension, held) = match r.value_of(t0, Quantity::Force, "a coupling's pretension")? {
        Value::Vec(v) if matches!(v.as_slice(), [Value::Str(h), _] if h == "held") => (Some(number(r, &v[1], t0)?), true),
        Value::Str(s) if s == "unknown" => (None, false),
        v => (Some(number(r, &v, t0)?), false),
    };
    let tagged = |v: &Value| matches!(v, Value::Vec(t) if matches!(t.as_slice(), [Value::Str(h), _] if h == "tensile-stiffness"));
    let is_share = |v: &Value| matches!(v, Value::Vec(t) if matches!(t.as_slice(), [Value::Str(h), _] if h == "share"));
    let is_held = |v: &Value| matches!(v, Value::Vec(t) if matches!(t.as_slice(), [Value::Str(h), _] if h == "held"));
    let mut given = Vec::new();
    let mut ea = None;
    let mut share = None;
    let mut extra_held = None;
    for x in eff {
        let vs = match r.value(x)? {
            v if tagged(&v) || is_share(&v) || is_held(&v) => vec![v],
            Value::Vec(vs) => Arc::unwrap_or_clone(vs),
            v => vec![v],
        };
        for v in vs {
            match v {
                Value::Vec(t) if tagged(&Value::Vec(t.clone())) => {
                    if ea.is_some() {
                        return Err(r.err_hint(x, "a coupling's tensile stiffness is given twice", Some(USAGE.into())));
                    }
                    ea = Some(force(r, &t[1], x)?);
                }
                Value::Vec(t) if is_share(&Value::Vec(t.clone())) => {
                    if share.is_some() {
                        return Err(r.err_hint(x, "a coupling's load share is given twice", Some(USAGE.into())));
                    }
                    if let Value::Field(_, Some(said)) = &t[1] {
                        return Err(r.err_hint(
                            x,
                            format!("a coupling's share weight is a positive pure number, not a {} ({})", said.unit.quantity.name(), said.unit.name),
                            Some(USAGE.into()),
                        ));
                    }
                    let w = number(r, &t[1], x)?;
                    if let Some(c) = r.graph().as_const(w)
                        && !(c > 0.0 && c.is_finite())
                    {
                        return Err(r.err_hint(x, format!("a coupling's share weight is {c}: it must be positive and finite (e.g. (share 1))"), Some(USAGE.into())));
                    }
                    share = Some(w);
                }
                v if is_held(&v) => {
                    extra_held = Some(x);
                    given.push((v, x));
                }
                v => given.push((v, x)),
            }
        }
    }
    if out.iter().any(|l| l.torque) {
        if !out.iter().all(|l| l.torque) {
            return Err(r.err_hint(lines, "a coupling's lines are all torque-only lines or none are: a torque line and a line of force are two couplings", Some(USAGE.into())));
        }
        if let Some(at) = extra_held.or_else(|| (held || pretension.and_then(|n| r.graph().as_const(n)) != Some(0.0)).then_some(t0)) {
            return Err(r.err_hint(at, "a torque-only coupling holds no pretension (its two senses' torques would cancel, passing nothing): give 0", Some(USAGE.into())));
        }
        if ea.is_some() {
            return Err(r.err_hint(
                c,
                "a torque-only coupling's torsional stiffness is not modelled (a tensile stiffness is a belt's): the coupling is rigid; give none",
                Some(USAGE.into()),
            ));
        }
        if share.is_some() {
            return Err(r.err_hint(c, "a torque-only coupling takes no load share: give none", Some(USAGE.into())));
        }
        if !given.is_empty() {
            return Err(r.err_hint(
                given[0].1,
                "a torque-only coupling passes its torque whole: its two ends turn as one about one axis, so nothing in it slides to lose power, \
                 and a loss would rest on nothing (it is held by its two shafts alone); give no efficiency",
                Some(USAGE.into()),
            ));
        }
    }
    if out.iter().any(|l| l.link) {
        if !out.iter().all(|l| l.link) {
            return Err(r.err_hint(
                lines,
                "a coupling's lines are all links' lines or none are: a link and a belt, a mesh or a shaft coupling are two couplings",
                Some(USAGE.into()),
            ));
        }
        if held || pretension.and_then(|n| r.graph().as_const(n)) != Some(0.0) {
            return Err(r.err_hint(
                t0,
                "a link's line holds no pretension: it pushes as it pulls, so its force is what its parts' balances give and nothing is left to install; give 0",
                Some(USAGE.into()),
            ));
        }
        if ea.is_some() {
            return Err(r.err_hint(c, "a link's stiffness is not modelled (a tensile stiffness is a belt's): the link is rigid; give none", Some(USAGE.into())));
        }
        if share.is_some() {
            return Err(r.err_hint(c, "a link's line takes no load share: a redundant loop is not split here; give none", Some(USAGE.into())));
        }
        if !given.is_empty() {
            return Err(r.err_hint(
                given[0].1,
                "a link's pins are joints, and a joint's friction is not modelled: its line passes its force whole; give no efficiency",
                Some(USAGE.into()),
            ));
        }
    }
    if let Some(ea) = ea {
        for l in &mut out {
            let Some(len) = l.length else {
                return Err(r.err_hint(lines, "a tensile stiffness makes each line a spring of EA / L: give each line its length, (vec P U H L)", Some(USAGE.into())));
            };
            if l.stiffness.is_some() {
                return Err(r.err_hint(lines, "a line states its stiffness K and the coupling its tensile stiffness: state one", Some(USAGE.into())));
            }
            l.stiffness = Some(r.graph().bin(BinOp::Div, ea, len));
        }
    }
    if pretension.is_none() && out.iter().any(|l| l.stiffness.is_some()) {
        return Err(r.err_hint(t0, "a spring needs a known pretension to tell when it goes slack", Some(USAGE.into())));
    }
    let efficiency = match given.as_slice() {
        [] => None,
        [(e, at)] => {
            let e = number(r, e, at)?;
            Some((e, e))
        }
        [(e, at), (b, bt)] => Some((number(r, e, at)?, number(r, b, bt)?)),
        _ => return Err(r.err_hint(&eff[0], "a coupling's efficiency is E, or E and EB", Some(USAGE.into()))),
    };
    Ok(Arc::new(Couple { lines: out, pretension, held, efficiency, share, site: String::new() }))
}
