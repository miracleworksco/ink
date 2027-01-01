//! Bounds on a refused shape: a set it is known to hold and a set it is known to lie in.
//!
//! A refused leaf whose extent is known (an involute gear lies between its root and tip
//! circles) carries both through the operations that keep set order: unions, intersections,
//! cuts (a tool's bounds swap), complements, rigid placements and extrusions. Once a cut leaves no room
//! between them, the shape is its lower bound, an exact B-rep of operands that all built. That
//! is how a servo's case, cut from the whole servo by the region its output turns in, exports
//! with the output's involute spline cut away whole. Any other operation drops the bounds, so a
//! bound never outlives an operation it was not computed through.
//!
//! The bounds are built only when a cut asks for them, so a refusal that is never cut costs
//! nothing more.

use std::cell::OnceCell;

use super::*;

/// A refused shape (at level 0) holds its lower bound and lies in its upper bound.
#[derive(Debug)]
pub struct Bounds {
    how: How,
    /// `(lower, upper)`, `None` the empty set; `None` outside where they cannot be built.
    built: OnceCell<Option<(Option<Val>, Option<Val>)>>,
}

#[derive(Debug)]
enum How {
    Known(Option<Val>, Option<Val>),
    /// A set operation of known values and bounded refusals.
    Op {
        name: String,
        args: Vec<Arg>,
        file: PathBuf,
    },
}

#[derive(Debug)]
enum Arg {
    Known(Val),
    /// Its bounds, and whether the operation keeps their order (a tool's swap).
    Bounded(Rc<Bounds>, bool),
}

thread_local! {
    /// Whether any bounds were made on this thread: until then nothing need be searched for them.
    static LIVE: Cell<bool> = const { Cell::new(false) };
}

/// Operations that only move values (data, function application, a component's shape) or
/// that read refusals through `eval_builtin` themselves (`paint-shape` is a `min`).
const MOVES_VALUES: &[&str] = &["vec", "map", "reduce", "fold", "apply", "flatten", "concat", "component", "paint-shape", "nth", "get", "slice"];

/// How a set operation reads each argument: `Some(true)` keeps order, `Some(false)` reverses it,
/// `None` is not a shape (a number, which must be known). `None` for any other operation.
fn polarity(name: &str, n: usize) -> Option<Vec<Option<bool>>> {
    Some(match name {
        "min" | "max" => vec![Some(true); n],
        "subtract" => (0..n).map(|i| Some(i == 0)).collect(),
        "neg" if n == 1 => vec![Some(false)],
        "move" | "rotate-x" | "rotate-y" | "rotate-z" | "mirror-x" | "mirror-y" | "mirror-z" | "extrude-x" | "extrude-y" | "extrude-z" => {
            (0..n).map(|i| (i == 0).then_some(true)).collect()
        }
        _ => return None,
    })
}

/// Whether bounds were made on this thread.
pub(super) fn live() -> bool {
    LIVE.with(Cell::get)
}

pub(super) fn has_bounds(v: &Val) -> bool {
    match v {
        Val::Opaque(r) => r.bounds.is_some(),
        Val::Vec(vs) => vs.iter().any(has_bounds),
        Val::Map(m) => m.values().any(has_bounds),
        _ => false,
    }
}

/// `v` with no bounds anywhere in it.
pub(super) fn strip(v: Val) -> Val {
    if !live() || !has_bounds(&v) {
        return v;
    }
    match v {
        Val::Opaque(mut r) => {
            r.bounds = None;
            Val::Opaque(r)
        }
        Val::Vec(vs) => Val::Vec(vs.into_iter().map(strip).collect()),
        Val::Map(m) => Val::Map(Rc::new(m.iter().map(|(k, v)| (k.clone(), strip(v.clone()))).collect())),
        v => v,
    }
}

fn with_bounds(mut r: Refusal, how: How) -> Refusal {
    LIVE.with(|l| l.set(true));
    r.bounds = Some(Rc::new(Bounds { how, built: OnceCell::new() }));
    r
}

/// Whether two solids, the first inside the second, are one: equal volumes, to 1e-9 of it.
/// (`upper` minus `lower` would meet each face twice, which booleans do not do well.) The
/// export still certifies the solid against Ink's field.
fn same_solid(lower: &SolidVal, upper: &SolidVal) -> bool {
    let volume = |s: &SolidVal| s.bodies.iter().map(|b| b.volume(1e-12)).sum::<Result<f64, _>>().ok();
    match (volume(lower), volume(upper)) {
        (Some(l), Some(u)) => lower.bodies.len() == upper.bodies.len() && u > 0.0 && (u - l).abs() <= 1e-9 * u,
        _ => false,
    }
}

impl InkEvaluator {
    /// `name` applied where some argument holds bounds (see the module's doc).
    pub(super) fn eval_bounded(&mut self, name: &str, args: Vec<Val>, cur_file: &Path) -> Result<Val, EvalError> {
        if level() == 0.0 {
            if let [v @ Val::Opaque(_), index @ ..] = args.as_slice()
                && matches!(name, "nth" | "get" | "slice")
            {
                // Item 0 of a refused component (a shape and its paint) is its shape: the
                // refusal. No other item of it is a shape.
                if name == "nth" && matches!(index, [Val::Num(i, _)] if *i == 0.0) {
                    return Ok(v.clone());
                }
            } else if MOVES_VALUES.contains(&name) {
                return self.eval_builtin_unbounded(name, args, cur_file);
            }
        }
        let real = self.eval_builtin_unbounded(name, args.iter().cloned().map(strip).collect(), cur_file).map(strip);
        let (Ok(Val::Opaque(r)), Some(pol)) = (&real, polarity(name, args.len()).filter(|_| level() == 0.0)) else {
            return real;
        };
        let mut how = Vec::with_capacity(args.len());
        for (a, keeps) in args.into_iter().zip(pol) {
            how.push(match (a, keeps) {
                (Val::Opaque(a), Some(keeps)) => match a.bounds {
                    Some(b) => Arg::Bounded(b, keeps),
                    None => return real,
                },
                (a, _) if has_bounds(&a) || matches!(a, Val::Opaque(_)) => return real,
                (a, _) => Arg::Known(a),
            });
        }
        let r = with_bounds(r.clone(), How::Op { name: name.to_string(), args: how, file: cur_file.to_path_buf() });
        if !matches!(name, "max" | "subtract") {
            return Ok(Val::Opaque(r));
        }
        let Some(b) = r.bounds.clone() else { return real };
        match self.build_bounds(&b) {
            Some((Some(Val::Solid(l)), Some(Val::Solid(u)))) if same_solid(&l, &u) => Ok(Val::Solid(l)),
            Some(_) => Ok(Val::Opaque(r)),
            // Bounds that cannot be built never will be: drop them.
            None => real,
        }
    }

    /// `b`'s lower and upper sets, built once.
    fn build_bounds(&mut self, b: &Bounds) -> Option<(Option<Val>, Option<Val>)> {
        if let Some(built) = b.built.get() {
            return built.clone();
        }
        let built = match &b.how {
            How::Known(lower, upper) => Some((lower.clone(), upper.clone())),
            How::Op { name, args, file } => (|| {
                let (mut lo, mut hi) = (Vec::with_capacity(args.len()), Vec::with_capacity(args.len()));
                for a in args {
                    let (l, h) = match a {
                        Arg::Known(v) => (Some(v.clone()), Some(v.clone())),
                        Arg::Bounded(b, true) => self.build_bounds(b)?,
                        Arg::Bounded(b, false) => {
                            let (l, h) = self.build_bounds(b)?;
                            (h, l)
                        }
                    };
                    lo.push(l);
                    hi.push(h);
                }
                Some((self.apply_to_bound(name, lo, file)?, self.apply_to_bound(name, hi, file)?))
            })(),
        };
        b.built.get_or_init(|| built).clone()
    }

    /// `name` of known sets (`None` empty): `Some` of the set, or `None` where it cannot say.
    fn apply_to_bound(&mut self, name: &str, args: Vec<Option<Val>>, cur_file: &Path) -> Option<Option<Val>> {
        let full = |v: &Option<Val>| matches!(v, Some(Val::Full));
        let args: Vec<Option<Val>> = match name {
            "min" if args.iter().any(full) => return Some(Some(Val::Full)),
            "min" => args.into_iter().filter(Option::is_some).collect(),
            "max" if args.iter().any(Option::is_none) => return Some(None),
            "max" => args.into_iter().filter(|a| !full(a)).collect(),
            "subtract" if args[0].is_none() || args[1..].iter().any(full) => return Some(None),
            "subtract" => args.into_iter().enumerate().filter(|(i, a)| *i == 0 || a.is_some()).map(|(_, a)| a).collect(),
            "neg" => match &args[0] {
                None => return Some(Some(Val::Full)),
                Some(Val::Full) => return Some(None),
                _ => args,
            },
            // A placement of nothing is nothing; of everything, not built here.
            _ if args[0].is_none() => return Some(None),
            _ if full(&args[0]) => return None,
            _ => args,
        };
        match args.len() {
            0 => return Some(if name == "max" { Some(Val::Full) } else { None }),
            1 if matches!(name, "min" | "max" | "subtract") => return Some(args.into_iter().next().flatten()),
            _ => {}
        }
        match self.eval_builtin_unbounded(name, args.into_iter().map(|a| a.unwrap_or(Val::Nil)).collect(), cur_file) {
            Ok(Val::Opaque(_)) | Err(_) => None,
            Ok(v) => Some(Some(v)),
        }
    }

    /// std's `involute-external-2d` (z mo pa backlash shift), refused, with the bounds its field
    /// gives: it is `min(tooth, r - rf)` with `tooth >= r - ra`, so the gear holds its root
    /// disc and lies in its tip disc.
    pub(super) fn involute_bounds(&mut self, args: &[Val], v: Val, cur_file: &Path) -> Val {
        let (Val::Opaque(r), [Val::Num(z, _), Val::Num(mo, _), _, _, Val::Num(shift, _)]) = (&v, args) else {
            return v;
        };
        if level() != 0.0 || r.bounds.is_some() || *z <= 0.0 || *mo <= 0.0 {
            return v;
        }
        let rp = 0.5 * mo * z;
        let (ra, rf) = (rp + mo * (1.0 + shift), rp - mo * (1.25 - shift));
        let mut disc = |radius: f64| match self.eval_builtin_unbounded("circle-2d", vec![Val::Num(radius, false)], cur_file) {
            Ok(v @ Val::Profile(_)) => Some(v),
            _ => None,
        };
        let (Some(upper), lower) = (disc(ra), (rf > 0.0).then(|| disc(rf))) else {
            return v;
        };
        match lower {
            Some(None) => v,
            lower => Val::Opaque(with_bounds(r.clone(), How::Known(lower.flatten(), Some(upper)))),
        }
    }
}
